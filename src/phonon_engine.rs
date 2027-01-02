//! Phonon TTS engine (gradium-ai/xn-ptts, crate `ptts`) behind the
//! [`TtsEngine`] trait: pure-Rust on-device synthesis with
//! native frame-by-frame streaming.
//!
//! Phonon is built on the same Kyutai Pocket TTS lineage as our
//! `pocket` engine, on the `xn` tensor runtime instead of `ort`. It is
//! the lightest engine we ship: 31m/40m params, q8 weights ~65-75 MB,
//! ~95 MB on an iPhone, 20-40x realtime on Apple silicon and 2.3x on a
//! Raspberry Pi 5, with sub-20 ms time-to-first-audio.
//!
//! # Licensing (documented, optional)
//! The code is MIT OR Apache-2.0 and the English Phonon 31m model is
//! Apache-2.0, but **Phonon 40m (the 15-language models) is
//! CC-BY-NC 4.0** (non-commercial) and voices carry their own terms.
//! The engine is an opt-in feature; the MODEL is a user-supplied
//! artifact (like the MMS aligner), so what ships in the binaries is
//! the code, and the user's choice of model decides the terms. See
//! `docs/engines.md` and the release notices.
//!
//! # What this engine supports
//! Plain text, streaming audio (native), voice selection, per-call
//! language normalization, temperature/seed sampling, volume as PCM
//! gain, rate as a pitch-preserving WSOLA stretch (buffered path; a
//! rate other than 1.0 switches live delivery to buffered). NOT
//! supported (the model has no API): SSML (stripped/expanded like
//! omnivoice), word events (estimated from the delivered audio; the
//! `word-align` middleware can upgrade them), marks, pitch,
//! pause/resume.

use crate::engine::{OnAudioCallback, OnBoundaryCallback, OnMarkCallback, TtsEngine};
use crate::types::{TtsError, TtsResult, Voice};
use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

/// Whether the delivery for these settings is live (#237): the rate
/// stretch needs the whole utterance, so only rate 1.0 can stream; with
/// a boundary consumer the `streaming` credential switches the in-step
/// buffered default to live.
fn live_delivery(rate: f32, wants_boundaries: bool, streaming_cred: bool) -> bool {
    (rate - 1.0).abs() < f32::EPSILON && (!wants_boundaries || streaming_cred)
}

/// The checkpoint's output rate (the Mimi codec's 24 kHz; the live
/// tests assert it from the delivered audio).
pub(crate) const PHONON_SAMPLE_RATE: u32 = 24_000;

/// Construction and per-engine parameters for [`PhononEngine`].
#[derive(Clone, Debug)]
pub struct PhononParams {
    /// The checkpoint folder (config.json, tokenizer.json, weights,
    /// voices/).
    pub model_path: String,
    /// Default voice name (one of the checkpoint's registered voices).
    pub voice: Option<String>,
    /// Text-normalization language (BCP-47 or the model code; default
    /// `"en"`; `"none"` disables normalization).
    pub language: String,
    /// Weight quantization override: `f32`, `q8` (default when the file
    /// exists), `q8_1`, `q8k`, `q6k`, `q5_0`, `q5_1`. Empty = auto.
    pub quant: String,
    /// Sampling temperature (None = the model default).
    pub temperature: Option<f32>,
    /// Sampling seed (None = the model default).
    pub seed: Option<u64>,
    /// Extra voice file (`.safetensors` from the voice catalog or
    /// Gradium Studio): registered under its file stem and usable as a
    /// voice. NOTE: the released checkpoints ship NO speaker encoder,
    /// so cloning from raw audio is not supported by them — a voice
    /// FILE is the way to bring a voice.
    pub voice_file: Option<String>,
    /// Live streaming delivery (#213): hand audio chunks over as the
    /// runtime produces them even when a boundary callback is
    /// registered (boundaries then follow after the audio, estimated
    /// over the delivered total). Default `false` keeps the #198
    /// in-step buffered delivery for boundary consumers — hosts with
    /// a no-audio watchdog (e.g. macOS's 10 s rule) opt in here.
    pub streaming: bool,
}

