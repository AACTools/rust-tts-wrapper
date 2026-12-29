//! Optional adapter for Google Translate's undocumented consumer TTS endpoint.

use crate::cloud_engine::decode_mp3_to_pcm16_mono;
use crate::engine::{
    pcm16_mono_to_wav, strip_ssml_to_text, OnAudioCallback, OnBoundaryCallback, OnMarkCallback,
    TtsEngine,
};
use crate::types::{Gender, LanguageCode, TtsError, TtsResult, Voice};
use reqwest::blocking::Client;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const CHUNK_CHARS: usize = 100;

type LanguageOption = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

fn language_options() -> &'static [LanguageOption] {
    static OPTIONS: std::sync::OnceLock<Vec<LanguageOption>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        // Snapshot of gtts_rs 0.1.0 and the legacy TTS-Dataset GoogleTrans catalog.
        serde_json::from_str(include_str!("googletrans_languages.json"))
            .expect("bundled Google Translate language options")
    })
}

#[derive(Debug)]
pub(crate) struct GoogleTranslateEngine {
    client: Client,
    stopped: AtomicU64,
    #[cfg(test)]
    endpoint_override: Option<String>,
}

impl GoogleTranslateEngine {
    pub(crate) fn new() -> TtsResult<Self> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(http_error)?,
            stopped: AtomicU64::new(0),
            #[cfg(test)]
            endpoint_override: None,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn synthesize(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        volume: f32,
        mut on_audio: Option<OnAudioCallback>,
        mut on_boundary: Option<OnBoundaryCallback>,
    ) -> TtsResult<Option<u32>> {
        let plain;
        let text = if text.trim_start().starts_with("<speak") {
            plain = strip_ssml_to_text(text);
            plain.as_str()
        } else {
            text
        };
        let voice = voice.unwrap_or("en");
        let (_, _, _, language, domain) = language_options()
            .iter()
            .find(|(id, ..)| *id == voice)
            .or_else(|| {
                language_options()
                    .iter()
                    .find(|(id, ..)| id.eq_ignore_ascii_case(voice))
            })
            .ok_or_else(|| {
                TtsError(format!("Unknown Google Translate language option: {voice}"))
            })?;
        let endpoint = format!("https://translate.google.{domain}/translate_tts");
        let endpoint = endpoint.as_str();
        #[cfg(test)]
        let endpoint = self.endpoint_override.as_deref().unwrap_or(endpoint);
        let generation = self.stopped.load(Ordering::Relaxed);
        let mut duration = 0.0;
        let mut sample_rate = None;

        for (offset, chunk) in chunks(text) {
            if generation != self.stopped.load(Ordering::Relaxed) {
                return Err(TtsError("Google Translate synthesis cancelled".into()));
            }
            let count = chunk.chars().count().to_string();
            let body = self
                .client
                .get(endpoint)
                .query(&[
                    ("ie", "UTF-8"),
                    ("q", chunk),
                    ("tl", *language),
                    ("total", "1"),
                    ("idx", "0"),
                    ("textlen", count.as_str()),
                    ("client", "tw-ob"),
                    ("ttsspeed", if rate < 0.75 { "0.2" } else { "1" }),
                ])
                .send()
                .and_then(reqwest::blocking::Response::error_for_status)
                .and_then(reqwest::blocking::Response::bytes)
                .map_err(http_error)?;
            let (mut pcm, hz) = decode_mp3_to_pcm16_mono(&body);
            let hz = hz.filter(|hz| *hz > 0 && !pcm.is_empty()).ok_or_else(|| {
                TtsError("Google Translate returned no decodable MP3 audio".into())
            })?;
            if sample_rate.is_some_and(|previous| previous != hz) {
                return Err(TtsError(
                    "Google Translate changed sample rate between chunks".into(),
                ));
            }
            if generation != self.stopped.load(Ordering::Relaxed) {
                return Err(TtsError("Google Translate synthesis cancelled".into()));
            }
            sample_rate = Some(hz);
            apply_volume(&mut pcm, volume);
            crate::estimated_pcm::deliver(
                &pcm,
                hz,
                chunk,
                offset,
                duration,
                &mut on_audio,
                &mut on_boundary,
            );
            duration += (pcm.len() / 2) as f32 / hz as f32;
        }
        Ok(sample_rate)
    }
}

