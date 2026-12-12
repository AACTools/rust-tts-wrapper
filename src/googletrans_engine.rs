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
}

impl GoogleTranslateEngine {
    pub(crate) fn new() -> TtsResult<Self> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(http_error)?,
            stopped: AtomicU64::new(0),
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn synthesize(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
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
                .get(&endpoint)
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
            let (pcm, hz) = decode_mp3_to_pcm16_mono(&body);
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
        _volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        self.synthesize(text, voice, rate, on_audio, on_boundary)?;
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
        _volume: f32,
    ) -> TtsResult<Vec<u8>> {
        let mut pcm = Vec::new();
        let hz = self.synthesize(
            text,
            voice,
            rate,
            Some(&mut |chunk| pcm.extend_from_slice(chunk)),
            None,
        )?;
        pcm16_mono_to_wav(&pcm, hz)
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
}