impl Default for PhononParams {
    fn default() -> Self {
        Self {
            model_path: String::new(),
            voice: None,
            language: "en".to_string(),
            quant: String::new(),
            temperature: None,
            seed: None,
            voice_file: None,
            streaming: false,
        }
    }
}

/// Phonon TTS engine: a loaded checkpoint behind a mutex (its calls
/// block and run one at a time, per the runtime's contract).
pub struct PhononEngine {
    synth: Mutex<Synth>,
    params: PhononParams,
    /// Cooperative stop: the stream loop checks it between chunks and
    /// drops the SpeechStream, which ends generation.
    stop_requested: AtomicBool,
}

#[allow(clippy::missing_fields_in_debug)] // the Synth is opaque (no Debug)
impl std::fmt::Debug for PhononEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhononEngine")
            .field("params", &self.params)
            .field(
                "stop_requested",
                &self.stop_requested.load(Ordering::Relaxed),
            )
            .finish()
    }
}

/// Map a BCP-47 tag (or bare language code) to the model's
/// normalization language. `None` = the model has no normalizer for
/// it (falls back to OFF, text as written).
fn lang_for(tag: &str) -> Option<Lang> {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(match primary.as_str() {
        "en" => Lang::En,
        "fr" => Lang::Fr,
        "de" => Lang::De,
        "es" => Lang::Es,
        "pt" => Lang::Pt,
        "ar" => Lang::Ar,
        "hi" => Lang::Hi,
        "ko" => Lang::Ko,
        "pl" => Lang::Pl,
        "sv" => Lang::Sv,
        "fi" => Lang::Fi,
        "no" | "nb" | "nn" => Lang::No,
        "it" => Lang::It,
        "nl" => Lang::Nl,
        "ja" => Lang::Ja,
        _ => return None,
    })
}

/// The quantization credential → Quant, else auto-detect from the files
/// present (q8 GGUF preferred when both exist, matching the runtime).
fn resolve_quant(dir: &std::path::Path, cred: &str) -> Quant {
    match cred.trim().to_ascii_lowercase().as_str() {
        "f32" => return Quant::F32,
        "q8" | "q8_0" => return Quant::Q80,
        "q8_1" => return Quant::Q81,
        "q8k" | "q8_k" => return Quant::Q8k,
        "q6k" | "q6_k" => return Quant::Q6k,
        "q5_0" | "q50" => return Quant::Q50,
        "q5_1" | "q51" => return Quant::Q51,
        _ => {}
    }
    if dir.join("model.q8.gguf").is_file() {
        Quant::Q80
    } else {
        Quant::F32
    }
}

/// ISO 639-3 for the languages Phonon normalizes (the 15 the model
/// supports), else the primary subtag unchanged.
fn iso639_3_for(tag: &str) -> String {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match primary.as_str() {
        "en" => "eng",
        "fr" => "fra",
        "de" => "deu",
        "es" => "spa",
        "pt" => "por",
        "ar" => "ara",
        "hi" => "hin",
        "ko" => "kor",
        "pl" => "pol",
        "sv" => "swe",
        "fi" => "fin",
        "no" | "nb" | "nn" => "nor",
        "it" => "ita",
        "nl" => "nld",
        "ja" => "jpn",
        other => other,
    }
    .to_string()
}

