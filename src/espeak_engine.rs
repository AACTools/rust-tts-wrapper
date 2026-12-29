use crate::engine::{
    pcm16_mono_to_wav, strip_ssml_to_text, OnAudioCallback, OnBoundaryCallback, OnMarkCallback,
    TtsEngine,
};
use crate::types::{locale_display_name, Gender, LanguageCode, TtsError, TtsResult, Voice};
use espeak_ng::engine::WordEvent;
use espeak_ng::voices::{list_voices, VoiceEntry};
use espeak_ng::EspeakNg;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub(crate) struct EspeakEngine {
    data_path: PathBuf,
    voices: Vec<VoiceEntry>,
    generation: AtomicU64,
}

impl EspeakEngine {
    pub(crate) fn new(data_path: Option<PathBuf>) -> TtsResult<Self> {
        let mut data_path = data_path.unwrap_or_else(|| {
            // Precedence: explicit credential (handled by caller) >
            // ESPEAK_DATA_PATH env (upstream's own override, honored
            // by default_data_dir) > wrapper-provisioned base data >
            // library search (exe/cwd-relative, per-user, system).
            if std::env::var_os("ESPEAK_DATA_PATH").is_some() {
                return PathBuf::from(espeak_ng::translate::default_data_dir());
            }
            crate::espeak_data::provisioned_base_dir()
                .unwrap_or_else(|| PathBuf::from(espeak_ng::translate::default_data_dir()))
        });
        if !data_path.join("lang").is_dir() && data_path.join("espeak-ng-data/lang").is_dir() {
            data_path.push("espeak-ng-data");
        }
        let voices = list_voices(&data_path);
        if voices.is_empty() {
            return Err(engine_error(format_args!(
                "no voices found at {}; set dataPath to the eSpeak NG data directory",
                data_path.display()
            )));
        }
        Ok(Self {
            data_path,
            voices,
            generation: AtomicU64::new(0),
        })
    }

    fn configure(
        &self,
        voice_id: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        text: &str,
    ) -> TtsResult<EspeakNg> {
        let chosen = voice_id
            .map(|id| {
                self.voices
                    .iter()
                    .find(|entry| entry.file == id)
                    .or_else(|| {
                        self.voices
                            .iter()
                            .find(|entry| entry.language.eq_ignore_ascii_case(id))
                    })
                    .ok_or_else(|| engine_error(format_args!("unknown voice: {id}")))
            })
            .transpose()?;
        let language = chosen.map_or("en", |entry| entry.language.as_str());
        // voicegarden-lexicon dictsource overlay (no-op without a
        // provisioned `<key>_list` bundle): compiled against this
        // data dir's phoneme table and served ahead of the bundled
        // dictionary via the engine VFS.
        crate::espeak_data::ensure_lexicon_dict_overlay(&self.data_path, language);
        let markup = text.trim_start().starts_with("<speak");
        let prosody = if markup {
            espeak_ng::translate::ssml::document_prosody(text).unwrap_or_default()
        } else {
            espeak_ng::translate::ssml::Prosody::default()
        };
        let mut engine = EspeakNg::builder()
            .voice(language)
            .data_dir(&self.data_path)
            .rate(control(
                rate * prosody.rate.unwrap_or(1.0),
                175.0,
                80.0,
                450.0,
            ))
            .pitch(control(
                pitch * prosody.pitch.unwrap_or(1.0),
                50.0,
                0.0,
                100.0,
            ))
            .volume(control(
                volume * prosody.volume.unwrap_or(1.0),
                100.0,
                0.0,
                200.0,
            ))
            .build()
            .map_err(engine_error)?;
        engine.set_markup(markup);
        Ok(engine)
    }

    fn check_running(&self, generation: u64) -> TtsResult<()> {
        if self.stopped(generation) {
            Err(engine_error("synthesis cancelled"))
        } else {
            Ok(())
        }
    }

    /// True when `stop()` ran since `generation` was read.
    fn stopped(&self, generation: u64) -> bool {
        generation != self.generation.load(Ordering::Relaxed)
    }
}

fn engine_error(error: impl std::fmt::Display) -> TtsError {
    TtsError(format!("eSpeak NG: {error}"))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn control(multiplier: f32, normal: f32, min: f32, max: f32) -> u32 {
    let multiplier = if multiplier.is_finite() {
        multiplier
    } else {
        1.0
    };
    (multiplier * normal).round().clamp(min, max) as u32
}

fn pcm_bytes(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect()
}

fn usable_events(text: &str, samples: usize, events: &[WordEvent]) -> bool {
    // Spans are tracked per source token: a token expanding to several
    // spoken words (numbers, abbreviations) collapses into one event
    // carrying the token's span and text, so numeric text keeps native
    // timings. The sequence + slice-equality checks below are the real
    // gate — any expansion whose event text is not the source slice
    // falls back to the estimated path.
    let source_words = text.split_whitespace().filter_map(|token| {
        let word = token.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '\'');
        (!word.is_empty()).then_some(word)
    });
    !events.is_empty()
        && events
            .iter()
            .map(|event| event.text.as_str())
            .eq(source_words)
        && events.iter().all(|event| {
            event.start_sample < event.end_sample
                && event.end_sample <= samples
                && text.get(event.byte_offset..event.byte_offset.saturating_add(event.byte_len))
                    == Some(event.text.as_str())
        })
        && events
            .windows(2)
            .all(|pair| pair[0].end_sample <= pair[1].start_sample)
}