#[allow(clippy::cast_possible_truncation)]
fn apply_volume(pcm: &mut [u8], volume: f32) {
    let gain = if volume.is_finite() {
        volume.clamp(0.0, 2.0)
    } else {
        1.0
    };
    if (gain - 1.0).abs() < f32::EPSILON {
        return;
    }
    for sample in pcm.as_chunks_mut::<2>().0 {
        let value = f32::from(i16::from_le_bytes([sample[0], sample[1]])) * gain;
        sample.copy_from_slice(
            &(value
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16)
                .to_le_bytes(),
        );
    }
}

fn http_error(error: reqwest::Error) -> TtsError {
    // Query strings contain the user's utterance.
    TtsError(format!("Google Translate TTS: {}", error.without_url()))
}

fn chunks(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let tail = text.get(at..)?.trim_start();
        if tail.is_empty() {
            return None;
        }
        let start = text.len() - tail.len();
        let limit = tail
            .char_indices()
            .nth(CHUNK_CHARS)
            .map_or(tail.len(), |(index, _)| index);
        let end = if limit < tail.len() {
            tail[..limit]
                .rfind(char::is_whitespace)
                .filter(|position| *position > 0)
                .unwrap_or(limit)
        } else {
            limit
        };
        at = start + end;
        Some((start, &tail[..end]))
    })
}