impl PhononEngine {
    /// Create the engine: load the checkpoint (the slow call) and build
    /// the synthesizer.
    ///
    /// # Errors
    /// When `model_path` is empty/missing or the runtime fails to load
    /// the checkpoint.
    pub fn new(params: PhononParams) -> TtsResult<Self> {
        if params.model_path.is_empty() {
            return Err(TtsError("phonon: modelPath is required".into()));
        }
        let dir = PathBuf::from(&params.model_path);
        let quant = resolve_quant(&dir, &params.quant);
        let checkpoint = Checkpoint::resolve(
            &dir,
            ResolveOptions {
                quant,
                weights: None,
            },
        )
        .map_err(|e| TtsError(format!("phonon: load {}: {e}", dir.display())))?;
        let normalize = if params.language == "none" {
            ptts::preprocess::Normalize::OFF
        } else {
            lang_for(&params.language).map_or(ptts::preprocess::Normalize::OFF, Into::into)
        };
        let mut builder = checkpoint.builder(normalize).device(DeviceKind::Cpu);
        if let Some(v) = params.voice.as_deref().filter(|v| !v.is_empty()) {
            builder = builder.voice(v);
        }
        if let Some(temp) = params.temperature {
            builder = builder.temperature(temp);
        }
        if let Some(seed) = params.seed {
            builder = builder.seed(seed);
        }
        let mut synth = builder
            .build()
            .map_err(|e| TtsError(format!("phonon: build synthesizer: {e}")))?;
        checkpoint.register_voices(&mut synth);
        if let Some(path) = params.voice_file.as_deref().filter(|p| !p.is_empty()) {
            let path = std::path::Path::new(path);
            let stem = path
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or("custom")
                .to_string();
            if synth.voices().contains(&stem) {
                eprintln!(
                    "phonon: voice file {} registers as '{stem}', replacing the checkpoint voice of that name",
                    path.display()
                );
            }
            synth
                .add_voice_file(&stem, path)
                .map_err(|e| TtsError(format!("phonon: add voice file {}: {e}", path.display())))?;
        }
        Ok(Self {
            synth: Mutex::new(synth),
            params,
            stop_requested: AtomicBool::new(false),
        })
    }

    /// Per-call speech options: the `voice` arg wins, else the configured
    /// default voice.
    fn options(&self, voice: Option<&str>) -> SpeechOptions {
        let mut opts = SpeechOptions::default();
        if let Some(v) = voice.filter(|v| !v.is_empty() && *v != "default").or(self
            .params
            .voice
            .as_deref()
            .filter(|v| !v.is_empty()))
        {
            opts.voice = Some(v.to_string());
        }
        opts
    }
}

impl TtsEngine for PhononEngine {
    // One cohesive live/buffered delivery state machine (#198); the
    // two paths share the emit closure and stop discipline.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        _pitch: f32,
        volume: f32,
        mut on_audio: Option<OnAudioCallback>,
        mut on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        // SSML: the model has no parser. Reuse the engines' derivation
        // (expand <speak> input under ssml-expand, strip otherwise).
        let plain = if text.trim_start().to_lowercase().starts_with("<speak") {
            #[cfg(feature = "ssml-expand")]
            {
                crate::ssml_expand::expand_ssml_to_text(text)
                    .unwrap_or_else(|| crate::engine::strip_ssml_to_text(text))
            }
            #[cfg(not(feature = "ssml-expand"))]
            {
                crate::engine::strip_ssml_to_text(text)
            }
        } else {
            text.to_string()
        };

        let gain = volume.clamp(0.0, 4.0);
        let opts = self.options(voice);

        // f32 -> PCM16 LE with the volume gain, shared by both paths.
        let mut emit_audio = |samples: &[f32]| {
            if let Some(cb) = on_audio.as_mut() {
                let mut bytes = Vec::with_capacity(samples.len() * 2);
                for s in samples {
                    let v = (s * gain).clamp(-1.0, 1.0);
                    #[allow(clippy::cast_possible_truncation)]
                    let pcm = (v * 32_767.0) as i16;
                    bytes.extend_from_slice(&pcm.to_le_bytes());
                }
                cb(&bytes);
            }
        };