#[allow(clippy::cast_precision_loss)]
fn deliver_native(
    pcm: &[u8],
    hz: u32,
    events: &[WordEvent],
    on_audio: &mut Option<OnAudioCallback>,
    on_boundary: &mut OnBoundaryCallback,
) {
    let mut handed = 0;
    for event in events {
        let start = event.start_sample * 2;
        if start > handed {
            if let Some(callback) = on_audio {
                callback(&pcm[handed..start]);
            }
            handed = start;
        }
        on_boundary(
            &event.text,
            event.start_sample as f32 / hz as f32,
            event.end_sample as f32 / hz as f32,
            i32::try_from(event.byte_offset).unwrap_or(-1),
            i32::try_from(event.byte_len).unwrap_or(-1),
            false,
        );
    }
    if let Some(callback) = on_audio {
        if handed < pcm.len() {
            callback(&pcm[handed..]);
        }
    }
}

impl TtsEngine for EspeakEngine {
    fn speak(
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
        self.speak_sync(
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

    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        mut on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        if on_audio.is_none() && on_boundary.is_none() {
            return Err(engine_error(
                "device playback is unavailable; use callbacks or WAV synthesis",
            ));
        }
        let generation = self.generation.load(Ordering::Relaxed);
        let markup = text.trim_start().starts_with("<speak");
        let engine = self.configure(voice, rate, pitch, volume, text)?;
        let Some(boundary) = on_boundary else {
            engine
                .synth_streaming(text, |samples, _| {
                    if !self.stopped(generation) && !samples.is_empty() {
                        if let Some(callback) = &mut on_audio {
                            callback(&pcm_bytes(samples));
                        }
                    }
                    self.stopped(generation)
                })
                .map_err(engine_error)?;
            return Ok(());
        };
        // Upstream only attaches events to the final streaming chunk. Buffer
        // when timings are requested so they precede their matching PCM.
        let (samples, hz, events) = engine.synth_with_word_events(text).map_err(engine_error)?;
        if self.stopped(generation) {
            return Ok(()); // stopped while synthesizing: nothing handed out
        }
        let pcm = pcm_bytes(&samples);
        let mut audio = |chunk: &[u8]| {
            if !self.stopped(generation) {
                if let Some(callback) = &mut on_audio {
                    callback(chunk);
                }
            }
        };
        let mut words = |word: &str, start, end, offset, length, estimated| {
            if !self.stopped(generation) {
                boundary(word, start, end, offset, length, estimated);
            }
        };
        let mut audio_cb: Option<OnAudioCallback> = Some(&mut audio);
        let mut word_cb: OnBoundaryCallback = &mut words;
        if !markup && usable_events(text, samples.len(), &events) {
            deliver_native(&pcm, hz, &events, &mut audio_cb, &mut word_cb);
        } else {
            let plain;
            let text = if markup {
                plain = strip_ssml_to_text(text);
                plain.as_str()
            } else {
                text
            };
            crate::estimated_pcm::deliver(
                &pcm,
                hz,
                text,
                0,
                0.0,
                &mut audio_cb,
                &mut Some(word_cb),
            );
        }
        Ok(())
    }

    fn synth_to_wav(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<Vec<u8>> {
        let generation = self.generation.load(Ordering::Relaxed);
        let engine = self.configure(voice, rate, pitch, volume, text)?;
        let (samples, hz) = engine.synth(text).map_err(engine_error)?;
        self.check_running(generation)?;
        pcm16_mono_to_wav(&pcm_bytes(&samples), Some(hz))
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
        self.generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        Ok(self
            .voices
            .iter()
            .map(|entry| {
                let codes = std::iter::once(&entry.language).chain(&entry.other_languages);
                Voice {
                    id: entry.file.clone(),
                    name: entry.name.clone(),
                    provider: "espeak-ng".into(),
                    gender: match entry.gender.to_ascii_uppercase() {
                        'M' => Gender::Male,
                        'F' => Gender::Female,
                        _ => Gender::Unknown,
                    },
                    language_codes: codes
                        .map(|code| LanguageCode {
                            bcp47: code.clone(),
                            iso639_3: "und".into(),
                            display: locale_display_name(code),
                        })
                        .collect(),
                }
            })
            .collect())
    }

    fn engine_id(&self) -> &'static str {
        "espeak-ng"
    }

    /// #237: without a boundary callback eSpeak streams chunks as it
    /// synthesises; with one the utterance is buffered so events can
    /// precede their PCM (upstream only attaches them to the final
    /// chunk).
    fn streams_at(&self, request: crate::engine::RequestShape<'_>) -> bool {
        request.wants_audio && !request.wants_boundaries
    }
}