impl TtsEngine for GoogleTranslateEngine {
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        _pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        self.synthesize(text, voice, rate, volume, on_audio, on_boundary)?;
        Ok(())
    }

    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        self.speak(
            text,
            voice,
            rate,
            pitch,
            volume,
            on_audio,
            on_boundary,
            on_mark,
        )
    }

    fn synth_to_wav(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        _pitch: f32,
        volume: f32,
    ) -> TtsResult<Vec<u8>> {
        let mut pcm = Vec::new();
        let hz = self.synthesize(
            text,
            voice,
            rate,
            volume,
            Some(&mut |chunk| pcm.extend_from_slice(chunk)),
            None,
        )?;
        pcm16_mono_to_wav(&pcm, hz)
    }

    fn synth_with_boundaries(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<(Vec<u8>, Vec<crate::types::WordBoundary>)> {
        crate::estimated_pcm::collect_with_boundaries(self, text, voice, rate, pitch, volume)
    }

    fn stop(&self) -> TtsResult<()> {
        self.stopped.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        Ok(language_options()
            .iter()
            .map(|&(id, name, code, _, _)| Voice {
                id: id.into(),
                name: name.into(),
                gender: Gender::Unknown,
                provider: "googletrans".into(),
                language_codes: vec![LanguageCode {
                    bcp47: code.into(),
                    display: name.into(),
                    iso639_3: "und".into(),
                }],
            })
            .collect())
    }

    fn engine_id(&self) -> &'static str {
        "googletrans"
    }
    /// #237: each ~100-character chunk is fetched and decoded whole
    /// before delivery — for text that fits one chunk nothing arrives
    /// until the utterance is finished.
    fn streams_at(&self, _request: crate::engine::RequestShape<'_>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_keep_utf8_intact_and_offsets_absolute() {
        let long_word = "é".repeat(105);
        let input = format!("  {long_word} Hi there");
        let result: Vec<_> = chunks(&input).collect();
        assert_eq!(result[0], (2, &input[2..202]));
        assert_eq!(result[1], (202, "ééééé Hi there"));
    }
    const TONE: &[u8] = include_bytes!("../tests/fixtures/tone.mp3");

    fn mock(
        responses: Vec<(&'static str, &'static [u8])>,
    ) -> (GoogleTranslateEngine, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut engine = GoogleTranslateEngine::new().unwrap();
        engine.endpoint_override = Some(format!("http://{}/tts", listener.local_addr().unwrap()));
        let server = std::thread::spawn(move || {
            responses
                .into_iter()
                .map(|(status, body)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                            break;
                        }
                    }
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .unwrap();
                    stream.write_all(body).unwrap();
                    request
                })
                .collect()
        });
        (engine, server)
    }

    #[test]
    fn wav_rate_and_volume_match_request_and_pcm() {
        let (engine, server) = mock(vec![("200 OK", TONE); 4]);
        let normal = engine
            .synth_to_wav("Bonjour", Some("fr-ca"), 1.0, 1.0, 1.0)
            .unwrap();
        let quiet = engine
            .synth_to_wav("<speak>Bonjour</speak>", Some("fr-ca"), 0.5, 1.0, 0.5)
            .unwrap();
        let silent = engine
            .synth_to_wav("Bonjour", Some("fr-ca"), 1.0, 1.0, 0.0)
            .unwrap();
        assert_eq!(&normal[..4], b"RIFF");
        assert_eq!(normal.len(), quiet.len());
        let mut scaled = normal[44..].to_vec();
        apply_volume(&mut scaled, 0.5);
        assert_eq!(&quiet[44..], scaled.as_slice());
        assert!(scaled.iter().any(|byte| *byte != 0));
        assert!(silent[44..].iter().all(|byte| *byte == 0));
        let (audio, words) = engine
            .synth_with_boundaries("Bonjour", Some("fr-ca"), 1.0, 1.0, 1.0)
            .unwrap();
        assert_eq!(audio, normal[44..]);
        assert_eq!(words.len(), 1);
        assert!(words[0].estimated && words[0].duration > 0);
        let requests = server.join().unwrap();
        assert!(requests[0].contains("ttsspeed=1"));
        assert!(requests[1].contains("ttsspeed=0.2"));
        assert!(requests[1].contains("q=Bonjour&tl=fr"));
    }

    #[test]
    fn stream_has_ordered_offsets_and_cancels_between_requests() {
        use std::cell::RefCell;
        let (engine, server) = mock(vec![("200 OK", TONE); 3]);
        let input = format!("{}Second chunk.", "word ".repeat(23));
        let events = RefCell::new(Vec::new());
        let mut pcm = Vec::new();
        engine
            .speak(
                &input,
                Some("en"),
                1.0,
                1.0,
                1.0,
                Some(&mut |bytes| pcm.extend_from_slice(bytes)),
                Some(&mut |word, start, _end, offset, length, estimated| {
                    assert!(estimated);
                    let at = usize::try_from(offset).unwrap();
                    assert_eq!(&input[at..at + usize::try_from(length).unwrap()], word);
                    events.borrow_mut().push((offset, start));
                }),
                None,
            )
            .unwrap();
        let events = events.into_inner();
        assert!(events
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 <= pair[1].1));
        assert!(events.last().unwrap().0 > 100);
        let (decoded, _) = decode_mp3_to_pcm16_mono(TONE);
        assert_eq!(pcm, decoded.repeat(2));

        let error = engine
            .speak(
                &input,
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut |_| {
                    engine.stop().unwrap();
                }),
                None,
                None,
            )
            .unwrap_err();
        assert!(error.0.contains("cancelled"));
        assert_eq!(server.join().unwrap().len(), 3);
    }

    #[test]
    fn catalog_and_transport_errors_are_explicit() {
        let (engine, server) = mock(vec![("429 Too Many Requests", b""), ("200 OK", b"not mp3")]);
        let voices = engine.get_voices().unwrap();
        let ids: std::collections::HashSet<_> = voices.iter().map(|voice| &voice.id).collect();
        assert_eq!(voices.len(), 89);
        assert_eq!(ids.len(), voices.len());
        assert!(voices
            .iter()
            .all(|voice| voice.gender == Gender::Unknown && !voice.primary_language().is_empty()));
        assert!(engine
            .synth_to_wav("Hello", Some("invalid-id"), 1.0, 1.0, 1.0)
            .is_err());
        let error = engine
            .synth_to_wav("private utterance", None, 1.0, 1.0, 1.0)
            .unwrap_err();
        assert!(error.0.contains("429"));
        assert!(!error.0.contains("private"));
        assert!(engine
            .synth_to_wav("Hello", None, 1.0, 1.0, 1.0)
            .unwrap_err()
            .0
            .contains("no decodable MP3"));
        assert_eq!(server.join().unwrap().len(), 2);
    }
}