        {
            let synth = self.synth.lock().unwrap_or_else(PoisonError::into_inner);
            // Reset INSIDE the lock: a second speak blocked on the mutex
            // must not clear a stop requested for the utterance in
            // flight (loop-review finding).
            self.stop_requested.store(false, Ordering::Relaxed);
            let stream = synth
                .stream_with(&plain, &opts)
                .map_err(|e| TtsError(format!("phonon: synthesis failed: {e}")))?;
            // Live streaming only at rate 1.0: a rate stretch needs
            // the whole utterance buffered (below).
            if (on_boundary.is_none() || self.params.streaming) && (rate - 1.0).abs() < f32::EPSILON
            {
                // Live path: chunks handed over as produced, first
                // audio as soon as the runtime yields it. With a
                // boundary consumer + streaming (#213), estimated
                // boundaries follow after the audio (v1.21.4
                // semantics, now with real char offsets) — hosts with
                // a no-audio watchdog (macOS's 10 s rule) choose this
                // over the in-step buffered path below.
                let mut delivered = 0usize; // f32 samples
                let mut stopped = false;
                for chunk in stream {
                    if self.stop_requested.load(Ordering::Relaxed) {
                        stopped = true;
                        break; // dropping the stream ends generation
                    }
                    let samples =
                        chunk.map_err(|e| TtsError(format!("phonon: synthesis failed: {e}")))?;
                    delivered += samples.len();
                    emit_audio(&samples);
                }
                if !stopped {
                    if let Some(cb) = on_boundary.as_deref_mut() {
                        #[allow(clippy::cast_precision_loss)]
                        let total_secs = delivered as f32 / PHONON_SAMPLE_RATE as f32;
                        if total_secs > 0.0 {
                            let estimates =
                                crate::engine::weighted_boundaries_scaled(&plain, total_secs);
                            let estimate_plan =
                                crate::boundaries::EstimatePlan::from_estimates(&estimates, &plain);
                            for i in 0..estimate_plan.len() {
                                if self.stop_requested.load(Ordering::Relaxed) {
                                    break;
                                }
                                let e = estimate_plan.event(i).expect("index in range");
                                cb(&e.word, e.start_s, e.end_s, e.char_offset, e.char_len, true);
                            }
                        }
                    }
                }
            } else {
                // #198: with a boundary consumer registered, buffer
                // the utterance, then hand audio and the (estimated,
                // duration-scaled) boundaries over in step — the
                // EstimateFirer batch pattern sherpa-onnx uses: each
                // word fires once the audio before it has been handed
                // over, instead of every boundary landing after the
                // last chunk (hosts that place events at the current
                // audio position, e.g. SAPI 5, highlighted the whole
                // sentence at the end). The runtime exposes no total
                // duration up front, so live estimates cannot be
                // computed; the live path above stays streaming.
                // No native timings (the word-align middleware can
                // make these real).
                let mut all: Vec<f32> = Vec::new();
                let mut gen_err: Option<TtsError> = None;
                for chunk in stream {
                    if self.stop_requested.load(Ordering::Relaxed) {
                        break; // dropping the stream ends generation
                    }
                    match chunk {
                        Ok(samples) => all.extend_from_slice(&samples),
                        Err(e) => {
                            gen_err = Some(TtsError(format!("phonon: synthesis failed: {e}")));
                            break;
                        }
                    }
                }
                if let Some(e) = gen_err {
                    // Mirror the live path: audio generated before the
                    // failure was already handed over there, so hand
                    // over the buffered prefix here, then report.
                    if !all.is_empty() {
                        emit_audio(&all);
                    }
                    return Err(e);
                }
                if self.stop_requested.load(Ordering::Relaxed) {
                    // Stopped during generation: the buffered audio
                    // was never emitted, so drop it — unlike the live
                    // path there is nothing already-heard to honour,
                    // and playing a stopped utterance back would
                    // defeat the stop action (#198 loop review).
                    return Ok(());
                }
                // Rate: pitch-preserving WSOLA stretch of the whole
                // buffer (estimates below derive from the stretched
                // length, so boundaries stay aligned) — after the stop
                // check, so a stopped utterance is never stretched.
                let all = if (rate - 1.0).abs() > f32::EPSILON {
                    crate::engine::time_stretch(&all, f64::from(rate), PHONON_SAMPLE_RATE)
                } else {
                    all
                };
                #[allow(clippy::cast_precision_loss)]
                let total_secs = all.len() as f32 / PHONON_SAMPLE_RATE as f32;
                if total_secs > 0.0 {
                    let estimates = crate::engine::weighted_boundaries_scaled(&plain, total_secs);
                    let estimate_plan =
                        crate::boundaries::EstimatePlan::from_estimates(&estimates, &plain);
                    let mut firer = crate::boundaries::EstimateFirer::new(estimate_plan, 1.0);
                    #[allow(clippy::cast_precision_loss)]
                    let total = all.len() as u64;
                    let planned =
                        firer.plan_batch(0, Some(1), total, total, Some(PHONON_SAMPLE_RATE));
                    firer.deliver(
                        &planned,
                        total,
                        &mut |e| {
                            // A stop pressed during delivery (e.g. from
                            // inside a blocking playback callback) halts
                            // further events, like the live path.
                            if self.stop_requested.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Some(cb) = on_boundary.as_deref_mut() {
                                cb(&e.word, e.start_s, e.end_s, e.char_offset, e.char_len, true);
                            }
                        },
                        &mut |from, to| {
                            if self.stop_requested.load(Ordering::Relaxed) {
                                return;
                            }
                            let from = usize::try_from(from).unwrap_or(usize::MAX);
                            let to = usize::try_from(to).unwrap_or(usize::MAX);
                            emit_audio(&all[from..to]);
                        },
                    );
                }
            }
        }
        // `rate` is applied as a pitch-preserving stretch on the
        // buffered path (the live path is gated to rate 1.0 above);
        // `pitch` is not applied here — the model has no pitch
        // control and this engine does not post-process pitch.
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
        // The runtime's calls are blocking already.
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

    fn stop(&self) -> TtsResult<()> {
        self.stop_requested.store(true, Ordering::Relaxed);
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
        // Collect the (already streaming) PCM into one buffer, then
        // wrap it in a WAV header at the model's 24 kHz.
        let pcm: Mutex<Vec<u8>> = Mutex::new(Vec::new());
        self.speak(
            text,
            voice,
            rate,
            pitch,
            volume,
            Some(&mut |chunk: &[u8]| {
                pcm.lock().map(|mut b| b.extend_from_slice(chunk)).ok();
            }),
            None,
            None,
        )?;
        let pcm = pcm.into_inner().unwrap_or_else(PoisonError::into_inner);
        if pcm.is_empty() {
            return Err(TtsError("phonon: synthesis produced no audio".into()));
        }
        crate::engine::pcm16_mono_to_wav(&pcm, Some(PHONON_SAMPLE_RATE))
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        let synth = self.synth.lock().unwrap_or_else(PoisonError::into_inner);
        let names = synth.voices();
        // The voice files are language-agnostic (one checkpoint speaks
        // what its model supports); the tag is the configured
        // normalization language.
        let bcp47 = self.params.language.clone();
        let display = if bcp47.is_empty() {
            String::new()
        } else {
            crate::types::locale_display_name(&bcp47)
        };
        Ok(names
            .into_iter()
            .map(|name| Voice {
                id: name.clone(),
                name,
                gender: crate::types::Gender::Unknown,
                provider: "phonon".to_string(),
                language_codes: vec![crate::types::LanguageCode {
                    bcp47: bcp47.clone(),
                    iso639_3: iso639_3_for(&bcp47),
                    display: display.clone(),
                }],
            })
            .collect())
    }

    fn engine_id(&self) -> &'static str {
        "phonon"
    }

    /// Phonon's fixed output rate.
    fn output_sample_rate(&self) -> u32 {
        PHONON_SAMPLE_RATE
    }

    fn streams_at(&self, request: crate::engine::RequestShape<'_>) -> bool {
        request.wants_audio
            && live_delivery(
                request.rate,
                request.wants_boundaries,
                self.params.streaming,
            )
    }

    fn check_credentials_status(&self) -> TtsResult<crate::engine::CredentialCheck> {
        // Local engine: the checkpoint loaded at construction.
        Ok(crate::engine::CredentialCheck::Verified)
    }
}

#[cfg(test)]
mod tests {
    use super::live_delivery;

    /// #237: only rate 1.0 streams; a boundary consumer needs the
    /// `streaming` credential to get live delivery.
    #[test]
    fn live_delivery_follows_rate_and_streaming_credential() {
        assert!(live_delivery(1.0, false, false));
        assert!(live_delivery(1.0, false, true));
        assert!(
            !live_delivery(1.0, true, false),
            "boundaries: buffered by default"
        );
        assert!(
            live_delivery(1.0, true, true),
            "streaming credential opts in"
        );
        assert!(
            !live_delivery(0.825, false, false),
            "a rate stretch buffers"
        );
        assert!(!live_delivery(0.825, false, true));
        assert!(!live_delivery(1.5, true, true));
    }
    use super::*;

    #[test]
    fn params_default() {
        let p = PhononParams::default();
        assert_eq!(p.language, "en");
        assert!(p.model_path.is_empty(), "no default model path");
        assert!(p.voice.is_none());
        assert_eq!(p.quant, "");
        assert!(
            !p.streaming,
            "buffered in-step delivery is the default (#213)"
        );
        let _ = p.temperature;
    }

    #[test]
    fn engine_new_requires_model_path() {
        assert!(PhononEngine::new(PhononParams::default()).is_err());
    }

    #[test]
    fn language_mapping() {
        assert!(matches!(lang_for("en"), Some(Lang::En)));
        assert!(matches!(lang_for("de-DE"), Some(Lang::De)));
        assert!(matches!(lang_for("pt-BR"), Some(Lang::Pt)));
        assert!(matches!(lang_for("nb-NO"), Some(Lang::No)));
        assert!(lang_for("xx").is_none());
    }

    #[test]
    fn quant_resolution() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // No q8 file: f32 default; explicit credential wins.
        assert!(matches!(resolve_quant(tmp.path(), ""), Quant::F32));
        assert!(matches!(resolve_quant(tmp.path(), "q8"), Quant::Q80));
        assert!(matches!(resolve_quant(tmp.path(), "q6k"), Quant::Q6k));
    }

    /// #198: with a boundary callback registered, estimated word
    /// boundaries are delivered IN STEP with the audio (each word
    /// fires once the audio before it has been handed over), not all
    /// after the last chunk — and they carry real char offsets into
    /// the spoken text instead of -1. Cache-gated like the installer
    /// retry test: skips when the 31m checkpoint is not installed.
    #[test]
    fn boundaries_interleave_with_audio() {
        use std::sync::{Arc, Mutex};
        // The installed location, or the layout earlier manual
        // installs used (~/.cache/rust-tts-wrapper/phonon-31m-en).
        let model_path = crate::phonon_model_source::resolve_installed_files("phonon-31m-en")
            .or_else(|| {
                let dir = std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".cache/rust-tts-wrapper/phonon-31m-en"))?;
                (dir.join("config.json").is_file() && dir.join("model.q8.gguf").is_file())
                    .then(|| dir.to_string_lossy().into_owned())
            });
        let Some(model_path) = model_path else {
            eprintln!("skipping: phonon-31m-en not installed locally");
            return;
        };
        let engine = PhononEngine::new(PhononParams {
            model_path,
            ..PhononParams::default()
        })
        .expect("engine loads");
        // Ordered event log: "A" per audio callback, "B:<word>@<off>"
        // per boundary.
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_audio = Arc::clone(&log);
        let log_boundary = Arc::clone(&log);
        let text = "Hello from Phonon boundaries today.";
        engine
            .speak(
                text,
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut move |_bytes: &[u8]| {
                    log_audio.lock().expect("log").push("A".to_string());
                }),
                Some(&mut move |word: &str,
                                _start: f32,
                                _end: f32,
                                off: i32,
                                len: i32,
                                _est: bool| {
                    log_boundary
                        .lock()
                        .expect("log")
                        .push(format!("B:{word}@{off}+{len}"));
                }),
                None,
            )
            .expect("speak");
        let log = log.lock().expect("log");
        let first_b = log.iter().position(|e| e.starts_with("B:"));
        let last_a = log.iter().rposition(|e| e == "A");
        let (Some(first_b), Some(last_a)) = (first_b, last_a) else {
            panic!("expected audio and boundaries, got {log:?}");
        };
        assert!(
            first_b < last_a,
            "first boundary must fire before the last audio chunk: {log:?}"
        );
        let boundaries: Vec<&String> = log.iter().filter(|e| e.starts_with("B:")).collect();
        assert_eq!(boundaries.len(), 5, "one per word: {log:?}");
        for b in &boundaries {
            let (word, range) = b[2..].split_once('@').expect("word@off");
            let (off, len) = range.split_once('+').expect("off+len");
            let off: usize = off.parse().expect("offset parses");
            let len: usize = len.parse().expect("len parses");
            assert_eq!(&text[off..off + len], word, "offset resolves: {b}");
        }
    }

    /// #213: with `streaming: true`, audio is delivered live and the
    /// estimated boundaries follow after it (v1.21.4 semantics) —
    /// the opposite ordering of the buffered in-step path above,
    /// with the same real char offsets. Cache-gated like the
    /// interleave test.
    #[test]
    fn streaming_boundaries_follow_audio() {
        use std::sync::{Arc, Mutex};
        let model_path = crate::phonon_model_source::resolve_installed_files("phonon-31m-en")
            .or_else(|| {
                let dir = std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".cache/rust-tts-wrapper/phonon-31m-en"))?;
                (dir.join("config.json").is_file() && dir.join("model.q8.gguf").is_file())
                    .then(|| dir.to_string_lossy().into_owned())
            });
        let Some(model_path) = model_path else {
            eprintln!("skipping: phonon-31m-en not installed locally");
            return;
        };
        let engine = PhononEngine::new(PhononParams {
            model_path,
            streaming: true,
            ..PhononParams::default()
        })
        .expect("engine loads");
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_audio = Arc::clone(&log);
        let log_boundary = Arc::clone(&log);
        let text = "Hello from Phonon boundaries today.";
        engine
            .speak(
                text,
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut move |_bytes: &[u8]| {
                    log_audio.lock().expect("log").push("A".to_string());
                }),
                Some(
                    &mut move |word: &str, _s: f32, _e: f32, off: i32, len: i32, _est: bool| {
                        log_boundary
                            .lock()
                            .expect("log")
                            .push(format!("B:{word}@{off}+{len}"));
                    },
                ),
                None,
            )
            .expect("speak");
        let log = log.lock().expect("log");
        let first_b = log.iter().position(|e| e.starts_with("B:"));
        let last_a = log.iter().rposition(|e| e == "A");
        let (Some(first_b), Some(last_a)) = (first_b, last_a) else {
            panic!("expected audio and boundaries, got {log:?}");
        };
        assert!(
            first_b > last_a,
            "streaming boundaries follow the audio: {log:?}"
        );
        let boundaries: Vec<&String> = log.iter().filter(|e| e.starts_with("B:")).collect();
        assert_eq!(boundaries.len(), 5, "one per word: {log:?}");
        for b in &boundaries {
            let (word, range) = b[2..].split_once('@').expect("word@off");
            let (off, len) = range.split_once('+').expect("off+len");
            let off: usize = off.parse().expect("offset parses");
            let len: usize = len.parse().expect("len parses");
            assert_eq!(&text[off..off + len], word, "offset resolves: {b}");
        }
    }

    /// #213 pin: the factory credential `"streaming": "true"` reaches
    /// PhononParams (a typo'd key would silently keep buffered
    /// delivery). Cache-gated like the ordering tests above.
    #[test]
    fn factory_streaming_credential_enables_live_delivery() {
        use std::sync::{Arc, Mutex};
        let model_path = crate::phonon_model_source::resolve_installed_files("phonon-31m-en")
            .or_else(|| {
                let dir = std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".cache/rust-tts-wrapper/phonon-31m-en"))?;
                (dir.join("config.json").is_file() && dir.join("model.q8.gguf").is_file())
                    .then(|| dir.to_string_lossy().into_owned())
            });
        let Some(model_path) = model_path else {
            eprintln!("skipping: phonon-31m-en not installed locally");
            return;
        };
        let creds = format!(
            r#"{{"modelPath":{},"streaming":"true"}}"#,
            serde_json::Value::String(model_path)
        );
        let engine = crate::factory::create_engine("phonon", &creds).expect("engine via factory");
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_audio = Arc::clone(&log);
        let log_boundary = Arc::clone(&log);
        engine
            .speak(
                "Hello from Phonon boundaries today.",
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut move |_bytes: &[u8]| {
                    log_audio.lock().expect("log").push("A".to_string());
                }),
                Some(
                    &mut move |_w: &str, _s: f32, _e: f32, _o: i32, _l: i32, _est: bool| {
                        log_boundary.lock().expect("log").push("B".to_string());
                    },
                ),
                None,
            )
            .expect("speak");
        let log = log.lock().expect("log");
        let first_b = log.iter().position(|e| e == "B");
        let last_a = log.iter().rposition(|e| e == "A");
        let (Some(first_b), Some(last_a)) = (first_b, last_a) else {
            panic!("expected audio and boundaries, got {log:?}");
        };
        assert!(
            first_b > last_a,
            "factory streaming credential must enable live delivery: {log:?}"
        );
    }
}
