//! Sherpa-ONNX offline TTS engine with model registry.

use crate::boundaries::{EstimateFirer, EstimatePlan};
use crate::engine::{
    pcm16_mono_to_wav, OnAudioCallback, OnBoundaryCallback, OnMarkCallback, TtsEngine,
};
use crate::types::{
    Gender, LanguageCode, SherpaLanguage, SherpaModelInfo, TtsError, TtsResult, Voice,
};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Shared cancellation flag — set by `stop()`, read by the progress callback.
static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Advanced by every `stop()` (same process-wide scope as the flag
/// above): a request is cancelled when this moves after it started, so
/// a queued later request cannot clear the flag out from under the
/// running one (#235 review).
static CANCEL_GENERATION: AtomicU64 = AtomicU64::new(0);

/// #139: in-process cpal playback for the local-play path
/// (Linux/macOS, `speaker` feature) — mirrors WASAPI's contract.
#[cfg(all(target_os = "linux", feature = "speaker", feature = "sherpaonnx"))]
mod cpal_player;

#[cfg(all(target_os = "linux", feature = "speaker", feature = "sherpaonnx"))]
use cpal_player::play_pcm_cpal;

// The sherpa-onnx generate callback must be 'static, but speak() holds the
// caller's on_audio/on_boundary borrows only for the method body. The C++
// runtime invokes the callback synchronously on the same thread inside the
// generate call, so we stash the callback pointers here for the duration
// (same technique as VISEME_CB in the cloud engine) and clear them after.
// Synthesis per engine instance is serialised by the tts_instance mutex.
type AudioCbPtr = *mut dyn FnMut(&[u8]);
type BoundaryCbPtr = *mut dyn FnMut(&str, f32, f32, i32, i32, bool);

thread_local! {
    static STREAM_AUDIO_CB: std::cell::RefCell<Option<AudioCbPtr>> =
        const { std::cell::RefCell::new(None) };
    static STREAM_BOUNDARY_CB: std::cell::RefCell<Option<BoundaryCbPtr>> =
        const { std::cell::RefCell::new(None) };
}

/// PCM delivery chunk size. Sentence batches arrive whole from the
/// generate progress callback and larger ones are sliced into 8 KB chunks
/// before pushing them through `on_audio` — matching the cloud engines'
/// streamed-chunk shape so callers see the same multi-callback delivery
/// instead of one giant buffer.
const STREAMING_CHUNK_SIZE: usize = 8 * 1024;

/// How many batches sherpa-onnx will deliver, from the `progress` it
/// reports with batch `index` (counted from 0): it passes
/// `(batches done) / (number of batches)`. `None` when `progress` does not
/// fit that shape.
fn batches_from_progress(index: usize, progress: f32) -> Option<usize> {
    if !(progress > 0.0 && progress <= 1.0) {
        return None;
    }
    // A batch index is far inside f64's mantissa.
    #[allow(clippy::cast_precision_loss)]
    let done = (index + 1) as f64;
    let total = (done / f64::from(progress)).round();
    if total < 1.0 || (total * f64::from(progress) - done).abs() > 0.01 {
        return None;
    }
    Some(total as usize)
}

/// One past the last sample of `samples` that carries speech, looking back
/// from the end over at most three seconds of audio. A sentence batch
/// usually ends in a pause, about which the word estimates say nothing;
/// when the pause is longer than that, the speech is taken to end where
/// the look-back starts.
fn speech_end_sample(samples: &[f32], sample_rate: u32) -> u64 {
    let peak = samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    let threshold = (peak * 0.05).max(0.005);
    let look_from = samples.len().saturating_sub(sample_rate as usize * 3);
    let last_loud = samples[look_from..]
        .iter()
        .rposition(|sample| sample.abs() >= threshold);
    match last_loud {
        Some(offset) => (look_from + offset + 1) as u64,
        None => look_from as u64,
    }
}

/// Map a position counted in a batch's own samples onto the samples handed
/// over after volume, pitch and (in proportional rate mode) the residual
/// stretch were applied. Pitch preserves duration, so the mapping is the
/// identity unless a stretch is active; a step that changes the length
/// therefore cannot desynchronise word positions from audio. Consecutive
/// positions map to consecutive delivered ranges, so cutting a batch at
/// such positions hands every delivered sample over exactly once, in order.
fn delivered_sample(position: u64, batch_samples: u64, out_samples: u64) -> usize {
    (position * out_samples / batch_samples) as usize
}

/// Maps a 2-letter ISO 639-1 code to its 3-letter ISO 639-3 equivalent for the
/// languages covered by the Sherpa-ONNX model registry. Falls back to the
/// input when no mapping is known.
fn iso639_3(lang_code: &str) -> String {
    let lower = lang_code.to_ascii_lowercase();
    let two = lower.split(['-', '_']).next().unwrap_or(&lower);
    let three = match two {
        "en" => "eng",
        "zh" => "zho",
        "de" => "deu",
        "fr" => "fra",
        "es" => "spa",
        "ru" => "rus",
        "ar" => "ara",
        "ko" => "kor",
        "ja" => "jpn",
        "it" => "ita",
        "pt" => "por",
        "pl" => "pol",
        "nl" => "nld",
        "tr" => "tur",
        "cs" => "ces",
        "uk" => "ukr",
        "vi" => "vie",
        "th" => "tha",
        "hi" => "hin",
        "bn" => "ben",
        "fa" => "fas",
        "hu" => "hun",
        "el" => "ell",
        "fi" => "fin",
        "sv" => "swe",
        "da" => "dan",
        "no" => "nor",
        "he" => "heb",
        "ms" => "msa",
        "id" => "ind",
        "ro" => "ron",
        "sk" => "slk",
        "bg" => "bul",
        "ca" => "cat",
        "hr" => "hrv",
        "lt" => "lit",
        "lv" => "lav",
        "sr" => "srp",
        "sl" => "slv",
        "et" => "est",
        "tl" => "tgl",
        _ => return lower,
    };
    three.to_string()
}

/// Offline TTS engine using [Sherpa-ONNX](https://github.com/k2-fsa/sherpa-onnx).
pub struct SherpaOnnxEngine {
    models: HashMap<String, SherpaModelInfo>,
    model_dir: PathBuf,
    loaded_model_id: String,
    num_threads: i32,
    /// Supertonic denoising step count (quality knob: 5 low → 12 high,
    /// default 8). Ignored by other model types.
    num_steps: i32,
    /// Optional user-supplied reference clip (path to a 16-bit PCM wav) for
    /// zero-shot voice-cloning models (zipvoice, pocket). When absent the
    /// first bundled `test_wavs/*.wav` is used.
    reference_audio: Option<PathBuf>,
    /// `rateMode` credential (#235): when `proportional`, the total
    /// duration tracks `1/rate` (see [`proportional_plan`]) using a
    /// per-model calibration; the default keeps the model's native
    /// `speed`, whose duration response varies by model.
    proportional_rate: bool,
    /// The model's measured duration-vs-speed calibration (lazily
    /// loaded from the sidecar; guarded because `speak` is `&self`).
    rate_scaling: Mutex<Option<ScalingModel>>,
    /// Which calibration speeds this engine already measured, and how
    /// often (bounded retries, #235).
    calibration_attempts: Mutex<CalibrationAttempts>,
    /// Sampling seed for the zero-shot pocket clones (#239): sherpa's
    /// pocket implementation re-rolls its sampling noise on every call
    /// unless a `seed` generation extra is set, so the same reference
    /// sounded like a different voice each time. 42 by default (matches
    /// omnivoice-local); -1 restores per-call sampling.
    seed: i32,
    /// Transcript matching [`Self::reference_audio`] — required by zipvoice
    /// (its bundled test wavs have known transcripts). Ignored by pocket,
    /// which clones from audio alone.
    reference_text: Option<String>,
    /// `lexiconCompat` credentials option (#82 Phase 2): generate a
    /// sherpa `lexicon.txt` for allowlisted non-English models from
    /// their cached voicegarden language bundle — an interop artifact
    /// for bare-sherpa consumers of the same model dir. The primary
    /// front-end (Phase 3, wrapper-side phonemization) does not need it.
    lexicon_compat: bool,
    /// `lexiconCachePath` credentials option: writable root for
    /// generated lexicons when the model dir is read-only (iOS app
    /// bundles). Defaults to the model root.
    lexicon_cache: Option<PathBuf>,
    /// One-shot latch for compat-generation failure logs: the synthesize
    /// hook re-fires per utterance and a misprovisioned setup never
    /// self-heals, so warn once per engine instance instead of spamming.
    compat_log_once: std::sync::atomic::AtomicBool,
    /// The #82 wrapper-side G2P front-end for this model (feature
    /// `sherpa-g2p`): built once after the bundle provisions, reused
    /// across utterances (word cache + memoized symbol ladder).
    #[cfg(feature = "sherpa-g2p")]
    g2p: Mutex<Option<crate::sherpa_g2p::G2pFrontend>>,
    /// Throttle for bundle-provisioning retries: a failed fetch must be
    /// retryable, but not re-attempted on every utterance while offline.
    #[cfg(feature = "sherpa-g2p")]
    g2p_last_attempt: Mutex<Option<std::time::Instant>>,
    /// One-shot latches for the two DISTINCT G2P failure conditions
    /// (a shared latch would silence the second after the first fired).
    #[cfg(feature = "sherpa-g2p")]
    g2p_provision_fail_logged: std::sync::atomic::AtomicBool,
    #[cfg(feature = "sherpa-g2p")]
    g2p_all_dropped_logged: std::sync::atomic::AtomicBool,
    #[cfg(feature = "sherpa-g2p")]
    g2p_dropped_words_logged: std::sync::atomic::AtomicBool,
    /// once-latch for the MMS digit-normalization drop log (the
    /// codebase's once rule — see `g2p_dropped_words_logged`)
    mms_dropped_logged: std::sync::atomic::AtomicBool,
    provider: Option<String>,
    // Cached ONNX runtime instance. Recreating OfflineTts per speak() is
    // expensive (model loading + ONNX init). Cache it so the first speak()
    // pays the cost and subsequent calls reuse it.
    tts_instance: Mutex<Option<sherpa_onnx::OfflineTts>>,
    /// The rate the cached instance reports (0 until it is loaded): what
    /// sherpa reads from the model's ONNX metadata, i.e. the rate its
    /// audio comes out at. Lock-free so `loaded_sample_rate()` never waits
    /// behind a synthesis holding `tts_instance`.
    runtime_sample_rate: std::sync::atomic::AtomicI32,
}

impl fmt::Debug for SherpaOnnxEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxEngine")
            .field("loaded_model_id", &self.loaded_model_id)
            .field("num_threads", &self.num_threads)
            .field("num_steps", &self.num_steps)
            .field("provider", &self.provider)
            .field(
                "tts_cached",
                &self.tts_instance.lock().is_ok_and(|g| g.is_some()),
            )
            .finish_non_exhaustive()
    }
}

impl SherpaOnnxEngine {
    /// Sample rate in Hz of the loaded model's audio: what the sherpa
    /// instance reports once it is loaded (read from the model's ONNX
    /// metadata — the rate its audio actually comes out at, and the rate
    /// `synthesize` returns and WAVs are written at). Before the first
    /// synthesis loads the model it is the registry's catalogue value;
    /// 0 when the model id is unknown.
    ///
    /// Callers writing WAV files should use this rather than assuming a
    /// rate. The two sources agree for a correct registry; processing
    /// follows the model either way (#244).
    #[must_use]
    pub fn loaded_sample_rate(&self) -> i32 {
        let runtime = self.runtime_sample_rate.load(Ordering::Relaxed);
        if runtime > 0 {
            return runtime;
        }
        self.models
            .get(&self.loaded_model_id)
            .map_or(0, |m| m.sample_rate as i32)
    }

    /// Create a new Sherpa-ONNX engine.
    ///
    /// Credentials JSON keys:
    /// - `modelPath`: directory containing downloaded models (defaults to
    ///   `~/.rust-tts-wrapper/sherpaonnx`)
    /// - `modelId`: id from the registry (e.g. `kokoro-en-v0_19`). Required —
    ///   if absent, no model is loaded and `speak` will return an error rather
    ///   than silently forcing a 305 MB download.
    /// - `numThreads`: ONNX runtime intra-op thread count (default 2).
    /// - `rateMode`: `proportional` makes delivered duration track `1/rate`
    ///   (#235) using a per-model calibration; the default keeps the
    ///   model's native `speed`.
    /// - `numSteps`: Supertonic denoising steps, 5–12 (default 8). Out-of-range
    ///   values fall back to 8. Ignored by non-Supertonic models.
    /// - `referenceAudio`: path to a 16-bit PCM wav used as the cloning
    ///   reference for zero-shot models (zipvoice, pocket). Defaults to the
    ///   model's bundled `test_wavs/` clip.
    /// - `referenceText`: transcript of `referenceAudio` (zipvoice requires
    ///   it to match the audio exactly; pocket ignores it).
    /// - `lexiconCompat`: `"true"` to generate a sherpa `lexicon.txt` for
    ///   allowlisted non-English models from their cached voicegarden
    ///   language bundle (interop option; the wrapper's own front-end
    ///   does not need it — #82 Phase 2).
    /// - `lexiconCachePath`: writable root for generated lexicons when
    ///   the model dir is read-only (defaults to the model root).
    /// - `provider`: `cpu` (default), `coreml`, `cuda`, `directml`, etc.
    #[must_use]
    pub fn new(credentials_json: &str) -> Self {
        let mut model_dir = default_model_dir();
        let mut model_id = String::new();
        let mut num_threads = 2;
        let mut num_steps = 8;
        let mut provider: Option<String> = None;
        let mut reference_audio: Option<PathBuf> = None;
        let mut reference_text: Option<String> = None;
        let mut lexicon_compat = false;
        let mut lexicon_cache: Option<PathBuf> = None;
        // #239: fixed by default so a pocket clone keeps one voice across
        // calls; `seed: -1` restores upstream's per-call sampling.
        let mut seed = 42;
        let mut proportional_rate = false;

        if !credentials_json.is_empty() {
            // Numeric values are coerced to strings so callers can write
            // `{"numThreads": 2}` (JSON number) or `"2"` interchangeably —
            // a strict HashMap<String, String> parse would silently drop
            // the whole object on the first number and leave every option
            // at its default with no error.
            if let Ok(creds) =
                serde_json::from_str::<HashMap<String, serde_json::Value>>(credentials_json)
            {
                let creds: HashMap<String, String> = creds
                    .into_iter()
                    .map(|(k, v)| match v {
                        serde_json::Value::String(s) => (k, s),
                        other => (k, other.to_string()),
                    })
                    .collect();
                if let Some(dir) = creds.get("modelPath") {
                    model_dir = PathBuf::from(dir);
                }
                if let Some(id) = creds.get("modelId") {
                    model_id.clone_from(id);
                }
                if let Some(t) = creds.get("numThreads").and_then(|s| s.parse::<i32>().ok()) {
                    if t > 0 {
                        num_threads = t;
                    }
                }
                if let Some(s) = creds.get("numSteps").and_then(|s| s.parse::<i32>().ok()) {
                    // Clamp to Supertonic's supported quality range. Values
                    // outside 5–12 degrade output or waste compute, so fall
                    // back to the default rather than passing them through.
                    if (5..=12).contains(&s) {
                        num_steps = s;
                    }
                }
                if let Some(p) = creds.get("provider") {
                    if !p.is_empty() {
                        provider = Some(p.clone());
                    }
                }
                if let Some(r) = creds.get("referenceAudio") {
                    if !r.is_empty() {
                        reference_audio = Some(PathBuf::from(r));
                    }
                }
                if let Some(t) = creds.get("referenceText") {
                    if !t.is_empty() {
                        reference_text = Some(t.clone());
                    }
                }
                if let Some(s) = creds.get("seed").and_then(|s| s.parse::<i32>().ok()) {
                    seed = s;
                }
                if let Some(m) = creds.get("rateMode") {
                    proportional_rate = m.eq_ignore_ascii_case("proportional");
                }
                if let Some(v) = creds.get("lexiconCompat") {
                    // accept "true"/"1" (JSON true stringifies to "true")
                    lexicon_compat = v.eq_ignore_ascii_case("true") || v == "1";
                }
                if let Some(v) = creds.get("lexiconCachePath") {
                    if !v.is_empty() {
                        lexicon_cache = Some(PathBuf::from(v));
                    }
                }
            }
        }

        let models = load_models();

        SherpaOnnxEngine {
            models,
            model_dir,
            loaded_model_id: model_id,
            num_threads,
            num_steps,
            provider,
            reference_audio,
            reference_text,
            lexicon_compat,
            lexicon_cache,
            proportional_rate,
            rate_scaling: Mutex::new(None),
            calibration_attempts: Mutex::new(CalibrationAttempts::default()),
            seed,
            compat_log_once: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "sherpa-g2p")]
            g2p: Mutex::new(None),
            #[cfg(feature = "sherpa-g2p")]
            g2p_last_attempt: Mutex::new(None),
            #[cfg(feature = "sherpa-g2p")]
            g2p_provision_fail_logged: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "sherpa-g2p")]
            g2p_all_dropped_logged: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "sherpa-g2p")]
            g2p_dropped_words_logged: std::sync::atomic::AtomicBool::new(false),
            mms_dropped_logged: std::sync::atomic::AtomicBool::new(false),
            tts_instance: Mutex::new(None),
            runtime_sample_rate: std::sync::atomic::AtomicI32::new(0),
        }
    }

    /// Return the map of available models from the registry.
    pub fn available_models(&self) -> &HashMap<String, SherpaModelInfo> {
        &self.models
    }

    /// Phonemize `text` for the loaded model via the wrapper-side G2P
    /// front-end (#82, feature `sherpa-g2p`). Returns per-sentence
    /// codepoint streams for `GenerationConfig::phoneme_codepoints`, or
    /// `None` when the front-end does not apply (no allowlist row, wrong
    /// family, provisioning failed, or nothing survived mapping — then
    /// the plain-text path runs and its own logs say why, once).
    ///
    /// Provisioning (bundle fetch, sha256-verified) happens here, not in
    /// the constructor: constructors stay I/O-free, and a failed fetch
    /// is retried on a later utterance, throttled to one attempt per
    /// minute.
    #[cfg(feature = "sherpa-g2p")]
    fn phonemize_for_model(
        &self,
        model_dir: &std::path::Path,
        model_info: &SherpaModelInfo,
        text: &str,
    ) -> Option<Vec<Vec<i32>>> {
        let id_lower = model_info.id.to_ascii_lowercase();
        if !should_compat_generate_lexicon(&model_info.model_type, &id_lower) {
            return None; // same family gate: vits/piper-family only
        }
        let bundle = crate::sherpa_lang::default_bundle_for_model(model_info)?;

        // build the front-end once; reuse on every utterance after
        let mut g2p = self.g2p.lock().unwrap();
        if g2p.is_none() {
            let last = *self.g2p_last_attempt.lock().unwrap();
            let throttled = last.is_some_and(|t| t.elapsed().as_secs() < 60);
            if throttled {
                return None;
            }
            *self.g2p_last_attempt.lock().unwrap() = Some(std::time::Instant::now());
            match crate::sherpa_g2p::provision_bundle(bundle.archive, bundle.key).and_then(|dir| {
                crate::sherpa_g2p::G2pFrontend::open(
                    &dir,
                    bundle.key,
                    &model_dir.join("tokens.txt"),
                )
                .map_err(|e| e.to_string())
            }) {
                Ok(fe) => {
                    *g2p = Some(fe);
                }
                Err(e) => {
                    if !self.g2p_provision_fail_logged.swap(true, Ordering::Relaxed) {
                        eprintln!(
                            "sherpa: G2P front-end unavailable for '{}' (bundle '{}'): {e} \
                             — retrying on a later utterance; the text path is used meanwhile",
                            model_info.id, bundle.key
                        );
                    }
                    return None;
                }
            }
        }
        let fe = g2p.as_mut().expect("just initialised");
        // zh bundle: expand figures whole-text first so `%` and a
        // leading `-` survive the per-token core trim (#231 loop-2)
        let expanded = crate::sherpa_g2p::preexpand_for_bundle(bundle.key, text);
        match fe.phonemize(&expanded) {
            r if !r.sentences.is_empty() => {
                // latched: a permanently unmappable word would log on
                // every utterance otherwise (the codebase's once rule)
                if r.dropped > 0 && !self.g2p_dropped_words_logged.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "sherpa: G2P dropped {}/{} words (unmappable after OOV fallback)",
                        r.dropped, r.words
                    );
                }
                Some(r.sentences)
            }
            r => {
                // everything dropped (or empty text): sherpa treats
                // empty codepoints as "use the text argument", so fall
                // back explicitly — do not synthesize silence
                if r.dropped > 0 && !self.g2p_all_dropped_logged.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "sherpa: G2P dropped every word ({}/{}); using the text path",
                        r.dropped, r.words
                    );
                }
                None
            }
        }
    }

    /// Resolve the reference clip for zero-shot cloning models: the
    /// user-supplied `referenceAudio` credentials path wins, else the first
    /// wav bundled under the model's `test_wavs/`.
    fn resolve_reference_audio(&self, model_dir: &std::path::Path) -> TtsResult<(Vec<f32>, i32)> {
        let wav = match &self.reference_audio {
            Some(p) => p.clone(),
            None => bundled_reference_wav(model_dir).ok_or_else(|| {
                TtsError(format!(
                    "no reference audio for zero-shot cloning: pass a 'referenceAudio' \
                     path in credentials, or bundle a wav under {}/test_wavs/",
                    model_dir.display()
                ))
            })?,
        };
        read_wav_mono_16bit(&wav)
    }

    /// Resolve the reference transcript (zipvoice only): the
    /// user-supplied `referenceText` credential wins, else the known
    /// transcript for a bundled sherpa-onnx test wav.
    fn resolve_reference_text(&self, model_dir: &std::path::Path) -> TtsResult<String> {
        if let Some(t) = &self.reference_text {
            return Ok(t.clone());
        }
        let wav = self
            .reference_audio
            .clone()
            .or_else(|| bundled_reference_wav(model_dir));
        if let Some(name) = wav
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
        {
            if let Some((_, text)) = ZIPVOICE_TEST_WAV_TRANSCRIPTS
                .iter()
                .find(|(known, _)| *known == name)
            {
                return Ok(text.to_string());
            }
        }
        Err(TtsError(
            "zipvoice requires the reference clip's exact transcript: pass \
             'referenceText' in credentials (it must match 'referenceAudio' \
             verbatim — a mismatch audibly degrades the clone)"
                .into(),
        ))
    }
}

/// Default directory for downloaded Sherpa-ONNX models.
/// The engine's model directory: `TTS_MODELS_DIR` overrides the base
/// (sandbox/Flatpak — #102), then `~/.rust-tts-wrapper`, then
/// `/sherpaonnx`. Shared by the engine AND the model installer (one
/// resolution, no replica).
pub(crate) fn default_model_dir() -> PathBuf {
    let base = std::env::var_os("TTS_MODELS_DIR").map_or_else(
        || {
            let home = std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join(".rust-tts-wrapper")
        },
        PathBuf::from,
    );
    base.join("sherpaonnx")
}

/// Parse the embedded `models.json` into a hashmap.
fn load_models() -> HashMap<String, SherpaModelInfo> {
    // Convert the typed registry crate into the wrapper's public
    // SherpaModelInfo shape (API-compatible with the old embedded copy).
    sherpa_onnx_models::models()
        .iter()
        .map(|(id, m)| {
            (
                id.clone(),
                SherpaModelInfo {
                    id: m.id.clone(),
                    model_type: m.model_type.clone(),
                    engines: m.engines.clone(),
                    name: m.name.clone(),
                    language: m
                        .language
                        .iter()
                        .map(|l| SherpaLanguage {
                            lang_code: l.lang_code.clone(),
                            language_name: l.language_name.clone(),
                            country: l.country.clone(),
                        })
                        .collect(),
                    sample_rate: m.sample_rate,
                    num_speakers: m.num_speakers,
                    quality: m.quality.clone(),
                    url: m.url.clone(),
                    compression: m.compression,
                    filesize_mb: m.filesize_mb,
                    license: m.license.clone(),
                    license_url: m.license_url.clone(),
                    voice_names: m.voice_names.clone().unwrap_or_default(),
                    g2p_bundle: m.g2p_bundle.clone(),
                },
            )
        })
        .collect()
}

/// #201: sherpa-onnx has no SSML support. A `<speak>` document
/// (`tts_speak_ssml`) handed over raw reaches the model's text
/// front-end with its attributes intact, and they get spoken
/// ("version one point zero, xmlns http..."). Convert such input to
/// the plain text the other no-SSML engines synthesize (expand under
/// ssml-expand, strip otherwise; the same detection
/// `EstimatePlan::build` uses). Non-SSML text returns `None` and is
/// spoken untouched.
fn ssml_document_to_plain(text: &str) -> Option<String> {
    if !text.trim_start().to_ascii_lowercase().starts_with("<speak") {
        return None;
    }
    #[cfg(feature = "ssml-expand")]
    {
        Some(
            crate::ssml_expand::expand_ssml_to_text(text)
                .unwrap_or_else(|| crate::engine::strip_ssml_to_text(text)),
        )
    }
    #[cfg(not(feature = "ssml-expand"))]
    {
        Some(crate::engine::strip_ssml_to_text(text))
    }
}

/// Does this model read text through sherpa's CJK (Chinese lexicon)
/// front-end, whose per-character lexicon has no digit entries —
/// figures drop as OOV (`ConvertTextToTokenIdsChinese: OOV 12.
/// Ignore it!`, #228)? Monolingual Chinese rows only
/// (`yue`/`cmn`/`zho`/`zh` single-language): bilingual zh_en
/// voices must keep reading English figures as English, and MMS
/// models keep their own digit-word normalization.
fn is_cjk_text_model(model_info: &SherpaModelInfo) -> bool {
    model_info.model_type != "mms"
        && model_info.language.len() == 1
        && model_info
            .language
            .first()
            .is_some_and(|l| matches!(l.lang_code.as_str(), "yue" | "cmn" | "zho" | "zh"))
}

/// Bilingual zh+en front-end models (kokoro-zh_en et al., #232):
/// figures OOV-skip in BOTH languages because the monolingual CJK
/// expansion excludes them (English figures must stay English).
fn is_bilingual_zh_en_model(model_info: &SherpaModelInfo) -> bool {
    if model_info.model_type == "mms" {
        return false;
    }
    let has_zh = model_info
        .language
        .iter()
        .any(|l| matches!(l.lang_code.as_str(), "yue" | "cmn" | "zho" | "zh"));
    let has_en = model_info.language.iter().any(|l| l.lang_code == "en");
    has_zh && has_en
}

/// Thin wrappers over the shared numeral machinery in
/// `sherpa_lexicon` (single implementation for the engine text
/// path and the G2P front-end's Chinese normalizer, #231/#232).
fn expand_cjk_number_runs(text: &str) -> String {
    crate::sherpa_lexicon::expand_cjk_number_runs(text)
}

fn expand_bilingual_zh_en_runs(text: &str) -> String {
    crate::sherpa_lexicon::expand_bilingual_zh_en_runs(text)
}

/// Pocket-TTS runaway guard (#229): a bare word with no end mark
/// makes the pocket model generate to its length cap (~40 s,
/// coin-flip per run); a sentence-final period never does (0/40 in
/// the report). Append `.` when the text ends in an alphanumeric
/// character — generation-time only; boundary estimation keeps
/// using the caller's original text.
fn ensure_sentence_terminator(text: &str) -> String {
    let trimmed = text.trim_end();
    if trimmed
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
    {
        format!("{trimmed}.")
    } else {
        text.to_string()
    }
}

/// One measured point of a model's duration-vs-speed response: the
/// duration of the calibration phrase at native `speed` relative to
/// its duration at speed 1.0.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct ScalingPoint {
    speed: f32,
    ratio: f32,
}

/// A model's calibration, persisted next to the wrapper's other caches
/// so a server-style host does not re-measure on every start.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct ScalingModel {
    model_id: String,
    model_dir: String,
    points: Vec<ScalingPoint>,
}

/// Whether a request is cancelled. A request that snapshotted the
/// cancellation generation is judged by that alone: cancelled exactly
/// when a `stop()` landed after it started. (The process-wide flag is
/// stale state that a *later* request clears — judging a fresh request
/// by it would silence everything after one stop, which a real run
/// reproduced; and a queued later request clearing it must not un-stop
/// a running one, hence the generation.) Calls without a generation
/// (legacy helpers) still read the flag. Pure for testing.
#[must_use]
fn is_cancelled(flag: bool, current_generation: u64, request_generation: Option<u64>) -> bool {
    request_generation.map_or(flag, |g| current_generation != g)
}

/// [`is_cancelled`] against the live flags.
#[must_use]
fn request_cancelled(request_generation: Option<u64>) -> bool {
    is_cancelled(
        CANCEL_REQUESTED.load(Ordering::SeqCst),
        CANCEL_GENERATION.load(Ordering::SeqCst),
        request_generation,
    )
}

/// How one request reaches the requested duration (#235).
#[derive(Debug, Clone, Copy)]
enum RatePlan {
    /// The model's native `speed = rate` (the historical behaviour).
    Native,
    /// `speed` into the model plus a pitch-preserving stretch factor
    /// (< 1 shortens) on what it returns.
    Proportional { speed: f32, stretch: f32 },
}

/// A calibration attempt's identity: which speeds this engine has
/// already measured, and whether the phrase could be measured at all.
/// Bounded retries live here — a model that cannot be calibrated (no
/// front-end for the phrase, silence, …) must not pay for a hidden
/// synthesis on every request.
#[derive(Debug, Default)]
struct CalibrationAttempts {
    counts: Vec<(f32, u32)>,
}

impl CalibrationAttempts {
    const LIMIT: u32 = 2;

    fn exhausted(&self, speed: f32) -> bool {
        self.counts
            .iter()
            .find(|(s, _)| (f64::from(*s) / f64::from(speed)).ln().abs() < 1e-3)
            .is_some_and(|(_, n)| *n >= Self::LIMIT)
    }

    fn record(&mut self, speed: f32) {
        match self
            .counts
            .iter_mut()
            .find(|(s, _)| (f64::from(*s) / f64::from(speed)).ln().abs() < 1e-3)
        {
            Some((_, n)) => *n += 1,
            None => self.counts.push((speed, 1)),
        }
    }
}

/// The phrase the calibration measures — short, so a calibration point
/// costs a fraction of a second, and *not* the request text (a
/// full-utterance pass before the first audio would undo streaming).
const CALIBRATION_PHRASE: &str = "The quick brown fox jumps over the lazy dog.";
/// The first three points are measured at this spread of speeds, which
/// brackets the usual rate range.
const CALIBRATION_SPEEDS: [f32; 3] = [0.5, 1.5, 2.5];
/// Both halves of a point must be at least this long (samples) and
/// carry at least this peak level for their ratio to mean anything.
const MIN_CALIBRATION_SAMPLES: usize = 3000;
const MIN_CALIBRATION_PEAK: i32 = 512;
/// A calibration whose points do not fit the model within this
/// relative rms is not trusted (not adopted, not persisted).
const MAX_CALIBRATION_RMS: f32 = 0.15;
/// Least-squares strength of the prior on `a` (in units of Σx²), so a
/// single noisy or uninformative point cannot pin it to a rail.
const PRIOR_A: f64 = 0.7;
const PRIOR_WEIGHT: f64 = 0.15;

/// The scaling fraction `a` of `D(rate) ≈ D(1) · (a/rate + 1 − a)`:
/// the share of an utterance's duration that follows speed; the rest
/// is rate-invariant (measured per model: piper-amy ≈ 0.62, piper-alan
/// ≈ 0.77, coqui ≈ 0.59, icefall/kokoro ≈ 1.0).
///
/// For a requested `rate`, returns the native speed the model needs
/// (`a / (1/rate − 1 + a)`, so that its output lands on `D(1)/rate`)
/// and the residual stretch factor `1 / (g·rate)` for what the
/// rate-invariant part leaves over (`g = a/speed + 1 − a`, the
/// predicted duration at the planned speed relative to `D(1)`). Both
/// are clamped: within ±15 % of unity the stretch alone is exact and
/// cheap, the native speed stays within 0.3–2.5 (past that it is the
/// stretch's job, and the measured numbers stop at 2.5–3), and `a ≈ 1`
/// — an already proportional model — gives `speed = rate`,
/// `stretch = 1`, i.e. no change.
#[must_use]
fn proportional_plan(rate: f32, a: f32) -> (f32, f32) {
    let rate = rate.clamp(0.1, 10.0);
    let stretch_only = (rate - 1.0).abs() < 0.15;
    let a = if a >= 0.98 { 1.0 } else { a.clamp(0.05, 0.98) };
    let speed = if stretch_only {
        1.0
    } else {
        let denominator = 1.0 / rate - (1.0 - a);
        let needed = if denominator > 1e-3 {
            a / denominator
        } else {
            // Past the rate-invariant floor (`rate >= 1/(1−a)`) the model
            // cannot get there; the stretch does the rest.
            f32::INFINITY
        };
        needed.clamp(0.3, 2.5)
    };
    let g = a / speed + (1.0 - a);
    let stretch = if stretch_only {
        1.0 / rate
    } else {
        (1.0 / (g * rate)).clamp(0.25, 4.0)
    };
    (speed, stretch)
}

/// Whether a measured point is usable: finite, in range, long enough
/// on both halves, monotonic (faster cannot be longer), and
/// informative (a speed within ~20 % of unity says nothing about `a`
/// and would only add noise).
#[must_use]
fn usable_point(speed: f32, ratio: f32, samples: usize) -> bool {
    speed.is_finite()
        && ratio.is_finite()
        && (0.2..=5.0).contains(&speed)
        && (0.1..=10.0).contains(&ratio)
        && samples >= MIN_CALIBRATION_SAMPLES
        && f64::from(speed).ln().abs() >= 0.2
        && ((speed > 1.0 && ratio <= 1.0) || (speed < 1.0 && ratio >= 1.0))
}

/// Least-squares fit of the scaling fraction over measured points
/// (`ratio − 1 = a · (1/speed − 1)`), shrunk toward a mid-range prior
/// so one noisy point cannot dominate, with the worst point dropped
/// while the residual is poor. Returns `(a, relative rms)`; with no
/// usable points it returns the prior.
#[must_use]
#[allow(clippy::cast_precision_loss)]
fn fit_scaling_fraction(points: &[ScalingPoint]) -> (f32, f32) {
    // (x = 1/speed − 1, y = ratio − 1, ratio)
    let mut valid: Vec<(f64, f64, f64)> = points
        .iter()
        .filter(|p| p.speed.is_finite() && p.speed > 0.0 && p.ratio.is_finite() && p.ratio > 0.0)
        .map(|p| {
            (
                1.0 / f64::from(p.speed) - 1.0,
                f64::from(p.ratio) - 1.0,
                f64::from(p.ratio),
            )
        })
        .collect();
    let solve = |v: &[(f64, f64, f64)]| {
        let (mut sxy, mut sxx) = (0.0f64, 0.0f64);
        for &(x, y, _) in v {
            sxy += x * y;
            sxx += x * x;
        }
        ((sxy + PRIOR_WEIGHT * PRIOR_A) / (sxx + PRIOR_WEIGHT)).clamp(0.05, 1.0)
    };
    let residuals = |v: &[(f64, f64, f64)], a: f64| -> Vec<f64> {
        v.iter()
            .map(|&(x, _, ratio)| (a * x + 1.0) / ratio - 1.0)
            .collect()
    };
    let rms_of = |v: &[(f64, f64, f64)], a: f64| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let r = residuals(v, a);
        (r.iter().map(|e| e * e).sum::<f64>() / v.len() as f64).sqrt()
    };
    let mut a = solve(&valid);
    let mut rms = rms_of(&valid, a);
    // Outlier rejection: while the fit is poor and enough points
    // remain, drop the single worst one and refit (at most three
    // rounds).
    let mut rounds = 0;
    while rms > 0.08 && valid.len() > 3 && rounds < 3 {
        let r = residuals(&valid, a);
        let worst = r
            .iter()
            .enumerate()
            .max_by(|(_, x), (_, y)| x.abs().total_cmp(&y.abs()))
            .map_or(0, |(i, _)| i);
        valid.remove(worst);
        a = solve(&valid);
        rms = rms_of(&valid, a);
        rounds += 1;
    }
    (a as f32, rms as f32)
}

/// A calibration is only adopted when its points fit the model.
#[must_use]
fn calibration_is_reliable(points: &[ScalingPoint]) -> bool {
    !points.is_empty() && fit_scaling_fraction(points).1 <= MAX_CALIBRATION_RMS
}

/// Which speeds to measure next: the standard spread while any of it
/// is missing (and still worth a try), otherwise the planned speed
/// when it is informative and far from every measured point
/// (log-distance ~41 %). Empty when nothing is worth a hidden
/// synthesis. `exhausted` rules out speeds whose retries are used up —
/// a standard speed that never succeeds must not shadow the far-speed
/// measurement forever.
#[must_use]
fn calibration_targets(
    points: &[ScalingPoint],
    planned: f32,
    exhausted: impl Fn(f32) -> bool,
) -> Vec<f32> {
    let near = |a: f32, b: f32| (f64::from(a) / f64::from(b)).ln().abs() < 1e-3;
    let missing: Vec<f32> = CALIBRATION_SPEEDS
        .iter()
        .copied()
        .filter(|s| !points.iter().any(|p| near(p.speed, *s)) && !exhausted(*s))
        .collect();
    if !missing.is_empty() {
        return missing;
    }
    let informative = f64::from(planned).ln().abs() >= 0.2;
    let far = points
        .iter()
        .all(|p| (f64::from(p.speed) / f64::from(planned)).ln().abs() > 0.35);
    if informative && far && !exhausted(planned) {
        vec![planned]
    } else {
        Vec::new()
    }
}

/// The `EstimateFirer` time scale for a request: the reported times
/// follow the long-standing contract (divide by `rate` for real time),
/// and with a stretch in play real time is native time × `stretch`.
#[must_use]
fn reported_time_scale(rate: f32, stretch: f32) -> f32 {
    let effective = if (stretch - 1.0).abs() < 0.02 {
        1.0
    } else {
        stretch
    };
    1.0 / (rate.max(0.1) * effective)
}

/// Apply a residual stretch (factor < 1 shortens); a no-op copy within
/// 2 % of unity, where the stretch would not be audible but would cost
/// a pass over the audio. The result is fitted to exactly
/// `native × factor` samples (the WSOLA output can run one frame over
/// or under; the remainder is a 3 ms fade-to-zero or silence) so word
/// times stay exact across many batches — unless the deviation is
/// larger than two frames, which means the input was too short to
/// stretch and is then passed through untouched.
fn apply_stretch(samples: Vec<f32>, factor: f32, sample_rate: u32) -> Vec<f32> {
    if !factor.is_finite() || (factor - 1.0).abs() < 0.02 {
        return samples;
    }
    let mut out = crate::engine::time_stretch(&samples, 1.0 / f64::from(factor), sample_rate);
    #[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]
    let target = (samples.len() as f64 * f64::from(factor)).round() as usize;
    let tolerance = 2 * ((sample_rate / 50).clamp(256, 2048) as usize);
    if out.len() > target && out.len() - target <= tolerance {
        // Only trim when what would be cut is a pause: cutting two
        // frames of real speech would clip the last consonant.
        let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let excess_peak = out[target..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if excess_peak > 0.05 * peak {
            return out;
        }
        out.truncate(target);
        // Never more than a third of what is kept, so a short buffer keeps its body.
        let fade = ((sample_rate as usize * 3) / 1000).clamp(1, (target / 3).max(1));
        #[allow(clippy::cast_precision_loss)]
        let fade_f = fade as f32;
        let tail = out.len().saturating_sub(fade);
        for (i, v) in out[tail..].iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let ramp = 1.0 - (i + 1) as f32 / fade_f;
            *v *= ramp;
        }
    } else if out.len() < target && target - out.len() <= tolerance {
        out.resize(target, 0.0);
    }
    out
}

/// Sidecar path for a model's calibration: under the wrapper's cache
/// root (`~/.rust-tts-wrapper/sherpa-rate-scaling/<model>.json`).
fn scaling_sidecar_path(model_id: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let safe: String = model_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(
        PathBuf::from(home)
            .join(".rust-tts-wrapper")
            .join("sherpa-rate-scaling")
            .join(format!("{safe}.json")),
    )
}

impl SherpaOnnxEngine {
    /// Plan how this request reaches its rate (#235). Native unless
    /// `rateMode: proportional` and `rate` differs from 1.0. In
    /// proportional mode the model's scaling fraction is calibrated
    /// with a fixed short phrase — a pair of sub-second syntheses per
    /// point, the standard three points once per model (or after a
    /// cache miss) and later only for an informative speed far from
    /// every measured one — and the request is sent at the speed the
    /// model needs plus a residual stretch. Nothing here touches the
    /// request text, so first audio is not delayed by the utterance's
    /// length.
    ///
    /// `generation` is the request's cancellation generation: a
    /// `stop()` during the hidden passes aborts them (no point is
    /// recorded from a stopped pass) and nothing more is measured.
    /// Retries are bounded per engine (`CalibrationAttempts`), and a
    /// calibration whose points do not fit is neither adopted nor
    /// persisted.
    fn plan_rate(&self, voice: Option<&str>, rate: f32, generation: u64) -> RatePlan {
        if !self.proportional_rate || !rate.is_finite() || (rate - 1.0).abs() < 1e-3 {
            return RatePlan::Native;
        }
        // Within ±15 % of unity the stretch alone is exact; no model
        // state is consulted.
        if (rate - 1.0).abs() < 0.15 {
            let (speed, stretch) = proportional_plan(rate, 1.0);
            return RatePlan::Proportional { speed, stretch };
        }
        let cancelled = || request_cancelled(Some(generation));
        if cancelled() {
            return RatePlan::Native;
        }
        let mut guard = self
            .rate_scaling
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_none() {
            *guard = self.load_scaling_model();
        }
        let model = guard.get_or_insert_with(|| ScalingModel {
            model_id: self.loaded_model_id.clone(),
            model_dir: self.model_dir.to_string_lossy().into_owned(),
            points: Vec::new(),
        });
        let planned = proportional_plan(rate, fit_scaling_fraction(&model.points).0).0;
        let mut attempts = self
            .calibration_attempts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let targets =
            calibration_targets(&model.points, planned, |speed| attempts.exhausted(speed));
        let mut added = 0usize;
        if !targets.is_empty() {
            for &speed in &targets {
                if cancelled() {
                    break;
                }
                if attempts.exhausted(speed) {
                    continue;
                }
                match self.measure_scaling_point(voice, speed, generation) {
                    Some(point) => {
                        // A completed measurement — count it.
                        attempts.record(speed);
                        model.points.push(point);
                        added += 1;
                        if model.points.len() > 16 {
                            model.points.remove(0);
                        }
                    }
                    None => {
                        // Counted only when this was a *failed*
                        // measurement: an interrupted one (the user
                        // stopped the request) must not use up the
                        // budget, or routine interruptions would leave a
                        // model permanently uncalibrated.
                        if !cancelled() {
                            attempts.record(speed);
                        }
                    }
                }
            }
            drop(attempts);
            if added > 0 {
                if calibration_is_reliable(&model.points) {
                    let snapshot = model.clone();
                    drop(guard);
                    self.save_scaling_model(&snapshot);
                    guard = self
                        .rate_scaling
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                } else {
                    // The new points do not fit: keep what was reliable
                    // before (if anything) and drop only the new ones.
                    let keep = model.points.len().saturating_sub(added);
                    model.points.truncate(keep);
                }
            }
        }
        let calibrated = guard
            .as_ref()
            .filter(|m| calibration_is_reliable(&m.points))
            .map(|m| fit_scaling_fraction(&m.points).0);
        let (speed, stretch) = match calibrated {
            Some(a) => proportional_plan(rate, a),
            // No usable calibration: the stretch alone. It needs no
            // knowledge of the model and lands exactly on the target,
            // which beats assuming a fraction (a guess can be worse than
            // the model's native behaviour).
            None => (1.0, (1.0 / rate).clamp(0.25, 4.0)),
        };
        RatePlan::Proportional { speed, stretch }
    }

    /// Measure one calibration point: the calibration phrase at
    /// `speed` relative to the phrase at speed 1.0. `None` unless both
    /// halves ran to completion for this request, carried signal, and
    /// produce a usable point.
    fn measure_scaling_point(
        &self,
        voice: Option<&str>,
        speed: f32,
        generation: u64,
    ) -> Option<ScalingPoint> {
        let measure = |rate: f32| -> Option<(usize, i32)> {
            let samples = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicI32::new(0));
            let (s, p) = (Arc::clone(&samples), Arc::clone(&peak));
            let result = self.synthesize_with(
                CALIBRATION_PHRASE,
                voice,
                rate,
                1.0,
                1.0,
                Some(&mut |chunk: &[u8]| {
                    s.fetch_add(chunk.len() / 2, Ordering::Relaxed);
                    for sample in chunk.as_chunks::<2>().0 {
                        let v = i32::from(i16::from_le_bytes(*sample)).abs();
                        p.fetch_max(v, Ordering::Relaxed);
                    }
                }),
                None,
                &RatePlan::Native,
                Some(generation),
                false,
            );
            let n = samples.load(Ordering::Relaxed);
            let level = peak.load(Ordering::Relaxed);
            (result.is_ok()
                && !request_cancelled(Some(generation))
                && n >= MIN_CALIBRATION_SAMPLES
                && level >= MIN_CALIBRATION_PEAK)
                .then_some((n, level))
        };
        let (n1, _) = measure(1.0)?;
        let (ns, _) = measure(speed)?;
        #[allow(clippy::cast_precision_loss)]
        let ratio = ns as f32 / n1 as f32;
        usable_point(speed, ratio, n1.min(ns)).then_some(ScalingPoint { speed, ratio })
    }

    /// Persist the calibration under a cross-process lock (merge with
    /// whatever another process wrote meanwhile, then replace through
    /// a process- and write-unique temp file). Best effort: a busy or
    /// unwritable cache leaves the in-memory calibration working.
    fn save_scaling_model(&self, model: &ScalingModel) {
        let Some(path) = scaling_sidecar_path(&self.loaded_model_id) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let lock_path = path.with_extension("lock");
        let mut lock = None;
        for _ in 0..25 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(f) => {
                    lock = Some(f);
                    break;
                }
                // Held by a live writer: wait a little. Anything else
                // (read-only cache, no directory) is not worth retrying.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => return,
            }
        }
        if lock.is_none() {
            return;
        }
        let mut merged = self.load_scaling_model().unwrap_or_default();
        merged.model_id.clone_from(&self.loaded_model_id);
        merged.model_dir.clone_from(&model.model_dir);
        for p in &model.points {
            let known = merged.points.iter().any(|q| {
                (f64::from(q.speed) / f64::from(p.speed)).ln().abs() < 1e-3
                    && (f64::from(q.ratio) / f64::from(p.ratio) - 1.0).abs() < 1e-3
            });
            if !known {
                merged.points.push(*p);
            }
        }
        if merged.points.len() > 16 {
            let excess = merged.points.len() - 16;
            merged.points.drain(..excess);
        }
        if calibration_is_reliable(&merged.points) {
            if let Ok(json) = serde_json::to_string(&merged) {
                static TMP_SEQ: AtomicUsize = AtomicUsize::new(0);
                let tmp = path.with_extension(format!(
                    "{}.{}.tmp",
                    std::process::id(),
                    TMP_SEQ.fetch_add(1, Ordering::Relaxed)
                ));
                if std::fs::write(&tmp, json).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
        }
        drop(lock);
        let _ = std::fs::remove_file(&lock_path);
    }

    /// Read the persisted calibration, when it belongs to this model
    /// and model directory, every point validates, and the points fit.
    fn load_scaling_model(&self) -> Option<ScalingModel> {
        let path = scaling_sidecar_path(&self.loaded_model_id)?;
        let json = std::fs::read_to_string(path).ok()?;
        let model: ScalingModel = serde_json::from_str(&json).ok()?;
        (model.model_id == self.loaded_model_id
            && model.model_dir == self.model_dir.to_string_lossy()
            && model
                .points
                .iter()
                .all(|p| usable_point(p.speed, p.ratio, MIN_CALIBRATION_SAMPLES))
            && calibration_is_reliable(&model.points))
        .then_some(model)
    }

    /// Synthesize with the rate plan for `(text, voice, rate)`.
    #[allow(clippy::too_many_arguments)]
    fn synthesize(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
    ) -> TtsResult<u32> {
        // A request is cancelled by any `stop()` that lands after this
        // snapshot (the generation moves in `stop()`), whatever else
        // does with the process-wide flag — so a queued later request
        // can no longer un-stop this one, and a stop during the hidden
        // calibration passes ends the request without speaking.
        let generation = CANCEL_GENERATION.load(Ordering::SeqCst);
        let plan = self.plan_rate(voice, rate, generation);
        self.synthesize_with(
            text,
            voice,
            rate,
            pitch,
            volume,
            on_audio,
            on_boundary,
            &plan,
            Some(generation),
            true,
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn synthesize_with(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        mut on_audio: Option<OnAudioCallback>,
        mut on_boundary: Option<OnBoundaryCallback>,
        plan: &RatePlan,
        request_generation: Option<u64>,
        reset_cancel: bool,
    ) -> TtsResult<u32> {
        // #235: the model's native speed and the residual stretch from
        // the rate plan (`speed` into sherpa everywhere rate did).
        let (native_speed, stretch_factor) = match plan {
            RatePlan::Native => (rate.max(0.1), 1.0),
            RatePlan::Proportional { speed, stretch } => (*speed, *stretch),
        };
        if self.loaded_model_id.is_empty() {
            return Err(TtsError(
                "No SherpaOnnx modelId configured. Pass modelId in credentials JSON. \
                 See available_models() for the registry."
                    .into(),
            ));
        }

        // #201: never hand a `<speak>` document to the model raw.
        let ssml_plain = ssml_document_to_plain(text);
        let text = ssml_plain.as_deref().unwrap_or(text);

        let model_info = self.models.get(&self.loaded_model_id).ok_or_else(|| {
            TtsError(format!(
                "Model '{}' not found in registry ({} models available)",
                self.loaded_model_id,
                self.models.len()
            ))
        })?;

        let model_dir = self.model_dir.join(&self.loaded_model_id);
        if !model_dir.exists() {
            return Err(TtsError(format!(
                "Model directory not found: {}. Download from: {}",
                model_dir.display(),
                model_info.url
            )));
        }

        // Dispatch model config by model_type. The branches below mirror the
        // file-layout conventions used by js-tts-wrapper and dotnet-tts-wrapper:
        //
        //   kokoro  → model.onnx + voices.bin + tokens.txt (+ lexicon*.txt
        //             for multilingual builds)
        //   matcha  → acoustic-model.onnx + vocoder.onnx + tokens.txt
        //             (vocoder may be hifigan_v2.onnx, vocos-22khz-univ.onnx,
        //              or live in a shared base dir)
        //   vits    → model.onnx + tokens.txt + lexicon.txt;
        //             Chinese models want a dict/ directory for
        //             jieba segmentation.
        //   zipvoice→ encoder/decoder .onnx (int8 variants preferred) +
        //             tokens.txt + lexicon.txt + a shared
        //             vocos_24khz.onnx vocoder (base dir). Zero-shot cloning:
        //             speak() needs a reference clip + its transcript.
        //   pocket  → lm_flow/lm_main/encoder/decoder/text_conditioner .onnx
        //             (int8 where shipped) + vocab.json + token_scores.json.
        //             Zero-shot cloning from a reference clip alone.
        //   mms /   → MMS models use the VITS config; they ship just
        //   unknown   model.onnx + tokens.txt + lexicon.txt.
        //
        // No model family consults espeak-ng-data: sherpa-onnx 2.x removed
        // the runtime phonemizer, so the wrapper never passes the
        // deprecated data_dir. lexicon.txt is the only phonetic front-end
        // — espeak-orphaned models (piper, matcha-en, kokoro-en, kitten)
        // get one generated from their own assets (sherpa_lexicon.rs) or
        // from a provisioned voicegarden bundle (sherpa-g2p feature).
        //
        // The registry has ~1143 MMS entries that omit
        // `model_type`, so empty/unknown falls through to VITS handling.
        let id_lower = self.loaded_model_id.to_ascii_lowercase();
        let is_piper_or_github = is_piper_or_github_model(&id_lower);
        let is_chinese = id_lower.starts_with("vits-icefall-zh")
            || id_lower.contains("cantonese")
            || id_lower.starts_with("mms_zho")
            || id_lower.starts_with("mms_cmn");

        // Piper and GitHub archives often extract to a nested subdirectory
        // (e.g. vits-piper-en_US-amy-low/en_US-amy-low.onnx). If the model
        // dir has no top-level model files, descend into the single child
        // directory (mirrors VoiceGarden's ResolveModelScanDir).
        let model_dir = resolve_model_scan_dir(&model_dir);

        // Raw Piper downloads (X.onnx + X.onnx.json, no tokens.txt —
        // e.g. VoiceGarden-SAPI-provisioned voices) cannot load at
        // all: sherpa-onnx requires the token table. Derive it from
        // the config's phoneme_id_map when missing (the same file
        // sherpa-onnx's own archives ship); this also unblocks the
        // lexicon generation below, which reads tokens.txt.
        match crate::sherpa_lexicon::ensure_tokens_txt(&model_dir) {
            Ok(true) => eprintln!(
                "sherpa: derived tokens.txt for '{}' from its vocabulary source",
                self.loaded_model_id
            ),
            Ok(false) => {}
            Err(e) => eprintln!("sherpa: tokens.txt derivation failed: {e}"),
        }

        // sherpa-onnx 2.x: espeak-orphaned models (piper, matcha-en,
        // kokoro-en, kitten) need a lexicon. Cheap checks first (family
        // gate, then whether a lexicon already exists — discovery
        // parses tokens.txt); when assets are available, generate one
        // into the model dir.
        if should_auto_generate_lexicon(model_info.model_type.as_str(), &id_lower)
            && !crate::sherpa_lexicon::has_lexicon_file(&model_dir)
        {
            let assets = crate::sherpa_lexicon::discover_model_assets(&model_dir);
            match crate::sherpa_lexicon::ensure_generated_lexicon(&model_dir, &assets) {
                Ok(Some(stats)) => eprintln!(
                    "sherpa: generated lexicon.txt for '{}' — {} entries \
                     ({} via P2P table, {} via rules, {} skipped)",
                    self.loaded_model_id,
                    stats.written,
                    stats.via_table,
                    stats.rules(),
                    stats.skipped
                ),
                Ok(None) => {}
                Err(e) => eprintln!("sherpa: lexicon generation failed: {e}"),
            }
        }

        // #82 Phase 2, the lexiconCompat option: for allowlisted
        // non-English models, convert the cached language bundle into a
        // sherpa lexicon.txt (interop artifact — bare-sherpa consumers
        // of this model dir benefit too; the wrapper's own front-end
        // arrives in Phase 3 and does not need the file). Purely local:
        // the bundle must already be cached (provisioning is Phase 3).
        let mut compat_lexicon_path: Option<std::path::PathBuf> = None;
        if self.lexicon_compat && !crate::sherpa_lexicon::has_lexicon_file(&model_dir) {
            let bundle = crate::sherpa_lang::default_bundle_for_model(model_info).filter(|_| {
                should_compat_generate_lexicon(model_info.model_type.as_str(), &id_lower)
            });
            if let Some(bundle) = bundle {
                let fallback_root = self
                    .lexicon_cache
                    .clone()
                    .unwrap_or_else(|| self.model_dir.clone());
                match crate::sherpa_lexicon::ensure_compat_lexicon(
                    &model_dir,
                    bundle.key,
                    &fallback_root,
                    &self.loaded_model_id,
                ) {
                    Ok(Some(res)) if res.reused => {
                        // fallback-dir lexicon already exists (read-only
                        // model dir): cheap path reuse, still must reach
                        // the config every call — no log, this fires per
                        // utterance
                        if !res.path.starts_with(&model_dir) {
                            compat_lexicon_path = Some(res.path);
                        }
                    }
                    Ok(Some(res)) => {
                        eprintln!(
                            "sherpa: generated compat lexicon.txt for '{}' from bundle \
                             '{}' — {} entries ({} skipped) at {}",
                            self.loaded_model_id,
                            bundle.key,
                            res.written,
                            res.skipped,
                            res.path.display()
                        );
                        if !res.path.starts_with(&model_dir) {
                            // written outside the model dir (read-only):
                            // the config must point here explicitly
                            compat_lexicon_path = Some(res.path);
                        }
                    }
                    // None here means the bundle is not cached (the
                    // model dir had no lexicon and has tokens.txt, both
                    // pre-checked): warn ONCE — the hook re-fires every
                    // utterance and this never self-heals
                    Ok(None) => {
                        if !self.compat_log_once.swap(true, Ordering::Relaxed) {
                            eprintln!(
                                "sherpa: lexiconCompat: bundle '{}' not found in the \
                                 lexicon cache — skipped. Provision the bundle or set \
                                 VOICEGARDEN_LEXICON_DIR (fetching arrives with the \
                                 sherpa-g2p feature, plan Phase 3).",
                                bundle.key
                            );
                        }
                    }
                    Err(e) => {
                        if !self.compat_log_once.swap(true, Ordering::Relaxed) {
                            eprintln!(
                                "sherpa: compat lexicon generation failed for '{}': {e}",
                                self.loaded_model_id
                            );
                        }
                    }
                }
            }
        }

        let model_config = match model_info.model_type.as_str() {
            "kokoro" => sherpa_onnx::OfflineTtsModelConfig {
                kokoro: build_kokoro_config(&model_dir),
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            "matcha" => sherpa_onnx::OfflineTtsModelConfig {
                matcha: build_matcha_config(&model_dir, &self.model_dir)?,
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            "kitten" => sherpa_onnx::OfflineTtsModelConfig {
                kitten: sherpa_onnx::OfflineTtsKittenModelConfig {
                    // fp16/int8 variants ship model.fp16.onnx /
                    // model.int8.onnx (kokoro's resolver, same story)
                    model: Some(
                        find_primary_model_onnx(&model_dir)
                            .unwrap_or_else(|| model_dir.join("model.onnx"))
                            .to_string_lossy()
                            .to_string(),
                    ),
                    voices: Some(model_dir.join("voices.bin").to_string_lossy().to_string()),
                    tokens: Some(model_dir.join("tokens.txt").to_string_lossy().to_string()),
                    // 2.x: espeak is gone; a lexicon*.txt is required for
                    // text-in synthesis (same story as kokoro-en/piper)
                    lexicon: collect_lexicons(&model_dir),
                    ..Default::default()
                },
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            "supertonic" => sherpa_onnx::OfflineTtsModelConfig {
                supertonic: build_supertonic_config(&model_dir),
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            "zipvoice" => sherpa_onnx::OfflineTtsModelConfig {
                zipvoice: build_zipvoice_config(&model_dir, &self.model_dir)?,
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            "pocket" => sherpa_onnx::OfflineTtsModelConfig {
                pocket: build_pocket_config(&model_dir),
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            // VITS, MMS (Facebook Massively Multilingual Speech), and unknown
            // model types all use the VITS config family.
            "vits" | "mms" | "unknown" | "" => sherpa_onnx::OfflineTtsModelConfig {
                vits: build_vits_config(
                    &model_dir,
                    is_piper_or_github,
                    is_chinese,
                    compat_lexicon_path.as_deref(),
                ),
                num_threads: self.num_threads,
                debug: false,
                provider: self.provider.clone(),
                ..Default::default()
            },
            other => {
                return Err(TtsError(format!(
                    "Unsupported SherpaOnnx model_type '{other}' for model '{}'",
                    self.loaded_model_id
                )));
            }
        };

        // #82 Phase 3: the wrapper-side G2P front-end (feature
        // `sherpa-g2p`). When active, sherpa receives per-sentence
        // phoneme codepoints instead of text — OOV words are spoken via
        // the bundle's Phonetisaurus model instead of dropped. The
        // plain-text path (and the compat lexicon above) remain the
        // behavior when the feature is off or the front-end is
        // unavailable.
        // #125 user pronunciation overrides, mode-aware: the phoneme
        // front-end's input KEEPS phoneme-bearing words for its
        // per-token IPA injection (KeepPhonemeWords); the plain-text
        // path substitutes every respell form including the respell
        // twins of phoneme entries (AllRespell — a lexicon voice
        // cannot use IPA). No active file → both are pass-through.
        let pronunciation_overrides = crate::pronunciation::active()
            .filter(|p| !p.is_empty())
            .map(|p| Arc::clone(&p));
        #[cfg(feature = "sherpa-g2p")]
        let g2p_input = pronunciation_overrides.as_ref().map(|p| {
            p.apply(text, crate::pronunciation::Policy::KeepPhonemeWords)
                .text
        });
        let spoken_text = pronunciation_overrides
            .as_ref()
            .map(|p| p.apply(text, crate::pronunciation::Policy::AllRespell).text);
        #[cfg(feature = "sherpa-g2p")]
        let phoneme_codepoints =
            self.phonemize_for_model(&model_dir, model_info, g2p_input.as_deref().unwrap_or(text));
        #[cfg(not(feature = "sherpa-g2p"))]
        let phoneme_codepoints: Option<Vec<Vec<i32>>> = None;
        // MMS front-ends read raw characters and have NO number rules
        // — their token files carry `0`..`9`, so raw digits articulate
        // one-by-one and garble (whisper round-trip: "The number 42 is
        // spoken" loses the 42 entirely). Expand digits to words in
        // the model's language when rules exist; unhandled numerics
        // drop (counted) rather than garble. Same "never
        // wrong-language expansion" policy as the codepoints path.
        #[cfg(feature = "sherpa-g2p")]
        let mms_digit_words: Option<String> =
            if model_info.model_type == "mms" || id_lower.starts_with("mms_") {
                let lang = model_info
                    .language
                    .first()
                    .map_or("", |l| l.lang_code.as_str());
                let (normalized, dropped) = crate::sherpa_g2p::normalize_digits_in_text(
                    spoken_text.as_deref().unwrap_or(text),
                    lang,
                );
                if dropped > 0 && !self.mms_dropped_logged.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "sherpa: MMS digit normalization dropped {dropped} \
                         unhandled numeric tokens ('{lang}')"
                    );
                }
                // all tokens dropped would hand sherpa empty text →
                // silence; the un-normalized original is the safer
                // degradation (mirrors the codepoints all-dropped
                // guard)
                if normalized.is_empty() && !text.trim().is_empty() {
                    Some(spoken_text.clone().unwrap_or_else(|| text.to_string()))
                } else {
                    Some(normalized)
                }
            } else {
                None
            };
        #[cfg(not(feature = "sherpa-g2p"))]
        let mms_digit_words: Option<String> = None;
        // codepoints replace the text argument (crate contract); the
        // (possibly SSML-stripped, #201) text stays bound for both
        // EstimatePlan::build sites, so estimates match what is spoken
        //
        // CJK front-ends OOV-drop figures (#228): expand digit runs
        // to written numerals for generation only (estimates keep
        // the caller's text). Pocket gets a guaranteed terminator
        // (#229 runaway guard), likewise generation-only.
        let base_text = spoken_text.as_deref().unwrap_or(text);
        let cjk_digit_words: Option<String> =
            if phoneme_codepoints.is_none() && is_cjk_text_model(model_info) {
                Some(expand_cjk_number_runs(base_text))
            } else {
                None
            };
        // Bilingual zh_en front-ends skip figures in both
        // languages (#232): expand per script context.
        let zh_en_digit_words: Option<String> =
            if phoneme_codepoints.is_none() && is_bilingual_zh_en_model(model_info) {
                Some(expand_bilingual_zh_en_runs(base_text))
            } else {
                None
            };
        let generated_text: &str = match (&cjk_digit_words, &zh_en_digit_words, &mms_digit_words) {
            (Some(cjk), _, _) => cjk,
            (None, Some(mixed), _) => mixed,
            (None, None, Some(mms)) => mms,
            (None, None, None) => base_text,
        };
        let pocket_text: Option<String> = if model_info.model_type == "pocket" {
            Some(ensure_sentence_terminator(generated_text))
        } else {
            None
        };
        let tts_text = if phoneme_codepoints.is_some() {
            ""
        } else if let Some(pocket) = &pocket_text {
            pocket
        } else {
            generated_text
        };

        let config = sherpa_onnx::OfflineTtsConfig {
            model: model_config,
            // Single-sentence mode matches the reference implementations and
            // avoids extra allocations when the input is short.
            max_num_sentences: 1,
            ..Default::default()
        };

        // Use cached OfflineTts instance if available; create on first call.
        // The Mutex guards the Option; we hold it for the entire synthesis
        // since OfflineTts::generate_with_config needs &self.
        let mut tts_guard = self.tts_instance.lock().unwrap();
        if tts_guard.is_none() {
            let tts = sherpa_onnx::OfflineTts::create(&config)
                .ok_or_else(|| TtsError("Failed to create SherpaOnnx TTS engine".into()))?;
            *tts_guard = Some(tts);
        }
        let tts = tts_guard.as_ref().expect("tts was just initialised");
        // What sherpa reads from the model's own ONNX metadata; it never
        // changes for a loaded instance.
        let reported_rate = tts.sample_rate();
        self.runtime_sample_rate
            .store(reported_rate, Ordering::Relaxed);
        // The rate the audio comes out at. The registry's `sample_rate` is a
        // catalogue value and was wrong for whole families until 1.5.10
        // (#244: 22.05 and 24 kHz voices listed at 16 kHz), so every rate
        // that touches processing or reaches the caller follows the loaded
        // model; the catalogue is only the fallback for a model that
        // reports nothing.
        let sample_rate_out = rate_or_catalogue(reported_rate, model_info.sample_rate);
        // Cancellation policy, under the synthesis lock:
        // - a stop that landed after this request started (its
        //   generation moved) ends it without speaking — a queued later
        //   request cannot un-stop it by clearing the flag;
        // - a main pass clears the process-wide flag left by an earlier
        //   request, as it always did; hidden calibration passes never
        //   clear it.
        // (The in-process players and the fallback player read that flag
        // alone, so playback through another engine's reset is the same
        // cross-engine race it always was.)
        if request_cancelled(request_generation) {
            return Ok(sample_rate_out);
        }
        if reset_cancel {
            CANCEL_REQUESTED.store(false, Ordering::SeqCst);
        }
        let cancelled = move || request_cancelled(request_generation);

        let sid = voice.and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        // Supertonic needs both a speaker id and a language; the language is
        // delivered through GenerationConfig.extra. We encode both in the
        // voice id as "sid:lang" (produced by get_voices), and fall back to a
        // bare integer + default "en" for backwards compatibility.
        //
        // Zipvoice / pocket are zero-shot cloning models: instead of a preset
        // speaker they need a reference clip (and, for zipvoice, its exact
        // transcript) delivered through GenerationConfig.
        //
        // On the codepoints path the wrapper's own front-end decided the
        // sentences, so the number of batches sherpa will deliver is known
        // before it reports one (each sentence is a batch).
        let sentence_batches = phoneme_codepoints.as_ref().map(Vec::len);
        let gen_config = if model_info.model_type == "supertonic" {
            let (sid, lang) = parse_supertonic_voice(voice);
            let mut extra = HashMap::new();
            extra.insert("lang".to_string(), serde_json::Value::String(lang));
            sherpa_onnx::GenerationConfig {
                sid,
                speed: native_speed,
                num_steps: self.num_steps,
                extra: Some(extra),
                ..Default::default()
            }
        } else if model_info.model_type == "zipvoice" || model_info.model_type == "pocket" {
            let (ref_samples, ref_rate) = self.resolve_reference_audio(&model_dir)?;
            let reference_text = if model_info.model_type == "zipvoice" {
                Some(self.resolve_reference_text(&model_dir)?)
            } else {
                None
            };
            // Flow-matching step counts from the sherpa-onnx docs: zipvoice
            // defaults to 4, pocket to 2 (higher = better quality, slower).
            let num_steps = if model_info.model_type == "zipvoice" {
                4
            } else {
                2
            };
            // #239: pocket draws its sampling noise from the `seed`
            // extra (-1 = re-roll per call, the upstream default); a
            // fixed value keeps one clone's voice stable across calls.
            // Zipvoice has no seed hook upstream (its noise is drawn
            // inside the ONNX graph), so passing one there would be a
            // false promise — it stays per-call sampled.
            let extra = (model_info.model_type == "pocket").then(|| {
                let mut extra = HashMap::new();
                extra.insert("seed".to_string(), serde_json::Value::from(self.seed));
                extra
            });
            sherpa_onnx::GenerationConfig {
                speed: native_speed,
                num_steps,
                reference_audio: Some(ref_samples),
                reference_sample_rate: ref_rate,
                reference_text,
                extra,
                ..Default::default()
            }
        } else {
            sherpa_onnx::GenerationConfig {
                sid,
                speed: native_speed,
                // #82: pre-phonemized input replaces the text path when
                // the front-end produced sentences (mutually exclusive
                // with `text` at the sherpa level); moved in — tts_text
                // captured is_some() already
                phoneme_codepoints,
                ..Default::default()
            }
        };

        let volume_factor = volume.clamp(0.0, 4.0);
        let pitch_factor = pitch.clamp(0.25, 4.0);
        let wants_callback = on_audio.is_some();

        // Streaming delivery: sherpa-onnx's generate callback fires after
        // each sentence batch (max_num_sentences=1 above) with the batch's
        // NEWLY generated samples — not cumulative — so audio is delivered
        // through `on_audio` while later sentences are still synthesising.
        // Volume/pitch are applied per batch (batches are sentence-aligned,
        // so the whole-buffer pitch shift never seams mid-speech).
        //
        // Word events go out in step with each batch. A batch is a whole
        // sentence, generated before any of it is handed over, so its real
        // length is known: the sentence's word estimates (150-wpm baseline,
        // syllable-weighted) are laid over its speech, and audio and events
        // alternate — the audio up to a word, then the word, and so on. A
        // caller that plays inside `on_audio`, returning only once that
        // audio has been heard (the SAPI adapter: SAPI raises an engine's
        // event when the engine hands it over), then gets one word at a
        // time, at the word's position.
        //
        // Before this a batch's events were handed over together, either
        // after its audio (up to 1.18.0) or all ahead of it (1.18.1), which
        // such a caller saw as every word of the sentence at one moment.
        // Fitting the estimates to the generated audio also stops them
        // drifting against a voice faster or slower than 150 wpm. The
        // reported times stay on the rate-1.0 baseline (existing callers,
        // e.g. VoiceGarden-SPD, compensate for rate themselves); callers
        // that queue audio and time marks by them only see better times.
        //
        // The fit needs to know which words are in which batch. On the
        // codepoints path the wrapper's own front-end split the text into
        // the very sentences sherpa synthesises one per batch, and
        // sherpa's progress value confirms the count. When the count does
        // not match (a model whose front-end sherpa runs itself), the
        // estimates keep their times and fire where those fall in each
        // batch.
        //
        // The generate callback must be `'static`, so it cannot capture the
        // method-lifetime `on_audio`/`on_boundary` borrows directly. The C++
        // runtime invokes the callback synchronously on this same thread
        // while the borrows are live, so the pointers are stashed in
        // thread-locals for the duration of the call (the same technique as
        // VISEME_CB above) and cleared afterwards.
        #[allow(clippy::cast_precision_loss)]
        // #235: with a stretch in play real time is native time ×
        // stretch, so the reported (divide-by-rate) times must account
        // for it too.
        let time_scale = reported_time_scale(rate, stretch_factor);

        if wants_callback {
            let plan = on_boundary.is_some().then(|| EstimatePlan::build(text));

            // SAFETY (stash): the raw pointers are only dereferenced while
            // delivering audio on this thread, between the stash and clear
            // below, while `on_audio`/`on_boundary` are still borrowed.
            // Sherpa calls back synchronously, and `tts_instance` serialises
            // synthesis on a given engine instance for the whole call.
            // ptr→ptr transmute + explicit borrow-to-pointer are the
            // standard lifetime-erasure idioms for synchronous callback
            // stashing; the safety argument is documented above.
            #[allow(clippy::transmute_ptr_to_ptr)]
            let audio_ptr: Option<AudioCbPtr> = on_audio.as_mut().map(|cb| {
                // SAFETY: the fat pointer's layout is identical; only the
                // lifetime is erased. See the thread-local docs for why
                // use is confined to this call.
                unsafe {
                    std::mem::transmute::<*mut (dyn FnMut(&[u8]) + '_), AudioCbPtr>(
                        std::ptr::from_mut(&mut **cb),
                    )
                }
            });
            #[allow(clippy::transmute_ptr_to_ptr)]
            let boundary_ptr: Option<BoundaryCbPtr> = on_boundary.as_mut().map(|cb| {
                // SAFETY: as above.
                unsafe {
                    std::mem::transmute::<
                        *mut (dyn FnMut(&str, f32, f32, i32, i32, bool) + '_),
                        BoundaryCbPtr,
                    >(std::ptr::from_mut(&mut **cb))
                }
            });
            STREAM_AUDIO_CB.with(|c| *c.borrow_mut() = audio_ptr);
            STREAM_BOUNDARY_CB.with(|c| *c.borrow_mut() = boundary_ptr);

            // The firer owns the plan and is shared with the 'static
            // callback via Arc<Mutex<..>>, so the outer scope can flush
            // the remainder after generation ends.
            let firer = plan.map(|p| Arc::new(Mutex::new(EstimateFirer::new(p, time_scale))));
            let firer_for_cb = firer.clone();
            let batch_index_for_cb = Arc::new(std::sync::atomic::AtomicUsize::new(0));

            let delivered = Arc::new(AtomicBool::new(false));
            let delivered_for_cb = Arc::clone(&delivered);
            let deliver_batch = move |batch: &[f32], progress: f32| -> bool {
                if cancelled() {
                    return false;
                }
                if batch.is_empty() {
                    return true;
                }
                let processed =
                    apply_volume_and_pitch(batch, volume_factor, pitch_factor, sample_rate_out);
                let processed = apply_stretch(processed, stretch_factor, sample_rate_out);
                let pcm = samples_to_le_bytes(&processed);
                // Word positions are counted in the batch's own samples;
                // `delivered_sample` maps them onto the delivered length
                // (identity while pitch preserves duration).
                let batch_samples = batch.len() as u64;
                let out_samples = processed.len() as u64;
                let mut hand_over = |from: u64, to: u64| {
                    let first = delivered_sample(from, batch_samples, out_samples);
                    let last = delivered_sample(to, batch_samples, out_samples);
                    if first >= last {
                        return;
                    }
                    STREAM_AUDIO_CB.with(|c| {
                        if let Some(ptr) = *c.borrow() {
                            // SAFETY (stash): see the thread-local docs.
                            // Keep the documented 8 KB callback delivery shape.
                            for chunk in pcm[first * 2..last * 2].chunks(STREAMING_CHUNK_SIZE) {
                                unsafe { (*ptr)(chunk) };
                            }
                            delivered_for_cb.store(true, Ordering::Relaxed);
                        }
                    });
                };
                // Audio and word events in step (see the comment above).
                // Without a firer, or if it cannot be locked, the audio
                // still goes out, in one piece.
                let mut stepped = false;
                if let Some(f) = firer_for_cb.as_ref() {
                    if let Ok(mut firer) = f.lock() {
                        let index = batch_index_for_cb.fetch_add(1, Ordering::SeqCst);
                        let speech = speech_end_sample(batch, sample_rate_out);
                        let planned = firer.plan_batch(
                            index,
                            batches_from_progress(index, progress).or(sentence_batches),
                            batch_samples,
                            speech,
                            Some(sample_rate_out),
                        );
                        firer.deliver(
                            &planned,
                            batch_samples,
                            &mut |ev| {
                                STREAM_BOUNDARY_CB.with(|c| {
                                    if let Some(ptr) = *c.borrow() {
                                        // SAFETY (stash): see above.
                                        unsafe {
                                            (*ptr)(
                                                &ev.word,
                                                ev.start_s,
                                                ev.end_s,
                                                ev.char_offset,
                                                ev.char_len,
                                                true, // wpm estimates
                                            );
                                        }
                                    }
                                });
                            },
                            &mut hand_over,
                        );
                        stepped = true;
                    }
                }
                if !stepped {
                    hand_over(0, batch_samples);
                }
                !cancelled()
            };
            let result =
                tts.generate_with_config(tts_text, &gen_config, Some(deliver_batch.clone()));
            // Kitten returns audio without invoking the progress callback.
            // Deliver that audio once, unless streaming or cancellation
            // already took place. The same delivery path applies prosody
            // and advances word boundaries for this final batch.
            if !delivered.load(Ordering::Relaxed) {
                if let Some(audio) = result.as_ref() {
                    deliver_batch(audio.samples(), 1.0);
                }
            }

            STREAM_AUDIO_CB.with(|c| *c.borrow_mut() = None);
            STREAM_BOUNDARY_CB.with(|c| *c.borrow_mut() = None);

            if result.is_none() {
                return Err(TtsError("SherpaOnnx synthesis returned no audio".into()));
            }

            // Fire any estimates whose audio never arrived (short audio,
            // cancellation): the boundary set is now closed.
            if let (Some(f), Some(cb)) = (firer.as_ref(), on_boundary.as_mut()) {
                if let Ok(mut f) = f.lock() {
                    f.flush(&mut |ev| {
                        cb(
                            &ev.word,
                            ev.start_s,
                            ev.end_s,
                            ev.char_offset,
                            ev.char_len,
                            true,
                        );
                    });
                }
            }
        } else {
            let audio = tts
                .generate_with_config(
                    tts_text,
                    &gen_config,
                    Some(move |_s: &[f32], _p: f32| -> bool { !cancelled() }),
                )
                .ok_or_else(|| TtsError("SherpaOnnx synthesis returned no audio".into()))?;
            // The generated audio is stamped with the instance's rate (the
            // same `sample_rate_out` for processing, playback and the
            // caller); no second rate is derived here.
            let processed = apply_volume_and_pitch(
                audio.samples(),
                volume_factor,
                pitch_factor,
                sample_rate_out,
            );
            let processed = apply_stretch(processed, stretch_factor, sample_rate_out);
            // #120: in-process playback first — no subprocess, no
            // temp file, no console flash in GUI apps
            #[cfg(windows)]
            let played_in_process = play_pcm_wasapi(&processed, sample_rate_out)
                // cancellation is NOT a WASAPI failure: falling back
                // would replay the full utterance the user just
                // stopped (review: the stop() regression — only a
                // genuine WASAPI unavailability takes the fallback)
                || cancelled();
            // #139: Linux under the `speaker` feature plays in-process
            // via cpal (persistent stream, resampled to the device,
            // stop()-interruptible); the same
            // cancellation-is-not-failure rescue as the WASAPI arm.
            // macOS deliberately stays on the afplay fallback — bytes
            // + AVAudioPlayer is the supported Apple route
            // (Dasher-Apple review: route changes/interruptions).
            #[cfg(all(target_os = "linux", feature = "speaker"))]
            let played_in_process = play_pcm_cpal(&processed, sample_rate_out) || cancelled();
            #[cfg(not(any(target_os = "windows", all(target_os = "linux", feature = "speaker"))))]
            // iOS/Android compile no fallback consumer — the binding
            // is read only on linux/macos/windows
            #[allow(unused_variables)]
            let played_in_process = false;
            // The subprocess fallback exists only where a player
            // command exists (aplay/afplay/powershell): iOS and
            // Android skip the WAV write entirely — the bytes path
            // (tts_synth_to_bytes / on_audio) is the supported route
            // there, and a written-then-deleted file is a pointless
            // privacy exposure (Dasher-Apple review)
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            if !played_in_process {
                // #139 stopgaps for the subprocess fallback: a UNIQUE
                // temp name (the old fixed name let two overlapping
                // utterances clobber each other's file mid-play) and
                // a delete-on-drop guard (a crash or kill no longer
                // leaves spoken audio on disk — #120's privacy point)
                static WAV_COUNTER: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let n = WAV_COUNTER.fetch_add(1, Ordering::Relaxed);
                let filename = std::env::temp_dir().join(format!(
                    "rust-tts-wrapper-sherpa-{}-{n}.wav",
                    std::process::id()
                ));
                let _guard = TempWavGuard(&filename);
                if write_wav(&filename, &processed, sample_rate_out) {
                    play_wav_file(&filename);
                }
            }

            // No streaming took place; estimates fire as before.
            if let Some(cb) = on_boundary.as_mut() {
                let plan = EstimatePlan::build(text);
                for i in 0..plan.len() {
                    let ev = plan.event(i).expect("in range");
                    cb(
                        &ev.word,
                        ev.start_s,
                        ev.end_s,
                        ev.char_offset,
                        ev.char_len,
                        true,
                    );
                }
            }
        }

        // The rate the audio was processed at and comes out at (#244):
        // the model's own, not a catalogue value.
        Ok(sample_rate_out)
    }
}

impl TtsEngine for SherpaOnnxEngine {
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        self.synthesize(text, voice, rate, pitch, volume, on_audio, on_boundary)?;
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
        let mut pcm = Vec::new();
        let sample_rate = self.synthesize(
            text,
            voice,
            rate,
            pitch,
            volume,
            Some(&mut |chunk| pcm.extend_from_slice(chunk)),
            None,
        )?;
        pcm16_mono_to_wav(&pcm, Some(sample_rate))
    }

    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<crate::engine::OnAudioCallback>,
        on_boundary: Option<crate::engine::OnBoundaryCallback>,
        on_mark: Option<crate::engine::OnMarkCallback>,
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

    fn stop(&self) -> TtsResult<()> {
        // The progress callback reads this flag on every chunk and aborts
        // synthesis when set; the fallback player's wait loop and the
        // in-process cpal callback read it too, so playback stops as
        // well (#139 — stop() used to be a no-op against aplay/afplay).
        CANCEL_REQUESTED.store(true, Ordering::SeqCst);
        // Every request in flight (generation already captured) sees
        // the move and stops, even if a later request clears the
        // process-wide flag before that request's own synthesis.
        CANCEL_GENERATION.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        // No modelId configured, or an id that is not in the registry:
        // report zero voices rather than a phantom "Speaker 0" (the old
        // `map_or(1, …)` fallback did exactly that). speak() already
        // errors with the reason; a UI listing voices must not offer
        // one that cannot speak.
        if self.loaded_model_id.is_empty() {
            return Ok(Vec::new());
        }
        let model_info = self.models.get(&self.loaded_model_id);
        let Some(model_info) = model_info else {
            return Ok(Vec::new());
        };

        // Supertonic is addressed by (speaker, language) rather than a bare
        // speaker id. Emit one voice per speaker × language pair, encoding
        // both in the id as "sid:lang" so speak() can route the language
        // through GenerationConfig.extra.
        if model_info.model_type == "supertonic" {
            return Ok(supertonic_voices(model_info));
        }

        Ok(voices_for_info(model_info))
    }

    fn engine_id(&self) -> &'static str {
        "sherpaonnx"
    }
    /// The loaded model's own rate — the registry value until the model
    /// reports it (#244).
    fn output_sample_rate(&self) -> u32 {
        u32::try_from(self.loaded_sample_rate()).unwrap_or(0)
    }

    /// #237: sherpa delivers each sentence batch through the generate
    /// callback (rate is in the model; pitch is a per-batch shift), so
    /// audio reaches `on_audio` as it is produced. Without an audio
    /// callback it buffers for playback instead.
    fn streams_at(&self, request: crate::engine::RequestShape<'_>) -> bool {
        request.wants_audio
    }
}

/// The rate to process and report audio at: the one the loaded model
/// itself reports (sherpa reads it from the ONNX metadata), or — only
/// for a model that reports nothing — the registry's catalogue value.
///
/// #244: the catalogue listed coqui, icefall-LJSpeech, kitten, mimic3,
/// melo, inflect and more at 16 kHz; the models output 22.05 / 24 /
/// 44.1 kHz. Pitch and stretch windows sized from the wrong rate were
/// 1.4–2.8× too short in real time, and hosts that configured their
/// output from the catalogue played the audio slow and pitch-dropped.
fn rate_or_catalogue(reported: i32, catalogue: u32) -> u32 {
    u32::try_from(reported)
        .ok()
        .filter(|rate| *rate > 0)
        .unwrap_or_else(|| catalogue.max(1))
}

/// Apply volume scaling and pitch shifting to a buffer of f32 samples.
///
/// Volume is a straightforward linear scale. Pitch uses the shared
/// duration-preserving shift (`engine::pitch_shift`: resample +
/// WSOLA stretch back) — output length always equals input length,
/// so word-timing estimates stay aligned. No-op at pitch 1.0.
fn apply_volume_and_pitch(samples: &[f32], volume: f32, pitch: f32, sample_rate: u32) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let shifted = if (pitch - 1.0).abs() > f32::EPSILON {
        crate::engine::pitch_shift(samples, f64::from(pitch), sample_rate)
    } else {
        samples.to_vec()
    };
    if (volume - 1.0).abs() > f32::EPSILON {
        shifted.iter().map(|&s| s * volume).collect()
    } else {
        shifted
    }
}

/// Convert f32 samples to little-endian PCM16 bytes (one allocation).
#[allow(clippy::cast_possible_truncation)]
fn samples_to_le_bytes(samples: &[f32]) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let s16 = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        pcm.extend_from_slice(&s16.to_le_bytes());
    }
    pcm
}

/// Write a 16-bit PCM mono WAV file. Returns `false` on I/O error.
fn write_wav(path: &std::path::Path, samples: &[f32], sample_rate: u32) -> bool {
    use std::io::Write;
    let Ok(mut f) = std::fs::File::create(path) else {
        return false;
    };
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let s16 = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        pcm.extend_from_slice(&s16.to_ne_bytes());
    }
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * 2; // 16-bit mono
                                     // WAV PCM header: block_align and bits_per_sample are u16, NOT u32 —
                                     // emitting them as 4 bytes shifts every subsequent field by 2 bytes
                                     // and produces a technically malformed header (most players tolerate
                                     // it but it's wrong per the RIFF spec).
    let block_align: u16 = 2;
    let bits_per_sample: u16 = 16;
    let riff_len = 36 + data_len;
    let header = [
        b"RIFF".as_slice(),
        &riff_len.to_le_bytes(),
        b"WAVE",
        b"fmt ",
        &16u32.to_le_bytes(), // PCM chunk size
        &1u16.to_le_bytes(),  // PCM format
        &1u16.to_le_bytes(),  // mono
        &sample_rate.to_le_bytes(),
        &byte_rate.to_le_bytes(),
        &block_align.to_le_bytes(),
        &bits_per_sample.to_le_bytes(),
        b"data",
        &data_len.to_le_bytes(),
    ]
    .concat();
    f.write_all(&header).is_ok() && f.write_all(&pcm).is_ok()
}

/// Play synthesised samples in-process on Windows via WASAPI (#120):
/// no subprocess, no temp file, no console window — the powershell
/// SoundPlayer path this replaces flashed a console per utterance in
/// GUI apps and left everything ever spoken recoverable in %TEMP%.
///
/// Returns `false` ONLY when WASAPI was unavailable BEFORE playback
/// began (no endpoint, COM failure, format rejection) — the caller
/// falls back to the file path. A failure AFTER playback started
/// (endpoint died mid-utterance) returns `true`: the user heard part
/// of it, and a fallback would replay the whole thing from the top.
#[cfg(windows)]
#[allow(clippy::too_many_lines)] // one linear WASAPI setup/play/teardown sequence
fn play_pcm_wasapi(samples: &[f32], sample_rate: u32) -> bool {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    if samples.is_empty() || sample_rate == 0 {
        return true;
    }

    // COM init mirrors sapi_engine: only balance what we initialised
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let did_init = com.is_ok();

    let played = (|| -> bool {
        unsafe {
            // enumerate → default render endpoint → audio client
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return false;
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return false;
            };
            let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
                return false;
            };

            // float32 mono at the model's rate; shared mode +
            // AUTOCONVERTPCM lets the engine resample when the mix
            // format differs
            let format = WAVEFORMATEX {
                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                nChannels: 1,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * 4,
                nBlockAlign: 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // 2-second buffer (100ns units) — long enough to absorb
            // scheduler jitter, short enough for responsive stop
            let hns_2s: i64 = 20_000_000;
            if client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    hns_2s,
                    0,
                    std::ptr::from_ref(&format),
                    None,
                )
                .is_err()
            {
                return false;
            }
            let Ok(buffer_frames) = client.GetBufferSize() else {
                return false;
            };
            let render: IAudioRenderClient = match client.GetService() {
                Ok(r) => r,
                Err(_) => return false,
            };

            let mut written = 0usize; // frames
            let total = samples.len();
            let bytes_of = |frames: u32| (frames as usize) * 4;

            // pre-fill before Start so playback begins immediately
            let fill = |written: &mut usize| -> bool {
                let Ok(padding) = client.GetCurrentPadding() else {
                    return false;
                };
                let free = buffer_frames - padding;
                if free == 0 {
                    return true;
                }
                let chunk = (free as usize).min(total - *written) as u32;
                if chunk == 0 {
                    return true;
                }
                let Ok(buf) = render.GetBuffer(chunk) else {
                    return false;
                };
                let src = &samples[*written..*written + chunk as usize];
                std::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), buf, bytes_of(chunk));
                if render.ReleaseBuffer(chunk, 0).is_err() {
                    return false;
                }
                *written += chunk as usize;
                true
            };

            if !fill(&mut written) {
                return false;
            }
            if client.Start().is_err() {
                return false;
            }

            // feed the remainder, honouring cancellation, then drain
            let ok = loop {
                if CANCEL_REQUESTED.load(Ordering::SeqCst) {
                    break false;
                }
                if written >= total {
                    break true;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                if !fill(&mut written) {
                    // mid-stream failure AFTER the pre-fill means the
                    // endpoint died mid-utterance (BT disconnect, RDP
                    // device swap). The user already heard part of it —
                    // best-effort-done, NOT fallback: the fallback
                    // replays the whole utterance from the top
                    // (Dasher-Windows PR review)
                    break true;
                }
            };
            if ok {
                // drain what the endpoint still holds before stopping
                let _ = client.GetCurrentPadding().map(|padding| {
                    let remaining_ms = (u64::from(padding) * 1000) / u64::from(sample_rate);
                    std::thread::sleep(std::time::Duration::from_millis(remaining_ms + 20));
                });
            }
            let _ = client.Stop();
            ok
        }
    })();

    if did_init {
        unsafe { CoUninitialize() };
    }
    played
}

/// Deletes the temp WAV when it goes out of scope — playback,
/// crash, or kill-on-stop (#139: spoken audio never outlives the
/// utterance on disk, generalizing #120's delete-after-wait).
struct TempWavGuard<'a>(&'a std::path::Path);
impl Drop for TempWavGuard<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

/// The spawned fallback player, if one is running — `stop()` kills
/// it so cancellation reaches PLAYBACK, not just synthesis (#139:
/// the old path's stop() was a no-op against aplay/afplay).
static FALLBACK_PLAYER: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// Play a temp WAV via the platform fallback command — Windows
/// primary playback is in-process WASAPI (`play_pcm_wasapi`, #120);
/// this file path runs only when WASAPI is unavailable (no endpoint,
/// COM failure, format rejection) or on Linux/macOS:
///
/// - Linux: `aplay`
/// - macOS: `afplay`
/// - Windows: powershell SoundPlayer with CREATE_NO_WINDOW; the
///   caller deletes the temp file after this returns (nothing spoken
///   stays on disk)
///
/// Failures are swallowed because playback is best-effort.
fn play_wav_file(path: &std::path::Path) {
    let result = if cfg!(target_os = "linux") {
        std::process::Command::new("aplay")
            .arg("-q")
            .arg(path)
            .spawn()
            .map(register_fallback_player)
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("afplay")
            .arg(path)
            .spawn()
            .map(register_fallback_player)
    } else if cfg!(target_os = "windows") {
        #[cfg(target_os = "windows")]
        use std::os::windows::process::CommandExt;
        let p = path.to_string_lossy().replace('\'', "''");
        let mut cmd = std::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            &format!("(New-Object Media.SoundPlayer '{p}').PlaySync()"),
        ]);
        #[cfg(target_os = "windows")]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW (#120)
        cmd.spawn().map(register_fallback_player)
    } else {
        return;
    };
    let _ = result;
}

/// Track the spawned player so `stop()` can kill it, then blocking-
/// wait — waking early when CANCEL_REQUESTED fires (#139: stop()
/// must interrupt playback, not just synthesis).
fn register_fallback_player(
    child: std::process::Child,
) -> std::io::Result<std::process::ExitStatus> {
    {
        let mut slot = FALLBACK_PLAYER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // a previous player should already be gone; if it lingers,
        // kill it so one voice plays at a time (the overlapping-
        // voices report)
        if let Some(mut old) = slot.take() {
            let _ = old.kill();
            let _ = old.wait(); // reap — no zombie players
        }
        *slot = Some(child);
    }
    loop {
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            let mut slot = FALLBACK_PLAYER
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(c) = slot.as_mut() {
                let _ = c.kill();
            }
            *slot = None;
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "playback cancelled",
            ));
        }
        // try_wait polls without blocking the cancellation checks
        let mut slot = FALLBACK_PLAYER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(c) = slot.as_mut() {
            match c.try_wait() {
                Ok(Some(status)) => {
                    *slot = None;
                    return Ok(status);
                }
                Ok(None) => {}
                Err(e) => {
                    *slot = None;
                    return Err(e);
                }
            }
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "player slot cleared",
            ));
        }
        drop(slot);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// ===== Model-config builders =====
//
// These helpers encapsulate the file-layout differences between Kokoro,
// Matcha, and the various VITS flavours (Piper, MMS, Coqui, Chinese, ...).
// They mirror the per-model logic in js-tts-wrapper / dotnet-tts-wrapper.

/// If `dir` has no top-level model files but has exactly one subdirectory,
/// return that subdirectory. Mirrors VoiceGarden's `ResolveModelScanDir`.
fn resolve_model_scan_dir(dir: &std::path::Path) -> std::path::PathBuf {
    let has_top = dir.join("tokens.txt").exists()
        || dir.join("model.onnx").exists()
        || dir.join("voices.bin").exists()
        || dir.join("espeak-ng-data").exists()
        || std::fs::read_dir(dir).is_ok_and(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|e| e.path().extension().is_some_and(|ext| ext == "onnx"))
        });
    if has_top {
        return dir.to_path_buf();
    }
    // No top-level files — look for a single subdirectory.
    if let Ok(entries) = std::fs::read_dir(dir) {
        let subdirs: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .collect();
        if subdirs.len() == 1 {
            return subdirs[0].path();
        }
    }
    dir.to_path_buf()
}

/// Find the primary model .onnx in a directory. Prefers `model.onnx`,
/// then falls back to the first .onnx that isn't an acoustic model or
/// vocoder. Mirrors VoiceGarden's `FindPrimaryModelOnnx`.
fn find_primary_model_onnx(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let model_onnx = dir.join("model.onnx");
    if model_onnx.exists() {
        return Some(model_onnx);
    }
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("onnx"))
            {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map_or(String::new(), str::to_ascii_lowercase);
                // Skip acoustic models and vocoders.
                if !name.starts_with("model-steps")
                    && !name.starts_with("vocos")
                    && !name.starts_with("vocoder")
                    && !name.starts_with("hifigan")
                {
                    return Some(path);
                }
            }
            None
        })
}

/// Return `Some(path)` only when `dir/name` exists on disk; otherwise `None`.
fn existing_path(dir: &std::path::Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    if p.exists() {
        Some(p.to_string_lossy().to_string())
    } else {
        None
    }
}

/// Walk `dir` and return the path of the first child matching `name`, if any.
fn find_file(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let path = entry.path();
            if path.file_name().is_some_and(|n| n == name) {
                Some(path)
            } else {
                None
            }
        })
}

/// Return the first existing file under `dir` matching one of `names`.
fn first_existing(dir: &std::path::Path, names: &[&str]) -> Option<std::path::PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.exists())
}

/// Heuristic: is this a Piper voice or another "GitHub-style" archive model
/// (Coqui / icefall / mimic3 / melo / vctk / ljs / cantonese / zh / kokoro)?
/// These layouts ship `espeak-ng-data/` rather than a lexicon and shouldn't
/// be configured with `dict_dir` (jieba would otherwise warn on every call).
fn is_piper_or_github_model(model_id: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "piper-",
        "coqui-",
        "icefall-",
        "mimic3-",
        "melo-",
        "vctk-",
        "zh-",
        "ljs-",
        "cantonese-",
        "kokoro-",
    ];
    PREFIXES.iter().any(|p| model_id.starts_with(p))
}

/// English-market model id? Matches the id spellings the registry
/// actually uses (`en_US`/`en_GB` locales, `-en-` segments, `-en`
/// suffixes). Deliberately NOT a bare "en" substring — that would
/// match "thorsten_emotional" and friends. Shared with the catalog
/// readiness surface (#92) — pub(crate) for that.
pub(crate) fn is_english_model_id(mid: &str) -> bool {
    ["-en-", "en_us", "en_gb", "en-us", "en-gb"]
        .iter()
        .any(|m| mid.contains(m))
        || mid.ends_with("-en")
}

/// Bilingual `<lang>_en` compound (zh_en, fa_en, …)? These models need
/// their own multi-language front-end — an English-only lexicon would
/// be wrong for them even though their id contains "en".
pub(crate) fn is_bilingual_en_compound(mid: &str) -> bool {
    let b = mid.as_bytes();
    if b.len() < 5 {
        return false;
    }
    for i in 0..=b.len() - 5 {
        if b[i].is_ascii_lowercase()
            && b[i + 1].is_ascii_lowercase()
            && b[i + 2] == b'_'
            && b[i + 3] == b'e'
            && b[i + 4] == b'n'
            && (i + 5 == b.len() || b[i + 5] == b'-' || b[i + 5] == b'_')
        {
            return true;
        }
    }
    false
}

/// Should lexicon auto-generation run for this model? Only for the
/// espeak-orphaned ENGLISH families (sherpa-onnx 2.x removed the
/// espeak-ng phonemizer, so piper / matcha-en / kokoro-en / kitten
/// synthesize silence without a lexicon). The gruut lexicon and the
/// aligned pairs are English; writing them into a non-English or
/// bilingual model would break it.
///
/// Id spellings verified against the pinned sherpa-onnx-models 1.1.0
/// registry: piper voices are `piper-en_US-amy-low` (no `vits-`
/// prefix), bilinguals are `kokoro-zh_en-*` / `matcha-fa_en-*`.
fn should_auto_generate_lexicon(model_type: &str, model_id_lower: &str) -> bool {
    if !is_english_model_id(model_id_lower) || is_bilingual_en_compound(model_id_lower) {
        return false;
    }
    match model_type {
        // misaki-convention orphans (pairs proven: p2p-misaki.tsv) and
        // espeak-convention matcha-en (generation becomes possible
        // once p2p-espeak.tsv ships, see #66; until then the pairs
        // lookup in ensure_generated_lexicon finds nothing)
        "kokoro" | "kitten" | "matcha" => true,
        // piper-style VITS layouts (registry: piper-en_US-*,
        // coqui-en-*, icefall-en-ljspeech-*, melo-en-*, vctk-en-*,
        // ljs-en-*). Plus inflect-en-* (tarball-verified: espeak-ng-data
        // and no lexicon) and willwade-patched-en_* (piper voice
        // re-exports, same orphan layout).
        "vits" => {
            is_piper_or_github_model(model_id_lower)
                || model_id_lower.starts_with("inflect-en")
                || model_id_lower.starts_with("willwade-patched-en")
        }
        _ => false,
    }
}

/// Should the lexiconCompat generation run for this model? (#82 Phase 2)
/// Allowlisted non-English VITS/piper-family models only — same family
/// rule as the English auto path's vits branch. `"mms"` is deliberately
/// absent: MMS models ship their own lexicon (the has-lexicon check
/// short-circuits anyway) and the registry has no German MMS entry; if
/// one ever appears, decide here rather than letting it silently skip.
/// `lang_bundle` is whether the model's language resolved to an
/// allowlist row (the caller has the registry metadata; this fn stays
/// pure for the registry test).
fn should_compat_generate_lexicon(model_type: &str, model_id_lower: &str) -> bool {
    // Grapheme-ready voices (#209) speak via the text path — a
    // generated lexicon or phoneme codepoints would only hijack
    // them (e.g. coqui-lt-cv once lt has a row for piper-lt).
    if crate::sherpa_catalog::is_grapheme_ready_model(model_id_lower) {
        return false;
    }
    match model_type {
        "vits" | "unknown" | "" => {
            is_piper_or_github_model(model_id_lower)
                || model_id_lower.starts_with("inflect-")
                || model_id_lower.starts_with("willwade-patched-")
        }
        _ => false,
    }
}

/// Collect all lexicon file paths in a model dir (lexicon.txt,
/// lexicon-*.txt — multilingual Kokoro ships several). Comma-joined,
/// deterministically sorted. Used by the Kokoro, VITS, and kitten
/// configs: under sherpa-onnx 2.x the lexicon is the only phonetic
/// front-end (espeak left the runtime). Returns `None` when no lexicon
/// files are present so the field is left unset.
fn collect_lexicons(dir: &std::path::Path) -> Option<String> {
    collect_lexicons_with(dir, None)
}

/// [`collect_lexicons`] plus one explicit extra lexicon path (#82: a
/// compat lexicon generated outside the model dir when the model dir is
/// read-only — it must be passed explicitly, it is not discovered).
/// Deterministically sorted, comma-joined as before.
fn collect_lexicons_with(dir: &std::path::Path, extra: Option<&std::path::Path>) -> Option<String> {
    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(crate::sherpa_lexicon::is_lexicon_file_name)
                })
                .collect()
        },
    );
    if let Some(extra) = extra.filter(|p| p.is_file()) {
        paths.push(extra.to_path_buf());
    }
    if paths.is_empty() {
        return None;
    }
    // Sort for deterministic ordering across platforms / readdir order.
    paths.sort();
    paths.dedup();
    Some(
        paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// Locate the dictionary directory for Chinese text normalisation. Kokoro zh
/// models keep `*.fst` files (date-zh.fst, number-zh.fst, phone-zh.fst) at the
/// model root; some VITS models nest a `dict/` folder. Returns `None` when no
/// FST/dict layout is present.
fn find_dict_dir(dir: &std::path::Path) -> Option<String> {
    let dict_sub = dir.join("dict");
    if dict_sub.is_dir() {
        return Some(dict_sub.to_string_lossy().to_string());
    }
    let has_fst = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .any(|e| {
            e.path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("fst"))
        });
    if has_fst {
        Some(dir.to_string_lossy().to_string())
    } else {
        None
    }
}

/// Kokoro config: model.onnx + voices.bin + tokens.txt (+ lexicon-*.txt +
/// dict_dir on multilingual builds; English-only ships neither — it is an
/// espeak orphan speaking via the generated lexicon.txt). Quantised
/// releases ship `model.int8.onnx`; `find_primary_model_onnx` resolves
/// both layouts.
fn build_kokoro_config(model_dir: &std::path::Path) -> sherpa_onnx::OfflineTtsKokoroModelConfig {
    // Prefer the canonical model.onnx; fall back to a directory scan that
    // skips vocoders and matcha acoustic models (handles model.int8.onnx).
    let model = find_primary_model_onnx(model_dir).unwrap_or_else(|| model_dir.join("model.onnx"));
    sherpa_onnx::OfflineTtsKokoroModelConfig {
        model: Some(model.to_string_lossy().to_string()),
        voices: existing_path(model_dir, "voices.bin"),
        tokens: Some(model_dir.join("tokens.txt").to_string_lossy().to_string()),
        // No espeak: sherpa-onnx 2.x removed the runtime phonemizer, so
        // data_dir (deprecated, ignored, warns on every load) is never
        // set. English-only Kokoro is an espeak orphan — it speaks via
        // the generated lexicon.txt (voicegarden-derived, see
        // sherpa_lexicon.rs). Multilingual Kokoro (e.g. zh_en) ships
        // lexicon-*.txt + Chinese dict; on English-only builds those
        // resolve to None.
        lexicon: collect_lexicons(model_dir),
        dict_dir: find_dict_dir(model_dir),
        // length_scale left at default — rate is applied via GenerationConfig.speed.
        ..Default::default()
    }
}

/// Supertonic config: four ONNX sessions (`duration_predictor`,
/// `text_encoder`, `vector_estimator`, `vocoder`) plus `tts.json`,
/// `unicode_indexer.bin`, and `voice.bin`. The sherpa-onnx release ships
/// int8-quantised onnx files (`<name>.int8.onnx`); fall back to the
/// unquantised `<name>.onnx` if the int8 variant is absent. Missing files
/// surface as `None` and sherpa-onnx will fail at `OfflineTts::create` with a
/// clear message — matching how the Kokoro builder handles an absent
/// `voices.bin`.
fn build_supertonic_config(
    model_dir: &std::path::Path,
) -> sherpa_onnx::OfflineTtsSupertonicModelConfig {
    sherpa_onnx::OfflineTtsSupertonicModelConfig {
        duration_predictor: first_existing(
            model_dir,
            &["duration_predictor.int8.onnx", "duration_predictor.onnx"],
        )
        .map(|p| p.to_string_lossy().to_string()),
        text_encoder: first_existing(model_dir, &["text_encoder.int8.onnx", "text_encoder.onnx"])
            .map(|p| p.to_string_lossy().to_string()),
        vector_estimator: first_existing(
            model_dir,
            &["vector_estimator.int8.onnx", "vector_estimator.onnx"],
        )
        .map(|p| p.to_string_lossy().to_string()),
        vocoder: first_existing(model_dir, &["vocoder.int8.onnx", "vocoder.onnx"])
            .map(|p| p.to_string_lossy().to_string()),
        tts_json: existing_path(model_dir, "tts.json"),
        unicode_indexer: existing_path(model_dir, "unicode_indexer.bin"),
        voice_style: existing_path(model_dir, "voice.bin"),
    }
}

/// Zipvoice config: encoder + decoder (int8 variants preferred) + tokens +
/// lexicon, plus the shared `vocos_24khz.onnx` vocoder.
///
/// The vocoder is *not* bundled in the zipvoice archive — it lives in the
/// separate `vocoder-models` release, so it's resolved from the model dir
/// first (custom layouts) then the user's base model dir (the same
/// shared-vocoder convention as Matcha). A missing vocoder is a hard error
/// with the download URL rather than a sherpa-onnx create() panic.
fn build_zipvoice_config(
    model_dir: &std::path::Path,
    base_dir: &std::path::Path,
) -> TtsResult<sherpa_onnx::OfflineTtsZipvoiceModelConfig> {
    let quant_onnx = |stem: &str| {
        first_existing(
            model_dir,
            &[&format!("{stem}.int8.onnx"), &format!("{stem}.onnx")],
        )
        .map(|p| p.to_string_lossy().to_string())
    };

    let vocoder = first_existing(model_dir, &["vocos_24khz.onnx", "vocoder.onnx"])
        .or_else(|| first_existing(base_dir, &["vocos_24khz.onnx", "vocoder.onnx"]));
    let vocoder = vocoder.ok_or_else(|| {
        TtsError(
            "Zipvoice requires the vocos_24khz.onnx vocoder, which is not bundled \
             with the model. Download it into {} from:\n  \
             https://github.com/k2-fsa/sherpa-onnx/releases/download/vocoder-models/vocos_24khz.onnx"
                .replace("{}", &base_dir.display().to_string()),
        )
    })?;

    Ok(sherpa_onnx::OfflineTtsZipvoiceModelConfig {
        tokens: existing_path(model_dir, "tokens.txt"),
        encoder: quant_onnx("encoder"),
        decoder: quant_onnx("decoder"),
        vocoder: Some(vocoder.to_string_lossy().to_string()),
        // No espeak (see build_kokoro_config): lexicon.txt is the only
        // phonetic front-end under sherpa-onnx 2.x.
        lexicon: existing_path(model_dir, "lexicon.txt"),
        // feat_scale / t_shift / target_rms / guidance_scale: 0.0 makes the
        // C API fall back to the model's trained defaults (same behaviour as
        // the sherpa-onnx CLI, which leaves them unset).
        ..Default::default()
    })
}

/// Pocket config: five ONNX components + two JSON sidecars. Only `decoder`,
/// `lm_flow`, and `lm_main` ship int8 variants in the quantised build —
/// `encoder` and `text_conditioner` are always plain `.onnx`.
fn build_pocket_config(model_dir: &std::path::Path) -> sherpa_onnx::OfflineTtsPocketModelConfig {
    let component = |stems: &[&str]| {
        stems
            .iter()
            .find_map(|s| first_existing(model_dir, &[s]))
            .map(|p| p.to_string_lossy().to_string())
    };
    sherpa_onnx::OfflineTtsPocketModelConfig {
        lm_flow: component(&["lm_flow.int8.onnx", "lm_flow.onnx"]),
        lm_main: component(&["lm_main.int8.onnx", "lm_main.onnx"]),
        encoder: component(&["encoder.int8.onnx", "encoder.onnx"]),
        decoder: component(&["decoder.int8.onnx", "decoder.onnx"]),
        text_conditioner: component(&["text_conditioner.int8.onnx", "text_conditioner.onnx"]),
        vocab_json: existing_path(model_dir, "vocab.json"),
        token_scores_json: existing_path(model_dir, "token_scores.json"),
        ..Default::default()
    }
}

/// Exact transcripts for the reference wavs bundled in the sherpa-onnx
/// zero-shot archives (from the sherpa-onnx docs — zipvoice requires the
/// transcript to match the audio, a mismatch audibly degrades the clone).
const ZIPVOICE_TEST_WAV_TRANSCRIPTS: &[(&str, &str)] = &[(
    "leijun-1.wav",
    "那还是三十六年前, 一九八七年. 我呢考上了武汉大学的计算机系.",
)];

fn bundled_reference_wav(model_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    for sub in ["test_wavs", "."] {
        let dir = model_dir.join(sub);
        if dir.is_dir() {
            let mut wavs: Vec<_> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
                .collect();
            wavs.sort();
            if let Some(first) = wavs.first() {
                return Some(first.clone());
            }
        }
    }
    None
}

/// Minimal RIFF/PCM wav reader for reference clips: 16-bit PCM mono only
/// (the sherpa-onnx test wavs and typical cloning references are 16-bit
/// mono; anything else errors clearly rather than being silently mangled).
#[allow(clippy::cast_precision_loss)] // stereo downmix averages samples
fn read_wav_mono_16bit(path: &std::path::Path) -> TtsResult<(Vec<f32>, i32)> {
    let bytes = std::fs::read(path)
        .map_err(|e| TtsError(format!("cannot read reference wav {}: {e}", path.display())))?;
    let rd = |off: usize| -> Option<u32> {
        bytes
            .get(off..off + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(TtsError(format!(
            "{} is not a RIFF/WAVE file",
            path.display()
        )));
    }
    // Walk chunks for fmt (format + rate) and data (samples).
    let (mut format, mut channels, mut rate, mut bits) = (0u16, 0u16, 0i32, 0u16);
    let mut samples: Vec<f32> = Vec::new();
    let mut off = 12;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let len = rd(off + 4).unwrap_or(0) as usize;
        let body = off + 8;
        match id {
            b"fmt " if len >= 16 => {
                format = u16::from_le_bytes(bytes[body..body + 2].try_into().unwrap());
                channels = u16::from_le_bytes(bytes[body + 2..body + 4].try_into().unwrap());
                rate = rd(body + 4).unwrap_or(0) as i32;
                bits = u16::from_le_bytes(bytes[body + 14..body + 16].try_into().unwrap());
            }
            b"data" => {
                let end = (body + len).min(bytes.len());
                samples = bytes[body..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                    .collect();
            }
            _ => {}
        }
        off = body + len + (len & 1); // chunks are word-aligned
    }
    if format != 1 || bits != 16 {
        return Err(TtsError(format!(
            "{}: only 16-bit PCM reference wavs are supported (got format {format}, {bits}-bit). \
             Convert with e.g. `ffmpeg -i in.mp3 -ac 1 -ar 24000 -c:a pcm_s16le out.wav`.",
            path.display()
        )));
    }
    if channels > 1 {
        // Downmix to mono by averaging channels (cloning references are
        // effectively mono anyway; sherpa-onnx expects a single channel).
        let frame_len = channels as usize;
        samples = samples
            .chunks_exact(frame_len)
            .map(|fr| fr.iter().sum::<f32>() / frame_len as f32)
            .collect();
    }
    if samples.is_empty() || rate == 0 {
        return Err(TtsError(format!(
            "{}: wav has no usable samples (rate {rate}, {} samples)",
            path.display(),
            samples.len()
        )));
    }
    Ok((samples, rate))
}

/// Parse a Supertonic voice id of the form `"sid:lang"` (e.g. `"6:ja"`)
/// into a `(speaker_id, language_code)` pair. A bare integer (`"6"`) is
/// accepted for backwards compatibility and defaults the language to `"en"`;
/// `None`/empty yields speaker 0 + `"en"`.
fn parse_supertonic_voice(voice: Option<&str>) -> (i32, String) {
    const DEFAULT_LANG: &str = "en";
    match voice {
        None | Some("") => (0, DEFAULT_LANG.to_string()),
        Some(v) => match v.split_once(':') {
            Some((sid_str, lang)) => {
                let sid = sid_str.parse::<i32>().unwrap_or(0);
                let lang = if lang.is_empty() { DEFAULT_LANG } else { lang };
                (sid, lang.to_string())
            }
            None => (v.parse::<i32>().unwrap_or(0), DEFAULT_LANG.to_string()),
        },
    }
}

/// Build one [`Voice`] per `(speaker, language)` pair for a Supertonic model.
/// Each voice id is `"sid:lang"` so [`SherpaOnnxEngine::speak`] can recover
/// both. With 10 preset speakers × 31 languages this yields 310 voices; the
/// list is deliberately exhaustive so callers can discover every combination.
fn supertonic_voices(info: &SherpaModelInfo) -> Vec<Voice> {
    let mut voices = Vec::new();
    for lang in &info.language {
        let iso639 = iso639_3(&lang.lang_code);
        let display = crate::types::locale_display_name(&lang.lang_code);
        for sid in 0..info.num_speakers {
            voices.push(Voice {
                id: format!("{sid}:{}", lang.lang_code),
                name: format!("Speaker {sid} ({})", lang.language_name),
                gender: Gender::Unknown,
                provider: "sherpaonnx".to_string(),
                language_codes: vec![LanguageCode {
                    bcp47: lang.lang_code.clone(),
                    iso639_3: iso639.clone(),
                    display: display.clone(),
                }],
            });
        }
    }
    voices
}

/// The BCP-47 tag for a registry language row (#160).
///
/// `lang_code` plus the region when the registry records an ISO 3166-1
/// alpha-2 `country` (`en` + `US` → `en-US`); a `lang_code` that already
/// carries a region or script (`en-GB`, `yue-HK`) is kept as-is. Rows the
/// registry could not resolve — `lang_code` empty or `"unknown"` — yield
/// an empty tag rather than a display name or a compound such as
/// `unknown-Azerbaijan` (the unresolved MMS rows carry a country *name*
/// there), and a `country` that is not an upper-case two-letter code is
/// ignored (the registry once recorded `"en"` as a region for a
/// bilingual `fa_en` voice).
pub(crate) fn sherpa_bcp47(lang_code: &str, country: &str) -> String {
    let lc = lang_code.trim();
    if lc.is_empty() || lc.eq_ignore_ascii_case("unknown") {
        return String::new();
    }
    if lc.contains('-') {
        return lc.to_string();
    }
    let region = country.trim();
    if region.len() == 2 && region.bytes().all(|b| b.is_ascii_uppercase()) {
        return format!("{lc}-{region}");
    }
    lc.to_string()
}

/// Kokoro's speaker-name convention: `af_bella` is an American-female
/// voice, `bm_lewis` a British-male one (`a`/`b` accent, `f`/`m`
/// gender, `_name` optional — v0.19's default voice is just `af`).
/// Returns `(gender, ISO region)` when `name` follows it; the other
/// Kokoro accents (`ef_`, `jf_`, `zf_`, …) and every non-Kokoro naming
/// scheme yield `None`.
fn kokoro_speaker_traits(name: &str) -> Option<(Gender, &'static str)> {
    let b = name.as_bytes();
    if b.len() < 2 || (b.len() > 2 && b[2] != b'_') {
        return None;
    }
    let region = match b[0] {
        b'a' => "US",
        b'b' => "GB",
        _ => return None,
    };
    let gender = match b[1] {
        b'f' => Gender::Female,
        b'm' => Gender::Male,
        _ => return None,
    };
    Some((gender, region))
}

/// `locale_display_name` with a fallback for an unresolvable tag.
fn display_name_for(bcp47: &str, fallback: &str) -> String {
    if bcp47.is_empty() {
        fallback.to_string()
    } else {
        crate::types::locale_display_name(bcp47)
    }
}

/// Voices for ANY registry entry (not just a loaded engine's) — shared
/// by `get_voices` and the ctx-free installed-voice catalogue (#102):
/// one voice per speaker (supertonic: speaker × language).
///
/// The numeric speaker id stays the selection key (`speak` parses it).
/// The registry's `voice_names` supply display names where curated
/// (Kokoro en-v0_19, Supertonic); otherwise `"Speaker N"`. The language
/// tag is derived from `lang_code` + `country` — never from the
/// human-readable `language_name`, which is not a BCP-47 tag (#160:
/// every Kokoro row reported `English` as `bcp47`).
pub(crate) fn voices_for_info(info: &SherpaModelInfo) -> Vec<Voice> {
    if info.model_type == "supertonic" {
        return supertonic_voices(info);
    }
    let first = info.language.first();
    let pack_tag = first.map_or(String::new(), |l| sherpa_bcp47(&l.lang_code, &l.country));
    let pack_display = display_name_for(&pack_tag, first.map_or("", |l| l.language_name.as_str()));
    let iso639 = iso639_3(&pack_tag);
    let english_pack = pack_tag == "en" || pack_tag.starts_with("en-");
    let kokoro = info.model_type == "kokoro";
    (0..info.num_speakers)
        .map(|i| {
            let id = i.to_string();
            let named = info.voice_names.get(&id).map(String::as_str);
            // Kokoro's name prefix encodes accent + gender per speaker
            // (`af_*`/`am_*` American, `bf_*`/`bm_*` British) — a finer
            // regional tag than the pack's own, for English packs only.
            let traits = if kokoro {
                named.and_then(kokoro_speaker_traits)
            } else {
                None
            };
            let bcp47 = match traits {
                Some((_, region)) if english_pack => format!("en-{region}"),
                _ => pack_tag.clone(),
            };
            let display = if bcp47 == pack_tag {
                pack_display.clone()
            } else {
                display_name_for(&bcp47, "")
            };
            Voice {
                id,
                name: named.map_or_else(|| format!("Speaker {i}"), str::to_string),
                gender: traits.map_or(Gender::Unknown, |(g, _)| g),
                provider: "sherpaonnx".to_string(),
                language_codes: vec![LanguageCode {
                    bcp47,
                    iso639_3: iso639.clone(),
                    display,
                }],
            }
        })
        .collect()
}

/// Matcha config: acoustic-model.onnx + vocoder.onnx + tokens.txt.
///
/// Matcha tarballs ship the acoustic model only — the vocoder is a separate
/// download (commonly `hifigan_v2.onnx`, or `vocos-22khz-univ.onnx` for newer
/// models). We look for the vocoder in the model directory first, then fall
/// back to the user's base model dir so a single shared vocoder can be reused
/// across Matcha models.
fn build_matcha_config(
    model_dir: &std::path::Path,
    base_dir: &std::path::Path,
) -> TtsResult<sherpa_onnx::OfflineTtsMatchaModelConfig> {
    // Acoustic model: try the canonical names in order of prevalence.
    let acoustic = first_existing(
        model_dir,
        &[
            "acoustic-model.onnx",
            "model-steps-3.onnx",
            "model-steps-1000.onnx",
            "model.onnx",
        ],
    )
    .ok_or_else(|| TtsError("Matcha acoustic model not found".into()))?;

    // Vocoder: prefer co-located; fall back to shared in base_dir.
    let vocoder = first_existing(
        model_dir,
        &[
            "hifigan_v2.onnx",
            "hifigan_v2_en_zh.onnx",
            "hifigan_vitimator_v2.onnx",
            "vocos-22khz-univ.onnx",
            "vocos-16khz-univ.onnx",
            "vocoder.onnx",
        ],
    )
    .or_else(|| {
        first_existing(
            base_dir,
            &[
                "vocos-22khz-univ.onnx",
                "vocos-16khz-univ.onnx",
                "hifigan_v2.onnx",
                "vocoder.onnx",
            ],
        )
    });

    Ok(sherpa_onnx::OfflineTtsMatchaModelConfig {
        acoustic_model: Some(acoustic.to_string_lossy().to_string()),
        vocoder: vocoder.as_ref().map(|p| p.to_string_lossy().to_string()),
        lexicon: existing_path(model_dir, "lexicon.txt"),
        tokens: Some(model_dir.join("tokens.txt").to_string_lossy().to_string()),
        // No espeak (see build_kokoro_config): matcha-en is an espeak
        // orphan speaking via the generated lexicon.txt.
        dict_dir: existing_path(model_dir, "dict"),
        ..Default::default()
    })
}

/// VITS-family config. The right combination of lexicon / dict_dir
/// depends on where the model came from:
///
/// - Piper / GitHub models → espeak orphans; the lexicon (generated or
///   bundled) is the only front-end under sherpa-onnx 2.x.
/// - Chinese/Cantonese models → use `dict/` for jieba segmentation.
/// - MMS and other VITS → `lexicon.txt` if present, else nothing.
///
/// `data_dir` (espeak-ng-data) is never set: sherpa-onnx 2.x removed the
/// runtime phonemizer, so the field is deprecated, ignored, and only
/// produces a stderr WARNING when populated.
fn build_vits_config(
    model_dir: &std::path::Path,
    is_piper_or_github: bool,
    is_chinese: bool,
    compat_lexicon: Option<&std::path::Path>,
) -> sherpa_onnx::OfflineTtsVitsModelConfig {
    // Try the canonical name first, then scan for any non-acoustic .onnx
    // (handles Piper's en_US-amy-low.onnx naming convention).
    let model = find_primary_model_onnx(model_dir)
        .or_else(|| first_existing(model_dir, &["vits-model.onnx", "generator.onnx"]))
        .unwrap_or_else(|| model_dir.join("model.onnx"));

    // Pick the right phonetic back-end.
    //
    // sherpa-onnx 2.x removed the bundled espeak-ng phonemizer: `data_dir`
    // is deprecated and ignored at runtime (every model load prints a
    // WARNING from offline-tts-vits-model-config.cc when it is set), and
    // the text front-ends are the built-in lexicon (lexicon.txt) or
    // caller-side phonemization. Piper models ship espeak-ng-data only,
    // so under 2.x they speak only when a lexicon.txt is supplied
    // alongside — the engine drops one in from the voicegarden lexicon
    // cache when available (Phase 2). We therefore pass data_dir: None
    // and keep only the dict_dir (jieba) plumbing, which is NOT
    // deprecated.
    let dict_dir = if is_piper_or_github {
        // Piper & friends would use espeak-ng-data; jieba would just complain.
        None
    } else if is_chinese {
        // Chinese voices need jieba — point dict_dir at the bundled `dict/`.
        existing_path(model_dir, "dict").or_else(|| {
            // Some archives nest the dict directory under a child folder.
            std::fs::read_dir(model_dir).ok().and_then(|entries| {
                entries.filter_map(Result::ok).find_map(|e| {
                    let p = e.path();
                    if p.is_dir() && p.join("dict.txt").exists() {
                        Some(p.to_string_lossy().to_string())
                    } else {
                        None
                    }
                })
            })
        })
    } else {
        // MMS / vanilla VITS: fall back to a sibling dict/ directory only
        // when lexicon.txt is absent.
        let has_lexicon = model_dir.join("lexicon.txt").exists();
        if has_lexicon {
            None
        } else {
            existing_path(model_dir, "dict")
        }
    };

    sherpa_onnx::OfflineTtsVitsModelConfig {
        model: Some(model.to_string_lossy().to_string()),
        tokens: Some(model_dir.join("tokens.txt").to_string_lossy().to_string()),
        // 2.x: the lexicon IS the phonetic back-end. Pass every
        // lexicon*.txt found (lexicon.txt, lexicon-us-en.txt, …) —
        // including Piper models, whose 1.x behavior ("prefer espeak,
        // ignore lexicon") inverted when espeak left the runtime. The
        // explicit compat lexicon (#82) is merged in when it had to be
        // written outside the model dir.
        lexicon: collect_lexicons_with(model_dir, compat_lexicon),
        // Deprecated + ignored by sherpa-onnx 2.x (see the note above);
        // kept None so model loads don't warn on stderr.
        data_dir: None,
        dict_dir,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #201: a `<speak>` document becomes its plain text — tag names
    /// AND attribute values dropped — while plain text passes through
    /// untouched (None).
    #[test]
    fn ssml_document_to_plain_drops_markup_and_attributes() {
        let ssml = "<speak version=\"1.0\" xml:lang=\"en-US\" \
                    xmlns=\"http://www.w3.org/2001/10/synthesis\">\
                    Hello from SSML.</speak>";
        assert_eq!(
            ssml_document_to_plain(ssml).as_deref(),
            Some("Hello from SSML.")
        );
        // Leading whitespace / upper-case tag still detected.
        assert_eq!(
            ssml_document_to_plain("  <SPEAK>Hi there.</SPEAK>").as_deref(),
            Some("Hi there.")
        );
        // A <voice> wrapper's name attribute is not spoken either.
        assert_eq!(
            ssml_document_to_plain("<speak><voice name=\"x\">Spoken.</voice></speak>").as_deref(),
            Some("Spoken.")
        );
        // Plain text (tts_speak) is not SSML input: untouched.
        assert_eq!(ssml_document_to_plain("Hello from SSML."), None);
        assert_eq!(ssml_document_to_plain("two < three"), None);
    }

    /// #228: digit runs expand to written Cantonese/Mandarin
    /// numerals so sherpa's CJK front-end stops OOV-dropping them.
    #[test]
    fn cjk_number_runs_expand_to_written_numerals() {
        assert_eq!(expand_cjk_number_runs("我有3隻狗"), "我有三隻狗");
        assert_eq!(expand_cjk_number_runs("12月25日"), "十二月二十五日");
        assert_eq!(expand_cjk_number_runs("0"), "零");
        assert_eq!(expand_cjk_number_runs("10"), "十");
        assert_eq!(expand_cjk_number_runs("11"), "十一");
        assert_eq!(expand_cjk_number_runs("100"), "一百");
        assert_eq!(expand_cjk_number_runs("101"), "一百零一");
        assert_eq!(expand_cjk_number_runs("110"), "一百一十");
        assert_eq!(expand_cjk_number_runs("1000"), "一千");
        assert_eq!(expand_cjk_number_runs("1005"), "一千零五");
        assert_eq!(expand_cjk_number_runs("1010"), "一千零一十");
        assert_eq!(expand_cjk_number_runs("10000"), "一萬");
        assert_eq!(expand_cjk_number_runs("10005"), "一萬零五");
        assert_eq!(expand_cjk_number_runs("12345"), "一萬二千三百四十五");
        assert_eq!(expand_cjk_number_runs("100000"), "十萬");
        assert_eq!(expand_cjk_number_runs("100000000"), "一億");
        assert_eq!(expand_cjk_number_runs("3.14"), "三點一四");
        assert_eq!(expand_cjk_number_runs("50%"), "百分之五十");
        assert_eq!(expand_cjk_number_runs("-3"), "負三");
        // CJK-adjacent negative (no space needed in CJK typing) and
        // negative percent ordering
        assert_eq!(expand_cjk_number_runs("溫度-3度"), "溫度負三度");
        assert_eq!(expand_cjk_number_runs("-50%"), "負百分之五十");
        // Ranges/words keep their hyphen (ASCII prev guard)
        assert_eq!(expand_cjk_number_runs("a-3"), "a-三");
        assert_eq!(expand_cjk_number_runs("1,000"), "一千");
        assert_eq!(expand_cjk_number_runs("今天是25日"), "今天是二十五日");
        // No digits: untouched (identity fast path).
        assert_eq!(expand_cjk_number_runs("我有三隻狗"), "我有三隻狗");
        // Beyond 垓 scale (7 groups of 4): left as-is (OOV-drops
        // as before).
        assert_eq!(
            expand_cjk_number_runs("1234567890123456789012345"),
            "1234567890123456789012345"
        );
    }

    /// #228 gate: monolingual Chinese rows only — bilingual zh_en
    /// voices and MMS models are excluded.
    #[test]
    fn is_cjk_text_model_gates_monolingual_chinese_only() {
        fn info(model_type: &str, codes: &[&str]) -> SherpaModelInfo {
            SherpaModelInfo {
                id: "x".to_string(),
                model_type: model_type.to_string(),
                engines: "sherpa-onnx".to_string(),
                name: "x".to_string(),
                language: codes
                    .iter()
                    .map(|c| SherpaLanguage {
                        lang_code: (*c).to_string(),
                        language_name: (*c).to_string(),
                        country: String::new(),
                    })
                    .collect(),
                sample_rate: 16_000,
                num_speakers: 1,
                quality: String::new(),
                url: String::new(),
                compression: true,
                filesize_mb: 0.0,
                license: String::new(),
                license_url: String::new(),
                voice_names: std::collections::BTreeMap::default(),
                g2p_bundle: None,
            }
        }
        assert!(is_cjk_text_model(&info("vits", &["yue"])));
        assert!(is_cjk_text_model(&info("vits", &["zh"])));
        assert!(is_cjk_text_model(&info("matcha", &["cmn"])));
        // Bilingual zh_en voices keep English figure reading.
        assert!(!is_cjk_text_model(&info("kokoro", &["zh", "en"])));
        // MMS keeps its own digit-word normalization.
        assert!(!is_cjk_text_model(&info("mms", &["yue"])));
        assert!(!is_cjk_text_model(&info("vits", &["en"])));
        assert!(!is_cjk_text_model(&info("vits", &[])));
        // Bilingual detection is the complement: zh+en only.
        assert!(is_bilingual_zh_en_model(&info("kokoro", &["zh", "en"])));
        assert!(!is_bilingual_zh_en_model(&info("vits", &["zh"])));
        assert!(!is_bilingual_zh_en_model(&info("vits", &["en"])));
        assert!(!is_bilingual_zh_en_model(&info("mms", &["zh", "en"])));
    }

    /// #232: bilingual zh_en figures expand per script context —
    /// Chinese next to Han, English next to Latin.
    #[cfg(feature = "sherpa-g2p")]
    #[test]
    fn bilingual_zh_en_runs_expand_by_script_context() {
        assert_eq!(expand_bilingual_zh_en_runs("我有3隻狗。"), "我有三隻狗。");
        assert_eq!(
            expand_bilingual_zh_en_runs("今天是12月26日。"),
            "今天是十二月二十六日。"
        );
        assert_eq!(
            expand_bilingual_zh_en_runs("I have 3 dogs."),
            "I have three dogs."
        );
        assert_eq!(
            expand_bilingual_zh_en_runs("It is 25 December."),
            "It is twenty-five December."
        );
        assert_eq!(
            expand_bilingual_zh_en_runs("Call 911 now"),
            "Call nine hundred eleven now"
        );
        // Measure-word side wins for ambiguous neighbors.
        assert_eq!(
            expand_bilingual_zh_en_runs("I have 3隻狗 and 2 cats"),
            "I have 三隻狗 and two cats"
        );
        // Latin negatives: magnitude normalized, "minus" prefixed
        // (the en normalizer itself rejects '-').
        assert_eq!(
            expand_bilingual_zh_en_runs("-3 degrees"),
            "minus three degrees"
        );
        assert_eq!(expand_bilingual_zh_en_runs("-50%"), "minus fifty percent");
        // Sentence terminators bound the context scan: the CJK
        // next sentence must not classify this run.
        assert_eq!(
            expand_bilingual_zh_en_runs("I have 3. 狗狗乖"),
            "I have three. 狗狗乖"
        );
    }

    /// #229: pocket runaway guard — terminator appended only when
    /// the text ends in an alphanumeric character.
    #[test]
    fn ensure_sentence_terminator_only_after_alphanumerics() {
        assert_eq!(ensure_sentence_terminator("Hello"), "Hello.");
        assert_eq!(ensure_sentence_terminator("Yes please"), "Yes please.");
        assert_eq!(ensure_sentence_terminator("Hello."), "Hello.");
        assert_eq!(ensure_sentence_terminator("Hello!"), "Hello!");
        assert_eq!(ensure_sentence_terminator("Hello,"), "Hello,");
        assert_eq!(ensure_sentence_terminator("Hello?"), "Hello?");
        assert_eq!(ensure_sentence_terminator(""), "");
        assert_eq!(ensure_sentence_terminator("  "), "  ");
        assert_eq!(ensure_sentence_terminator("Hello "), "Hello.");
    }

    /// #201 end to end (cache-gated like the Phonon tests): the same
    /// sentence inside a fully attributed `<speak>` element must
    /// synthesize to roughly the plain-text audio length, not several
    /// times longer with the attributes read out. Measured pre-fix on
    /// this model through the C ABI: 3.75 s vs 1.35 s plain.
    #[test]
    fn speak_ssml_attributes_are_not_spoken() {
        let base =
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rust-tts-wrapper/sherpaonnx"));
        let Some(base) = base.filter(|b| b.join("coqui-en-ljspeech/model.onnx").is_file()) else {
            eprintln!("skipping: coqui-en-ljspeech not installed locally");
            return;
        };
        // modelPath pins the base dir explicitly — no dependence on
        // TTS_MODELS_DIR, which parallel tests may borrow.
        let creds = format!(
            r#"{{"modelId":"coqui-en-ljspeech","modelPath":{}}}"#,
            serde_json::Value::String(base.to_string_lossy().into_owned())
        );
        let engine =
            crate::factory::create_engine("sherpaonnx", &creds).expect("sherpaonnx engine");
        let text = "Hello from SSML.";
        let plain = engine
            .synth_to_wav(text, None, 1.0, 1.0, 1.0)
            .expect("plain synth");
        let ssml = "<speak version=\"1.0\" xml:lang=\"en-US\" \
                    xmlns=\"http://www.w3.org/2001/10/synthesis\">\
                    Hello from SSML.</speak>";
        let wrapped = engine
            .synth_to_wav(ssml, None, 1.0, 1.0, 1.0)
            .expect("ssml synth");
        assert!(!plain.is_empty() && !wrapped.is_empty());
        // WAV length tracks duration at a fixed sample rate: the
        // attributed SSML must stay within 30% of the plain text.
        assert!(
            wrapped.len() * 10 <= plain.len() * 13,
            "attributed SSML must not be read aloud: plain={} ssml={}",
            plain.len(),
            wrapped.len()
        );
    }

    #[test]
    fn batch_count_comes_from_sherpas_progress() {
        // sherpa-onnx passes (batches done) / (number of batches).
        assert_eq!(batches_from_progress(0, 1.0), Some(1));
        assert_eq!(batches_from_progress(0, 0.5), Some(2));
        assert_eq!(batches_from_progress(1, 1.0), Some(2));
        assert_eq!(batches_from_progress(0, 1.0 / 3.0), Some(3));
        assert_eq!(batches_from_progress(2, 1.0), Some(3));
        assert_eq!(batches_from_progress(1, 0.5), Some(4), "batch 2 of 4");
        assert_eq!(batches_from_progress(0, 0.0), None, "nothing reported");
        assert_eq!(batches_from_progress(0, 1.5), None);
        assert_eq!(
            batches_from_progress(1, 0.75),
            None,
            "not a whole number of batches"
        );
    }

    #[test]
    fn speech_ends_before_a_trailing_pause() {
        let rate = 1000;
        let mut samples = vec![0.5_f32; 400];
        samples.extend(vec![0.0; 150]);
        assert_eq!(speech_end_sample(&samples, rate), 400);
        // A pause longer than the three-second look-back: the speech is
        // taken to end where the look-back starts.
        let mut long = vec![0.5_f32; 100];
        long.extend(vec![0.0; 5000]);
        assert_eq!(speech_end_sample(&long, rate), 2100);
        assert_eq!(speech_end_sample(&[0.0; 100], rate), 0, "silence only");
        assert_eq!(speech_end_sample(&[0.5; 10], rate), 10, "no pause");
        // The threshold follows the signal: a quiet sentence still ends
        // where its last sound does.
        let mut quiet = vec![0.02_f32; 300];
        quiet.extend(vec![0.0; 100]);
        assert_eq!(speech_end_sample(&quiet, rate), 300);
    }

    #[test]
    fn cut_positions_map_onto_the_delivered_samples_without_gaps() {
        // Unchanged, stretched (pitch up) and squeezed (pitch down) audio —
        // pitch preserves duration today, but the mapping must stay
        // gap-free for any output length.
        for (batch, out) in [(1000_u64, 1000_u64), (1000, 1500), (1000, 743), (997, 1)] {
            let cuts = [0_u64, 1, 3, 250, 600, batch];
            let pieces: Vec<(usize, usize)> = cuts
                .windows(2)
                .map(|pair| {
                    (
                        delivered_sample(pair[0], batch, out),
                        delivered_sample(pair[1], batch, out),
                    )
                })
                .collect();
            for pair in pieces.windows(2) {
                assert_eq!(
                    pair[0].1, pair[1].0,
                    "pieces join up (batch {batch}, out {out})"
                );
            }
            assert_eq!(pieces[0].0, 0);
            assert_eq!(
                pieces[pieces.len() - 1].1,
                out as usize,
                "every delivered sample is handed over (batch {batch}, out {out})"
            );
            for (from, to) in pieces {
                assert!(from <= to);
            }
        }
    }

    /// #139: the delete-on-drop guard removes the temp WAV even when
    /// playback is killed mid-flight (spoken audio never outlives the
    /// utterance on disk).
    #[test]
    fn temp_wav_guard_deletes_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("utterance.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        {
            let _guard = TempWavGuard(&wav);
            assert!(wav.is_file());
        }
        assert!(!wav.exists(), "guard deleted the file");
    }

    /// #139: stop() during fallback playback kills the child and the
    /// wait returns Interrupted (the old blocking wait ignored
    /// cancellation entirely).
    #[test]
    fn fallback_player_wait_honours_cancel() {
        CANCEL_REQUESTED.store(false, Ordering::SeqCst);
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let t = std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(80));
            CANCEL_REQUESTED.store(true, Ordering::SeqCst);
        });
        let res = register_fallback_player(child);
        t.join().unwrap();
        assert!(res.is_err(), "cancelled wait is an error");
        let err = format!("{}", res.unwrap_err());
        assert!(err.contains("cancelled"), "names the cause: {err}");
        CANCEL_REQUESTED.store(false, Ordering::SeqCst);
        // the slot is clear again
        let slot = FALLBACK_PLAYER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(slot.is_none());
    }

    #[test]
    fn test_apply_volume_and_pitch_identity() {
        let samples = [0.0_f32, 0.5, -0.5, 1.0, -1.0];
        let out = apply_volume_and_pitch(&samples, 1.0, 1.0, 22_050);
        assert_eq!(out.len(), samples.len());
        for (a, b) in samples.iter().zip(out.iter()) {
            assert!((a - b).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn test_apply_volume_scales_amplitude() {
        let samples = [0.5_f32, -0.5];
        let out = apply_volume_and_pitch(&samples, 2.0, 1.0, 22_050);
        assert!((out[0] - 1.0).abs() < f32::EPSILON);
        assert!((out[1] - (-1.0)).abs() < f32::EPSILON);
    }

    #[test]
    fn test_apply_volume_zero_silences() {
        let samples = [0.5_f32, -0.25, 0.8];
        let out = apply_volume_and_pitch(&samples, 0.0, 1.0, 22_050);
        for s in &out {
            assert!(s.abs() < f32::EPSILON);
        }
    }

    #[test]
    fn test_apply_pitch_preserves_length() {
        // Duration-preserving shift on a real-length signal: length is
        // unchanged at any pitch, the audio actually changes, and the
        // level is kept (the shift is a normalised overlap-add).
        let sr = 22_050;
        let samples: Vec<f32> = (0..sr)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let phase = 2.0 * std::f32::consts::PI * 200.0 * i as f32 / sr as f32;
                phase.sin()
            })
            .collect();
        let peak = |x: &[f32]| x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        // Zero-crossing fundamental over the steady middle half.
        #[allow(clippy::cast_precision_loss)]
        let freq = |x: &[f32]| {
            let mid = &x[x.len() / 4..x.len() * 3 / 4];
            let crossings = mid
                .windows(2)
                .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                .count();
            crossings as f32 / (2.0 * mid.len() as f32 / sr as f32)
        };
        for pitch in [2.0_f32, 0.5, 1.5] {
            let out = apply_volume_and_pitch(&samples, 1.0, pitch, sr);
            assert_eq!(out.len(), samples.len(), "pitch {pitch}: length");
            assert_ne!(out, samples, "pitch {pitch}: the audio changes");
            assert!(
                (peak(&out) - 1.0).abs() < 0.1,
                "pitch {pitch}: level kept, peak {}",
                peak(&out)
            );
            let want = 200.0 * pitch;
            assert!(
                (freq(&out) - want).abs() < want * 0.15,
                "pitch {pitch}: fundamental {} Hz, want ~{want}",
                freq(&out)
            );
        }
        // A sub-frame input passes through the stretch's floor
        // unchanged in length.
        let blip = vec![0.5f32; 100];
        assert_eq!(
            apply_volume_and_pitch(&blip, 1.0, 2.0, sr).len(),
            blip.len()
        );
    }

    #[test]
    fn test_apply_volume_and_pitch_empty_input() {
        assert_eq!(apply_volume_and_pitch(&[], 1.0, 1.0, 22_050).first(), None);
        assert_eq!(apply_volume_and_pitch(&[], 2.0, 0.5, 22_050).first(), None);
    }

    #[test]
    fn test_is_piper_or_github_model_known_piper_prefix() {
        assert!(is_piper_or_github_model("piper-en-amy-medium"));
        assert!(is_piper_or_github_model("coqui-en-ljspeech"));
        assert!(is_piper_or_github_model("icefall-tts"));
        assert!(is_piper_or_github_model("mimic3-en"));
        assert!(is_piper_or_github_model("melo-en"));
        assert!(is_piper_or_github_model("vctk-en"));
        assert!(is_piper_or_github_model("zh-cantonese"));
        assert!(is_piper_or_github_model("ljs-en"));
        assert!(is_piper_or_github_model("cantonese-yue-xiaomaiiwn"));
        assert!(is_piper_or_github_model("kokoro-en-v0_19"));
    }

    #[test]
    fn test_lexicon_gate_against_full_registry() {
        // Run the gate over the real registry and compare per-family
        // counts against pinned expectations. Loop-2 found piper ids
        // carry no vits- prefix (the whole fleet excluded) and loop-3
        // found inflect-en-* / willwade-patched-en_* excluded — both
        // false negatives invisible to invariant-only assertions.
        // When a registry update adds models, update these counts
        // deliberately: a count DROP is a gate regression.
        let mut families: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for (id, m) in sherpa_onnx_models::models() {
            let lower = id.to_lowercase();
            let gated = should_auto_generate_lexicon(&m.model_type, &lower);
            // bilingual <lang>_en compounds are never included ("_en"
            // alone is too crude — "northern_english" contains it)
            assert!(
                !(gated && is_bilingual_en_compound(&lower)),
                "bilingual model {id} passed the lexicon gate"
            );
            // everything included is an English-market id
            assert!(
                !gated || is_english_model_id(&lower),
                "{id} passed the gate without an English id marker"
            );
            if gated {
                let family = lower.split(['-', '_']).next().unwrap_or("?").to_string();
                *families.entry(family).or_default() += 1;
            }
        }
        let expected: &[(&str, usize)] = &[
            // piper fleet + piper-style layouts
            ("piper", 132),
            ("willwade", 6), // willwade-patched-en_* piper re-exports
            ("coqui", 3),
            ("icefall", 3), // matcha icefall-en-ljspeech + vits -low/-high
            ("inflect", 2),
            ("melo", 1),
            ("vctk", 1),
            ("ljs", 1),
            // misaki-convention orphans
            ("kokoro", 2), // kokoro-en-v0_19, kokoro-en-int8-v0_19
            // kitten ids split across nano/micro/mini name prefixes
            ("nano", 4),
            ("micro", 1),
            ("mini", 2),
        ];
        for (family, count) in expected {
            assert_eq!(
                families.get(*family).copied().unwrap_or(0),
                *count,
                "family '{family}' gated count changed — gate regression or registry update: {families:?}"
            );
        }
        // nothing outside the expected families sneaks in
        assert_eq!(
            families.len(),
            expected.len(),
            "unexpected families gated in: {families:?}"
        );
    }

    #[test]
    fn test_should_auto_generate_lexicon_orphaned_english_families() {
        // ids as they appear in the sherpa-onnx-models registry
        // misaki-convention orphans
        assert!(should_auto_generate_lexicon("kokoro", "kokoro-en-v0_19"));
        assert!(should_auto_generate_lexicon(
            "kokoro",
            "kokoro-en-int8-v0_19"
        ));
        assert!(should_auto_generate_lexicon("kitten", "nano-en-v0_1-fp16"));
        assert!(should_auto_generate_lexicon("kitten", "micro-en-v0_8"));
        // espeak-convention orphans
        assert!(should_auto_generate_lexicon(
            "matcha",
            "icefall-en-ljspeech"
        ));
        // piper registry ids carry NO vits- prefix
        assert!(should_auto_generate_lexicon("vits", "piper-en_us-amy-low"));
        assert!(should_auto_generate_lexicon(
            "vits",
            "piper-en_gb-alan-medium"
        ));
        // piper-style GitHub layouts
        assert!(should_auto_generate_lexicon("vits", "coqui-en-ljspeech"));
        assert!(should_auto_generate_lexicon(
            "vits",
            "icefall-en-ljspeech-low"
        ));
        assert!(should_auto_generate_lexicon("vits", "melo-en-melo-tts"));
        assert!(should_auto_generate_lexicon("vits", "vctk-en-vctk"));
    }

    #[test]
    fn test_should_auto_generate_lexicon_refuses_everything_else() {
        // bilingual <lang>_en compounds must never get an English-only
        // lexicon, even though their ids contain "en"
        assert!(!should_auto_generate_lexicon("kokoro", "kokoro-zh_en-int8"));
        assert!(!should_auto_generate_lexicon(
            "kokoro",
            "kokoro-zh_en-multi-lang"
        ));
        assert!(!should_auto_generate_lexicon(
            "matcha",
            "matcha-fa_en-khadijah"
        ));
        assert!(!should_auto_generate_lexicon(
            "matcha",
            "icefall-zh_en-zh-en"
        ));
        assert!(!should_auto_generate_lexicon("vits", "melo-zh_en-melo-tts"));
        // non-English models
        assert!(!should_auto_generate_lexicon("kokoro", "kokoro-jp-v1"));
        assert!(!should_auto_generate_lexicon(
            "vits",
            "piper-de_de-thorsten-high"
        ));
        // "en" inside another word is not an English marker
        assert!(!should_auto_generate_lexicon(
            "vits",
            "piper-de_de-thorsten_emotional-medium"
        ));
        assert!(!should_auto_generate_lexicon("vits", "vits-mms-deu"));
        // English but not an orphaned family (MMS ships lexicons;
        // supertonic/pocket have their own front-ends)
        assert!(!should_auto_generate_lexicon("mms", "mms-eng"));
        assert!(!should_auto_generate_lexicon(
            "supertonic",
            "supertonic-3-en"
        ));
        assert!(!should_auto_generate_lexicon("pocket", "pocket-en"));
        // English vits that isn't a piper-style layout
        assert!(!should_auto_generate_lexicon("vits", "vits-mms-eng"));
        // unknown type
        assert!(!should_auto_generate_lexicon("unknown", "some-en"));
    }

    #[test]
    fn test_is_piper_or_github_model_other_returns_false() {
        assert!(!is_piper_or_github_model("mms-en"));
        assert!(!is_piper_or_github_model("vits-en"));
        assert!(!is_piper_or_github_model("matcha-en"));
    }

    #[test]
    fn test_iso639_3_known_codes() {
        assert_eq!(iso639_3("en-US"), "eng");
        assert_eq!(iso639_3("es-ES"), "spa");
        assert_eq!(iso639_3("fr"), "fra");
        assert_eq!(iso639_3("de-DE"), "deu");
        assert_eq!(iso639_3("zh-CN"), "zho");
    }

    #[test]
    fn test_iso639_3_unknown_returns_input_lowercased() {
        // Unknown codes are returned lowercased (not "unknown") so callers
        // can still distinguish them in voice listings.
        assert_eq!(iso639_3("xx-XX"), "xx-xx");
        assert_eq!(iso639_3("Unknown-Lang"), "unknown-lang");
    }

    #[test]
    fn test_iso639_3_handles_underscore_separator() {
        // Some providers use BCP-47 with underscores; treat both.
        assert_eq!(iso639_3("en_US"), "eng");
        assert_eq!(iso639_3("pt_BR"), "por");
    }

    #[test]
    fn test_write_wav_round_trip_header() {
        // Write a known buffer, read the header back, validate.
        let dir = std::env::temp_dir();
        let path = dir.join("rtw_test_write_wav.wav");
        let samples = vec![0.0_f32, 0.5, -0.5, 1.0, -1.0];
        assert!(write_wav(&path, &samples, 22050));

        let bytes = std::fs::read(&path).expect("wav written");
        assert!(bytes.len() > 44, "WAV must include 44-byte header");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        // PCM format tag = 1, mono channels = 1.
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 1);
        // Sample rate little-endian.
        assert_eq!(
            u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
            22050
        );
        // 16-bit per sample.
        assert_eq!(u16::from_le_bytes([bytes[34], bytes[35]]), 16);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_write_wav_clamps_samples() {
        // Samples outside [-1.0, 1.0] must clamp rather than wrap. The
        // writer scales by 32767 (not 32768) so the clamped min is -32767.
        let dir = std::env::temp_dir();
        let path = dir.join("rtw_test_write_wav_clamp.wav");
        let samples = vec![5.0_f32, -5.0]; // way out of range
        assert!(write_wav(&path, &samples, 16000));

        let bytes = std::fs::read(&path).expect("wav written");
        // PCM data starts at byte 44.
        let first_sample = i16::from_le_bytes([bytes[44], bytes[45]]);
        let second_sample = i16::from_le_bytes([bytes[46], bytes[47]]);
        assert_eq!(first_sample, 32767);
        assert_eq!(second_sample, -32767);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_first_existing_returns_first_match() {
        let dir = std::env::temp_dir();
        let a = dir.join("rtw_first_a.txt");
        let b = dir.join("rtw_first_b.txt");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"y").unwrap();

        let r = first_existing(&dir, &["rtw_first_a.txt", "rtw_first_b.txt"]).unwrap();
        assert_eq!(r.file_name().unwrap().to_str().unwrap(), "rtw_first_a.txt");

        // Order matters — first one wins.
        let r = first_existing(&dir, &["missing.txt", "rtw_first_b.txt"]).unwrap();
        assert_eq!(r.file_name().unwrap().to_str().unwrap(), "rtw_first_b.txt");

        // No matches.
        assert!(first_existing(&dir, &["nope.txt", "alsonope.txt"]).is_none());

        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
    }

    #[test]
    fn test_existing_path_only_when_present() {
        let dir = std::env::temp_dir();
        let p = dir.join("rtw_existing.txt");
        std::fs::write(&p, b"x").unwrap();
        assert_eq!(
            existing_path(&dir, "rtw_existing.txt").as_deref(),
            Some(p.to_str().unwrap())
        );
        assert!(existing_path(&dir, "rtw_missing.txt").is_none());
        let _ = std::fs::remove_file(&p);
    }

    // ===== Model-config builders (one test per model family) =====
    //
    // These exercise the per-type dispatch in speak() without needing a real
    // sherpa-onnx runtime. Each test fakes the on-disk file layout for a
    // model family and verifies the resulting OfflineTts*ModelConfig points
    // at the expected paths.

    use std::fs;

    /// Build a temp directory resembling an extracted Kokoro archive.
    fn fake_kokoro_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("tmp");
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("voices.bin"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        fs::create_dir(d.path().join("espeak-ng-data")).unwrap();
        d
    }

    #[test]
    fn test_build_kokoro_config_points_at_canonical_files() {
        let d = fake_kokoro_dir();
        let cfg = build_kokoro_config(d.path());
        assert_eq!(
            cfg.model.as_deref(),
            Some(d.path().join("model.onnx").to_str().unwrap())
        );
        assert_eq!(
            cfg.voices.as_deref(),
            Some(d.path().join("voices.bin").to_str().unwrap())
        );
        assert_eq!(
            cfg.tokens.as_deref(),
            Some(d.path().join("tokens.txt").to_str().unwrap())
        );
        // data_dir (espeak-ng-data) is never set — deprecated + ignored
        // under sherpa-onnx 2.x, and the no-espeak policy keeps the
        // voicegarden lexicon as the only front-end.
        assert!(cfg.data_dir.is_none());
    }

    #[test]
    fn test_build_kokoro_config_missing_files_are_none() {
        // Voices are optional — their absence must surface as None
        // rather than a path to a nonexistent file.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        // Intentionally no voices.bin or espeak-ng-data/.
        let cfg = build_kokoro_config(d.path());
        assert!(cfg.model.is_some());
        assert!(cfg.tokens.is_some());
        assert!(cfg.voices.is_none());
        assert!(cfg.data_dir.is_none());
    }

    fn fake_matcha_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("acoustic-model.onnx"), b"x").unwrap();
        fs::write(d.path().join("hifigan_v2.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        fs::write(d.path().join("lexicon.txt"), b"x").unwrap();
        d
    }

    #[test]
    fn test_build_matcha_config_finds_acoustic_and_vocoder() {
        let d = fake_matcha_dir();
        let base = tempfile::tempdir().unwrap();
        let cfg = build_matcha_config(d.path(), base.path()).expect("matcha config");
        assert!(cfg
            .acoustic_model
            .as_deref()
            .unwrap()
            .ends_with("acoustic-model.onnx"));
        assert!(cfg.vocoder.as_deref().unwrap().ends_with("hifigan_v2.onnx"));
        assert!(cfg.lexicon.is_some());
        assert!(cfg.tokens.is_some());
        // data_dir (espeak-ng-data) is never set — deprecated + ignored
        // under sherpa-onnx 2.x (pinned for EVERY family)
        assert!(cfg.data_dir.is_none());
    }

    #[test]
    fn test_build_matcha_config_accepts_legacy_acoustic_names() {
        // Matcha archives have shipped several acoustic-model names; the
        // builder must accept any of them in priority order.
        for name in ["model-steps-3.onnx", "model-steps-1000.onnx", "model.onnx"] {
            let d = tempfile::tempdir().unwrap();
            fs::write(d.path().join(name), b"x").unwrap();
            fs::write(d.path().join("hifigan_v2.onnx"), b"x").unwrap();
            fs::write(d.path().join("tokens.txt"), b"x").unwrap();
            let base = tempfile::tempdir().unwrap();
            let cfg = build_matcha_config(d.path(), base.path()).expect("matcha config");
            assert!(cfg.acoustic_model.is_some(), "failed for acoustic {name}");
        }
    }

    #[test]
    fn test_build_matcha_config_vocoder_fallback_to_base_dir() {
        // Co-located vocoder is missing — fall back to a shared one in base.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("acoustic-model.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();

        let base = tempfile::tempdir().unwrap();
        fs::write(base.path().join("vocos-22khz-univ.onnx"), b"x").unwrap();

        let cfg = build_matcha_config(d.path(), base.path()).expect("matcha config");
        assert!(cfg
            .vocoder
            .as_deref()
            .unwrap()
            .ends_with("vocos-22khz-univ.onnx"));
    }

    #[test]
    fn test_build_matcha_config_errors_without_acoustic() {
        let d = tempfile::tempdir().unwrap();
        // Only vocoder + tokens, no acoustic.
        fs::write(d.path().join("hifigan_v2.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        let base = tempfile::tempdir().unwrap();
        assert!(build_matcha_config(d.path(), base.path()).is_err());
    }

    // ===== Supertonic builder / voice parsing tests =====

    /// Build a temp directory resembling the extracted sherpa-onnx Supertonic
    /// int8 bundle: four `<name>.int8.onnx` files + tts.json +
    /// unicode_indexer.bin + voice.bin.
    fn fake_supertonic_int8_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("tmp");
        for name in [
            "duration_predictor.int8.onnx",
            "text_encoder.int8.onnx",
            "vector_estimator.int8.onnx",
            "vocoder.int8.onnx",
        ] {
            fs::write(d.path().join(name), b"x").unwrap();
        }
        fs::write(d.path().join("tts.json"), b"{}").unwrap();
        fs::write(d.path().join("unicode_indexer.bin"), b"x").unwrap();
        fs::write(d.path().join("voice.bin"), b"x").unwrap();
        d
    }

    #[test]
    fn test_build_supertonic_config_resolves_all_int8_files() {
        let d = fake_supertonic_int8_dir();
        let cfg = build_supertonic_config(d.path());
        // All seven fields must resolve — sherpa-onnx rejects the config if
        // any required path is None.
        for (field, val) in [
            ("duration_predictor", cfg.duration_predictor.as_deref()),
            ("text_encoder", cfg.text_encoder.as_deref()),
            ("vector_estimator", cfg.vector_estimator.as_deref()),
            ("vocoder", cfg.vocoder.as_deref()),
        ] {
            assert!(
                val.is_some_and(|p| p.ends_with(&format!("{field}.int8.onnx"))),
                "{field} should resolve to its int8 onnx, got {val:?}"
            );
        }
        assert!(cfg.tts_json.is_some_and(|p| p.ends_with("tts.json")));
        assert!(cfg
            .unicode_indexer
            .is_some_and(|p| p.ends_with("unicode_indexer.bin")));
        assert!(cfg.voice_style.is_some_and(|p| p.ends_with("voice.bin")));
    }

    #[test]
    fn test_build_supertonic_config_falls_back_to_plain_onnx() {
        // When the int8 variants are absent, the builder must pick the plain
        // `<name>.onnx` files (some custom Supertonic layouts ship unquantised).
        let d = tempfile::tempdir().unwrap();
        for name in [
            "duration_predictor.onnx",
            "text_encoder.onnx",
            "vector_estimator.onnx",
            "vocoder.onnx",
        ] {
            fs::write(d.path().join(name), b"x").unwrap();
        }
        let cfg = build_supertonic_config(d.path());
        assert!(cfg
            .duration_predictor
            .as_deref()
            .unwrap()
            .ends_with("duration_predictor.onnx"));
        assert!(cfg.vocoder.as_deref().unwrap().ends_with("vocoder.onnx"));
    }

    #[test]
    fn test_build_supertonic_config_missing_files_are_none() {
        // An empty dir must produce None for every field rather than a path
        // to a nonexistent file (sherpa-onnx's create() handles the error).
        let d = tempfile::tempdir().unwrap();
        let cfg = build_supertonic_config(d.path());
        assert!(cfg.duration_predictor.is_none());
        assert!(cfg.text_encoder.is_none());
        assert!(cfg.vector_estimator.is_none());
        assert!(cfg.vocoder.is_none());
        assert!(cfg.tts_json.is_none());
        assert!(cfg.unicode_indexer.is_none());
        assert!(cfg.voice_style.is_none());
    }

    // ===== Zipvoice / pocket config builders =====

    /// Temp dir resembling the extracted zipvoice distill-int8 archive,
    /// plus a base dir holding the shared vocos vocoder.
    fn fake_zipvoice_dirs() -> (tempfile::TempDir, tempfile::TempDir) {
        let model = tempfile::tempdir().unwrap();
        let base = tempfile::tempdir().unwrap();
        for name in [
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "encoder.onnx",
            "decoder.onnx",
            "tokens.txt",
            "lexicon.txt",
        ] {
            std::fs::write(model.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(model.path().join("espeak-ng-data")).unwrap();
        std::fs::write(base.path().join("vocos_24khz.onnx"), b"x").unwrap();
        (model, base)
    }

    #[test]
    fn test_build_zipvoice_config_prefers_int8_and_shared_vocoder() {
        let (model, base) = fake_zipvoice_dirs();
        let cfg = build_zipvoice_config(model.path(), base.path()).expect("config");
        assert!(cfg
            .encoder
            .as_deref()
            .is_some_and(|p| p.ends_with("encoder.int8.onnx")));
        assert!(cfg
            .decoder
            .as_deref()
            .is_some_and(|p| p.ends_with("decoder.int8.onnx")));
        assert!(cfg
            .vocoder
            .as_deref()
            .is_some_and(|p| p.starts_with(base.path().to_str().unwrap())));
        assert!(cfg
            .tokens
            .as_deref()
            .is_some_and(|p| p.ends_with("tokens.txt")));
        assert!(cfg
            .lexicon
            .as_deref()
            .is_some_and(|p| p.ends_with("lexicon.txt")));
        // data_dir (espeak-ng-data) never set — see the kokoro test.
        assert!(cfg.data_dir.is_none());
    }

    #[test]
    fn test_build_zipvoice_config_falls_back_to_plain_onnx() {
        // Unquantised archive (fp32 build): plain encoder/decoder must win.
        let (model, base) = fake_zipvoice_dirs();
        std::fs::remove_file(model.path().join("encoder.int8.onnx")).unwrap();
        std::fs::remove_file(model.path().join("decoder.int8.onnx")).unwrap();
        let cfg = build_zipvoice_config(model.path(), base.path()).expect("config");
        assert!(cfg
            .encoder
            .as_deref()
            .is_some_and(|p| p.ends_with("encoder.onnx")));
        assert!(cfg
            .decoder
            .as_deref()
            .is_some_and(|p| p.ends_with("decoder.onnx")));
    }

    #[test]
    fn test_build_zipvoice_config_missing_vocoder_errors_with_url() {
        // The vocos vocoder is never bundled — a clear error beats a
        // sherpa-onnx create() failure deep in the C++ runtime.
        let (model, base) = fake_zipvoice_dirs();
        std::fs::remove_file(base.path().join("vocos_24khz.onnx")).unwrap();
        let err = build_zipvoice_config(model.path(), base.path()).unwrap_err();
        assert!(err.0.contains("vocos_24khz.onnx"));
        assert!(err.0.contains("vocoder-models"));
    }

    /// Temp dir resembling the pocket-tts int8 archive: only decoder,
    /// lm_flow, and lm_main are quantised; encoder + text_conditioner are
    /// plain .onnx even in the int8 build.
    fn fake_pocket_int8_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for name in [
            "lm_flow.int8.onnx",
            "lm_main.int8.onnx",
            "encoder.onnx",
            "decoder.int8.onnx",
            "text_conditioner.onnx",
            "vocab.json",
            "token_scores.json",
        ] {
            std::fs::write(d.path().join(name), b"x").unwrap();
        }
        d
    }

    #[test]
    fn test_build_pocket_config_int8_layout() {
        let d = fake_pocket_int8_dir();
        let cfg = build_pocket_config(d.path());
        assert!(cfg
            .lm_flow
            .as_deref()
            .is_some_and(|p| p.ends_with("lm_flow.int8.onnx")));
        assert!(cfg
            .lm_main
            .as_deref()
            .is_some_and(|p| p.ends_with("lm_main.int8.onnx")));
        assert!(cfg
            .decoder
            .as_deref()
            .is_some_and(|p| p.ends_with("decoder.int8.onnx")));
        // Never quantised upstream — the plain files must be picked.
        assert!(cfg
            .encoder
            .as_deref()
            .is_some_and(|p| p.ends_with("encoder.onnx") && !p.contains("int8")));
        assert!(cfg
            .text_conditioner
            .as_deref()
            .is_some_and(|p| p.ends_with("text_conditioner.onnx")));
        assert!(cfg
            .vocab_json
            .as_deref()
            .is_some_and(|p| p.ends_with("vocab.json")));
        assert!(cfg
            .token_scores_json
            .as_deref()
            .is_some_and(|p| p.ends_with("token_scores.json")));
    }

    #[test]
    fn test_build_pocket_config_fp32_layout() {
        let d = tempfile::tempdir().unwrap();
        for name in [
            "lm_flow.onnx",
            "lm_main.onnx",
            "encoder.onnx",
            "decoder.onnx",
            "text_conditioner.onnx",
        ] {
            std::fs::write(d.path().join(name), b"x").unwrap();
        }
        let cfg = build_pocket_config(d.path());
        assert!(cfg
            .lm_flow
            .as_deref()
            .is_some_and(|p| p.ends_with("lm_flow.onnx")));
        assert!(cfg
            .decoder
            .as_deref()
            .is_some_and(|p| p.ends_with("decoder.onnx")));
    }

    // ===== Reference-audio / wav reader =====

    #[test]
    fn test_read_wav_mono_16bit_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ref.wav");
        let samples = vec![0.0_f32, 0.25, -0.25, 0.5, -0.5];
        write_wav(&p, &samples, 24000);
        let (read, rate) = read_wav_mono_16bit(&p).expect("reads back");
        assert_eq!(rate, 24000);
        assert_eq!(read.len(), samples.len());
        for (a, b) in read.iter().zip(samples.iter()) {
            assert!((a - b).abs() < 0.001, "sample drifted: {a} vs {b}");
        }
    }

    #[test]
    fn test_read_wav_rejects_non_pcm16() {
        // Hand-roll a fmt chunk claiming 32-bit float (format 3).
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&36u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&24000u32.to_le_bytes());
        bytes.extend_from_slice(&48000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes()); // 32-bit
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f32.wav");
        std::fs::write(&p, bytes).unwrap();
        let err = read_wav_mono_16bit(&p).unwrap_err();
        assert!(err.0.contains("16-bit PCM"));
    }

    #[test]
    fn test_bundled_reference_wav_prefers_test_wavs_sorted() {
        let d = tempfile::tempdir().unwrap();
        assert!(bundled_reference_wav(d.path()).is_none());
        std::fs::create_dir(d.path().join("test_wavs")).unwrap();
        std::fs::write(d.path().join("test_wavs/b.wav"), b"x").unwrap();
        std::fs::write(d.path().join("test_wavs/a.wav"), b"x").unwrap();
        std::fs::write(d.path().join("loose.wav"), b"x").unwrap();
        let wav = bundled_reference_wav(d.path()).expect("found");
        // Sorted order: a.wav before b.wav, and test_wavs/ wins over loose.
        assert!(wav.ends_with("test_wavs/a.wav"));
    }

    #[test]
    fn test_resolve_reference_text_bundled_transcript_and_overrides() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("test_wavs")).unwrap();
        std::fs::write(d.path().join("test_wavs/leijun-1.wav"), b"x").unwrap();

        // Known bundled wav → known transcript, no credentials needed.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"zipvoice-zh_en-emilia-distill-int8"}"#);
        let text = engine.resolve_reference_text(d.path()).expect("transcript");
        assert!(text.contains("武汉大学"));

        // User transcript wins.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"x","referenceText":"custom words"}"#);
        assert_eq!(
            engine.resolve_reference_text(d.path()).expect("override"),
            "custom words"
        );

        // Unknown wav + no override → actionable error.
        std::fs::write(d.path().join("test_wavs/mystery.wav"), b"x").unwrap();
        std::fs::remove_file(d.path().join("test_wavs/leijun-1.wav")).unwrap();
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"x"}"#);
        let err = engine.resolve_reference_text(d.path()).unwrap_err();
        assert!(err.0.contains("referenceText"));
    }

    #[test]
    fn test_parse_supertonic_voice_sid_lang_form() {
        assert_eq!(parse_supertonic_voice(Some("6:ja")), (6, "ja".to_string()));
        assert_eq!(parse_supertonic_voice(Some("0:en")), (0, "en".to_string()));
        assert_eq!(parse_supertonic_voice(Some("9:ko")), (9, "ko".to_string()));
    }

    #[test]
    fn test_parse_supertonic_voice_bare_integer_defaults_en() {
        // Backwards compatibility: a plain speaker id picks the default lang.
        assert_eq!(parse_supertonic_voice(Some("6")), (6, "en".to_string()));
        assert_eq!(parse_supertonic_voice(Some("0")), (0, "en".to_string()));
    }

    #[test]
    fn test_parse_supertonic_voice_none_and_empty() {
        assert_eq!(parse_supertonic_voice(None), (0, "en".to_string()));
        assert_eq!(parse_supertonic_voice(Some("")), (0, "en".to_string()));
    }

    #[test]
    fn test_parse_supertonic_voice_empty_lang_after_colon() {
        // "6:" → sid 6, empty lang defaults to "en" rather than forwarding an
        // empty string that sherpa-onnx would reject.
        assert_eq!(parse_supertonic_voice(Some("6:")), (6, "en".to_string()));
    }

    #[test]
    fn test_parse_supertonic_voice_non_numeric_sid_falls_back_to_zero() {
        // A malformed sid must not panic — fall back to 0.
        assert_eq!(
            parse_supertonic_voice(Some("abc:ja")),
            (0, "ja".to_string())
        );
    }

    #[test]
    fn test_supertonic_voices_one_per_speaker_language_pair() {
        // 2 speakers × 3 languages = 6 voices, ids encoded as "sid:lang".
        let info = SherpaModelInfo {
            id: "test".into(),
            model_type: "supertonic".into(),
            engines: "sherpa-onnx".into(),
            name: "test".into(),
            language: vec![
                SherpaLanguage {
                    lang_code: "en".into(),
                    language_name: "English".into(),
                    country: String::new(),
                },
                SherpaLanguage {
                    lang_code: "ja".into(),
                    language_name: "Japanese".into(),
                    country: String::new(),
                },
                SherpaLanguage {
                    lang_code: "ko".into(),
                    language_name: "Korean".into(),
                    country: String::new(),
                },
            ],
            sample_rate: 24000,
            num_speakers: 2,
            quality: String::new(),
            url: String::new(),
            compression: false,
            filesize_mb: 0.0,
            license: String::new(),
            license_url: String::new(),
            voice_names: std::collections::BTreeMap::default(),
            g2p_bundle: None,
        };
        let voices = supertonic_voices(&info);
        assert_eq!(voices.len(), 6);
        // Each combination is present, and ids round-trip back to (sid, lang).
        let ids: Vec<&str> = voices.iter().map(|v| v.id.as_str()).collect();
        assert!(ids.contains(&"0:en"));
        assert!(ids.contains(&"1:ko"));
        assert!(ids.contains(&"0:ja"));
        // Voice carries the matching language code.
        let ja_voice = voices
            .iter()
            .find(|v| v.id == "1:ja")
            .expect("1:ja voice exists");
        assert_eq!(ja_voice.language_codes[0].bcp47, "ja");
        assert_eq!(ja_voice.provider, "sherpaonnx");
    }

    #[test]
    fn test_engine_get_voices_supertonic_enumerates_speakers_times_languages() {
        // Integration: the real registry entry must produce 10 speakers ×
        // 31 languages = 310 voices. This also verifies the JSON parses and
        // model_type "supertonic" routes through the expansion branch.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"supertonic-3-multilingual"}"#);
        if !engine.models.contains_key("supertonic-3-multilingual") {
            eprintln!(
                "skipping: 'supertonic-3-multilingual' missing from registry; \
                 check src/models.json"
            );
            return;
        }
        let voices = engine.get_voices().expect("voices");
        assert_eq!(voices.len(), 10 * 31);
        // Spot-check a known pair and the id encoding.
        assert!(voices.iter().any(|v| v.id == "6:ja"));
        // Every voice carries the sherpaonnx provider tag.
        assert!(voices.iter().all(|v| v.provider == "sherpaonnx"));
    }

    #[test]
    fn test_engine_num_steps_default_and_valid_override() {
        // No numSteps → default 8.
        assert_eq!(SherpaOnnxEngine::new("{}").num_steps, 8);
        // Valid in-range value passes through.
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"10"}"#).num_steps, 10);
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"5"}"#).num_steps, 5);
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"12"}"#).num_steps, 12);
    }

    /// #235: proportional rate is opt-in (`rateMode: proportional`).
    #[test]
    fn test_engine_rate_mode_flag() {
        assert!(!SherpaOnnxEngine::new("{}").proportional_rate);
        assert!(!SherpaOnnxEngine::new(r#"{"rateMode":"native"}"#).proportional_rate);
        assert!(SherpaOnnxEngine::new(r#"{"rateMode":"proportional"}"#).proportional_rate);
        assert!(SherpaOnnxEngine::new(r#"{"rateMode":"Proportional"}"#).proportional_rate);
    }

    /// #244: processing follows the rate the model reports, whatever the
    /// catalogue says; only a model that reports nothing falls back.
    #[test]
    fn test_rate_or_catalogue_follows_the_model() {
        assert_eq!(rate_or_catalogue(22_050, 16_000), 22_050);
        assert_eq!(rate_or_catalogue(44_100, 16_000), 44_100);
        assert_eq!(rate_or_catalogue(16_000, 22_050), 16_000);
        assert_eq!(rate_or_catalogue(0, 16_000), 16_000);
        assert_eq!(rate_or_catalogue(-1, 24_000), 24_000);
        assert_eq!(rate_or_catalogue(0, 0), 1);
    }

    /// #244: `loaded_sample_rate()` is the catalogue value until the model
    /// is loaded, then the loaded instance's own rate — the same number
    /// `synthesize` returns and WAVs are written at.
    #[test]
    fn test_loaded_sample_rate_prefers_the_loaded_instance() {
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"coqui-en-ljspeech"}"#);
        assert_eq!(
            engine.loaded_sample_rate(),
            22_050,
            "catalogue before loading"
        );
        // the instance wins where it disagrees with the catalogue
        engine
            .runtime_sample_rate
            .store(44_100, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(engine.loaded_sample_rate(), 44_100);
        // an unknown model id has neither source
        assert_eq!(SherpaOnnxEngine::new("{}").loaded_sample_rate(), 0);
        assert_eq!(
            SherpaOnnxEngine::new(r#"{"modelId":"no-such-model"}"#).loaded_sample_rate(),
            0
        );
    }

    /// #244: with a catalogue that disagrees with the model — the state the
    /// registry was in until sherpa-onnx-models 1.5.10 — the rate the engine
    /// reports (`loaded_sample_rate()`) and writes (the WAV header) is
    /// still the model's. Live: needs the Matcha LJSpeech model on disk, so
    /// `cargo test --no-default-features --features sherpaonnx --lib -- --ignored rate_follows_the_model`.
    #[test]
    #[ignore = "live: needs icefall-en-ljspeech (and hifigan_v2.onnx) on disk"]
    fn rate_follows_the_model_not_the_catalogue() {
        use crate::engine::TtsEngine;
        let mut engine = SherpaOnnxEngine::new(r#"{"modelId":"icefall-en-ljspeech"}"#);
        let model_dir = engine.model_dir.join(&engine.loaded_model_id);
        if !model_dir.is_dir() {
            eprintln!("skipping: {} is not installed", model_dir.display());
            return;
        }
        // the registry through 1.5.9 said 16 kHz for this 22.05 kHz voice
        if let Some(m) = engine.models.get_mut(&engine.loaded_model_id) {
            m.sample_rate = 16_000;
        }
        assert_eq!(
            engine.loaded_sample_rate(),
            16_000,
            "before loading only the catalogue is known"
        );
        let wav = engine
            .synth_to_wav("Sample rate check.", None, 1.0, 1.0, 1.0)
            .expect("synth_to_wav");
        // the header `pcm16_mono_to_wav` writes: rate at byte 24
        let rate = u32::from_le_bytes(wav[24..28].try_into().expect("four bytes"));
        assert_eq!(rate, 22_050, "the WAV carries the model's rate");
        assert_eq!(engine.loaded_sample_rate(), 22_050);
    }

    /// #235: with the fitted fraction `a` the plan sends the speed the
    /// model needs and stretches only what its rate-invariant share
    /// leaves over, so the delivered duration lands on `D(1)/rate`.
    #[test]
    fn proportional_plan_targets_one_over_rate() {
        // Model predicts D(s)/D(1) = a/s + 1 - a at the planned speed;
        // with the planned stretch the delivered ratio is 1/rate.
        for (rate, a) in [
            (0.5f32, 0.62),
            (0.75, 0.62),
            (1.5, 0.62),
            (2.0, 0.62),
            (2.5, 0.62),
            (3.0, 0.62),
            (1.5, 0.9),
        ] {
            let (speed, stretch) = proportional_plan(rate, a);
            assert!((0.3..=2.5).contains(&speed), "speed {speed}");
            let g = a / speed + (1.0 - a);
            assert!(
                (g * stretch * rate - 1.0).abs() < 1e-3,
                "rate {rate} a {a}: g {g} stretch {stretch}"
            );
        }
        // Already proportional: no change at all.
        assert_eq!(proportional_plan(2.0, 1.0), (2.0, 1.0));
        let (speed, stretch) = proportional_plan(0.5, 0.99);
        assert!((speed - 0.5).abs() < 0.01 && (stretch - 1.0).abs() < 1e-3);
        // Within 15 % of unity: the stretch alone, speed untouched.
        assert_eq!(proportional_plan(1.0, 0.62), (1.0, 1.0));
        assert_eq!(proportional_plan(1.1, 0.62), (1.0, 1.0 / 1.1));
        // The speed is capped (past 2.5 the stretch does the work).
        assert_eq!(proportional_plan(4.0, 0.62).0, 2.5);
    }

    /// #235: the fit over piper-amy's measured ratios recovers the
    /// scaling fraction (≈0.62) with a small residual.
    #[test]
    fn fit_scaling_fraction_recovers_the_model_fraction() {
        let base = 106_028.0f32;
        let points: Vec<ScalingPoint> = [
            (0.33f32, 236_756.0f32),
            (0.5, 172_463.0),
            (0.75, 126_062.0),
            (1.5, 81_110.0),
            (2.0, 69_164.0),
            (3.0, 59_948.0),
        ]
        .into_iter()
        .map(|(speed, bytes)| ScalingPoint {
            speed,
            ratio: bytes / base,
        })
        .collect();
        let (a, rms) = fit_scaling_fraction(&points);
        assert!((a - 0.62).abs() < 0.05, "a {a}");
        assert!(rms < 0.05, "rms {rms}");
        // A proportional model fits to the rail.
        let proportional: Vec<ScalingPoint> = [0.5f32, 2.0, 3.0]
            .into_iter()
            .map(|speed| ScalingPoint {
                speed,
                ratio: 1.0 / speed,
            })
            .collect();
        let (a, rms) = fit_scaling_fraction(&proportional);
        // The prior pulls the fit a hair below 1.0 (it is shrunk toward
        // 0.7); the plan still lands on the target through the stretch.
        assert!((1.0 - a).abs() < 0.05 && rms < 0.06, "a {a} rms {rms}");
        let (speed, stretch) = proportional_plan(2.0, a);
        let g = a / speed + (1.0 - a);
        assert!((g * stretch * 2.0 - 1.0).abs() < 1e-3);
        // No points, or one uninformative point near unity: the prior.
        assert_eq!(fit_scaling_fraction(&[]), (0.7, 0.0));
        let (a, _) = fit_scaling_fraction(&[ScalingPoint {
            speed: 1.07,
            ratio: 0.98,
        }]);
        assert!(
            (a - 0.7).abs() < 0.05,
            "a near-unity point moves nothing: {a}"
        );
        // One inconsistent point among good ones is dropped.
        let mut with_outlier = proportional.clone();
        with_outlier.push(ScalingPoint {
            speed: 0.75,
            ratio: 0.99,
        });
        let (a, rms) = fit_scaling_fraction(&with_outlier);
        assert!((1.0 - a).abs() < 0.05 && rms < 0.06, "a {a} rms {rms}");
        // Invalid points are ignored rather than poisoning the fit.
        let (a, _) = fit_scaling_fraction(&[
            ScalingPoint {
                speed: f32::NAN,
                ratio: 3.0,
            },
            ScalingPoint {
                speed: 0.0,
                ratio: 3.0,
            },
            ScalingPoint {
                speed: 2.0,
                ratio: 0.68,
            },
        ]);
        assert!((a - 0.63).abs() < 0.06, "a {a}");
    }

    #[test]
    fn usable_point_rejects_short_noisy_and_out_of_range_points() {
        assert!(usable_point(2.0, 0.68, 30_000));
        assert!(
            !usable_point(1.07, 1.3, 30_000),
            "near unity: uninformative"
        );
        assert!(!usable_point(1.5, 1.2, 30_000), "faster cannot be longer");
        assert!(!usable_point(0.5, 0.8, 30_000), "slower cannot be shorter");
        assert!(!usable_point(2.0, 0.68, 500), "too short");
        assert!(!usable_point(0.0, 1.9, 30_000));
        assert!(!usable_point(2.0, f32::NAN, 30_000));
        assert!(!usable_point(9.0, 5.0, 30_000), "speed out of range");
        assert!(!usable_point(2.0, 50.0, 30_000), "ratio out of range");
    }

    /// #235: reported times keep the divide-by-rate contract under a
    /// stretch (a stretch of 0.5 means real time is half the native).
    #[test]
    fn reported_time_scale_accounts_for_the_stretch() {
        assert_eq!(reported_time_scale(2.0, 1.0), 0.5);
        assert_eq!(
            reported_time_scale(2.0, 1.01),
            0.5,
            "a skipped stretch is unity"
        );
        assert!((reported_time_scale(2.0, 0.5) - 1.0).abs() < 1e-6);
        assert!((reported_time_scale(0.5, 2.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn apply_stretch_halves_and_doubles_and_skips_unity() {
        let sr = 22_050u32;
        let n = sr as usize;
        let mut samples: Vec<f32> = (0..n)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 200.0 * i as f32 / sr as f32;
                phase.sin()
            })
            .collect();
        // Half a second of speech, half a second of pause — a sentence
        // batch's usual shape.
        samples.extend_from_slice(&vec![0.0f32; n]);
        let input_len = samples.len();
        assert_eq!(apply_stretch(samples.clone(), 1.0, sr), samples);
        assert_eq!(apply_stretch(samples.clone(), 1.01, sr), samples);
        // The overrun is the stretch's final frame over the pause, so
        // the result is fitted to exactly native × factor (reported
        // times cannot drift across batches).
        let short = apply_stretch(samples.clone(), 0.5, sr);
        assert_eq!(short.len(), input_len / 2);
        let long = apply_stretch(samples, 2.0, sr);
        assert_eq!(long.len(), input_len * 2);
        // A signal that ends in speech is never cut to make the length:
        // a blip shorter than the stretch's floor comes back unstretched
        // and stays whole...
        let loud = vec![0.25f32; 100];
        assert_eq!(apply_stretch(loud.clone(), 0.5, sr), loud);
        // ...while one that ends in silence is trimmed to the target.
        let mut blip = vec![0.25f32; 50];
        blip.extend_from_slice(&[0.0f32; 50]);
        let fitted = apply_stretch(blip, 0.5, sr);
        assert_eq!(fitted.len(), 50);
        assert!(
            fitted[..30].iter().all(|v| (*v - 0.25).abs() < 1e-6),
            "the signal part is kept: {fitted:?}"
        );
    }

    #[test]
    fn a_generation_move_cancels_even_with_the_flag_cleared() {
        assert!(
            is_cancelled(false, 4, Some(3)),
            "a stop after the request started: cancelled with the flag cleared"
        );
        assert!(
            !is_cancelled(true, 4, Some(4)),
            "a request started after the stop is not silenced by its stale flag"
        );
        assert!(
            is_cancelled(true, 4, None),
            "legacy helpers: the flag alone"
        );
    }

    /// Loop review: three points that disagree are not a calibration,
    /// however plausible each looks alone.
    #[test]
    fn a_bad_cold_calibration_is_not_adopted() {
        let points = [
            ScalingPoint {
                speed: 0.5,
                ratio: 3.0,
            },
            ScalingPoint {
                speed: 1.5,
                ratio: 0.7933,
            },
            ScalingPoint {
                speed: 2.5,
                ratio: 0.628,
            },
        ];
        assert!(points
            .iter()
            .all(|p| usable_point(p.speed, p.ratio, 30_000)));
        assert!(!calibration_is_reliable(&points));
        // Silence everywhere reads as "no change with speed" and fit
        // nicely — it is caught by the signal check instead (peak
        // below MIN_CALIBRATION_PEAK never becomes a point).
        let good = [
            ScalingPoint {
                speed: 0.5,
                ratio: 1.618,
            },
            ScalingPoint {
                speed: 1.5,
                ratio: 0.812,
            },
            ScalingPoint {
                speed: 2.5,
                ratio: 0.613,
            },
        ];
        assert!(calibration_is_reliable(&good));
        assert!(!calibration_is_reliable(&[]));
    }

    #[test]
    fn calibration_targets_cover_missing_then_far_and_skip_uninformative() {
        let p = |speed, ratio| ScalingPoint { speed, ratio };
        let none = |_: f32| false;
        assert_eq!(
            calibration_targets(&[], 2.0, none),
            vec![0.5, 1.5, 2.5],
            "cold: the standard spread"
        );
        let full = [p(0.5, 1.6), p(1.5, 0.8), p(2.5, 0.62)];
        assert_eq!(
            calibration_targets(&full, 0.33, none),
            vec![0.33],
            "an informative speed far from every point"
        );
        assert!(
            calibration_targets(&full, 1.1, none).is_empty(),
            "near unity says nothing about a"
        );
        assert!(
            calibration_targets(&full, 0.55, none).is_empty(),
            "close to a measured point"
        );
        // A standard speed that never succeeds must not shadow the
        // far-speed measurement forever.
        let two = [p(0.5, 1.6), p(1.5, 0.8)];
        assert_eq!(calibration_targets(&two, 0.33, none), vec![2.5]);
        assert_eq!(
            calibration_targets(&two, 0.33, |s| (s - 2.5).abs() < f32::EPSILON),
            vec![0.33],
            "2.5 exhausted: the far speed is measured instead"
        );
        assert!(
            calibration_targets(&full, 0.33, |_| true).is_empty(),
            "everything exhausted: nothing more is measured"
        );
    }

    #[test]
    fn calibration_attempts_are_bounded_per_speed() {
        let mut attempts = CalibrationAttempts::default();
        assert!(!attempts.exhausted(1.5));
        attempts.record(1.5);
        assert!(!attempts.exhausted(1.5));
        attempts.record(1.5);
        assert!(attempts.exhausted(1.5), "two tries, then no more");
        assert!(!attempts.exhausted(2.5), "other speeds are separate");
    }

    /// #239: the zero-shot seed defaults to 42 (stable clones) and the
    /// credential overrides it; -1 restores per-call sampling.
    #[test]
    fn test_engine_seed_default_and_override() {
        assert_eq!(SherpaOnnxEngine::new("{}").seed, 42);
        assert_eq!(SherpaOnnxEngine::new(r#"{"seed":"7"}"#).seed, 7);
        assert_eq!(SherpaOnnxEngine::new(r#"{"seed":7}"#).seed, 7);
        assert_eq!(SherpaOnnxEngine::new(r#"{"seed":"-1"}"#).seed, -1);
        // Unparseable keeps the default.
        assert_eq!(SherpaOnnxEngine::new(r#"{"seed":"random"}"#).seed, 42);
    }

    #[test]
    fn test_engine_num_steps_out_of_range_clamps_to_default() {
        // Below 5 and above 12 are outside Supertonic's supported range.
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"3"}"#).num_steps, 8);
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"20"}"#).num_steps, 8);
    }

    #[test]
    fn test_engine_num_steps_non_numeric_keeps_default() {
        assert_eq!(SherpaOnnxEngine::new(r#"{"numSteps":"fast"}"#).num_steps, 8);
    }

    fn fake_piper_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        // Piper archives use a domain-specific .onnx name rather than model.onnx.
        fs::write(d.path().join("en_US-amy-low.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        fs::create_dir(d.path().join("espeak-ng-data")).unwrap();
        d
    }

    #[test]
    fn test_build_vits_config_piper_no_deprecated_data_dir() {
        let d = fake_piper_dir();
        let cfg = build_vits_config(d.path(), true, false, None);
        // The model is found by scanning for the first non-vocoder .onnx.
        assert!(cfg
            .model
            .as_deref()
            .unwrap()
            .ends_with("en_US-amy-low.onnx"));
        assert!(
            cfg.data_dir.is_none(),
            "data_dir is deprecated and ignored by sherpa-onnx 2.x — passing \
             it only prints a WARNING on every model load"
        );
        assert!(
            cfg.dict_dir.is_none(),
            "Piper must NOT set dict_dir (jieba would warn)"
        );
    }

    #[test]
    fn test_build_vits_config_chinese_uses_dict_dir() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        // Chinese models ship a dict/ directory for jieba segmentation.
        let dict_dir = d.path().join("dict");
        fs::create_dir(&dict_dir).unwrap();

        let cfg = build_vits_config(d.path(), false, true, None);
        assert_eq!(
            cfg.dict_dir.as_deref(),
            Some(dict_dir.to_str().unwrap()),
            "Chinese models must point dict_dir at bundled dict/"
        );
    }

    #[test]
    fn test_build_vits_config_mms_with_lexicon_no_dict() {
        // MMS-style: lexicon.txt present, no dict/, no espeak-ng-data.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        fs::write(d.path().join("lexicon.txt"), b"x").unwrap();

        let cfg = build_vits_config(d.path(), false, false, None);
        assert!(cfg.lexicon.is_some());
        assert!(
            cfg.dict_dir.is_none(),
            "dict_dir must not be set when lexicon.txt is present"
        );
    }

    #[test]
    fn test_build_vits_config_mms_without_lexicon_uses_dict_fallback() {
        // MMS without lexicon.txt → fall back to dict/ if present.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        fs::create_dir(d.path().join("dict")).unwrap();

        let cfg = build_vits_config(d.path(), false, false, None);
        assert!(cfg.dict_dir.is_some());
    }

    #[test]
    fn test_find_primary_model_onnx_prefers_canonical_name() {
        let d = tempfile::tempdir().unwrap();
        // Both model.onnx and a stray .onnx present — canonical wins.
        fs::write(d.path().join("model.onnx"), b"x").unwrap();
        fs::write(d.path().join("vits-en-foo.onnx"), b"x").unwrap();
        let r = find_primary_model_onnx(d.path()).expect("found");
        assert!(r.to_str().unwrap().ends_with("model.onnx"));
    }

    #[test]
    fn test_find_primary_model_onnx_skips_vocoders_and_acoustic_steps() {
        let d = tempfile::tempdir().unwrap();
        // Only vocoder/acoustic-steps files — none should match.
        fs::write(d.path().join("model-steps-3.onnx"), b"x").unwrap();
        fs::write(d.path().join("vocos-22khz-univ.onnx"), b"x").unwrap();
        fs::write(d.path().join("hifigan_v2.onnx"), b"x").unwrap();
        fs::write(d.path().join("vocoder.onnx"), b"x").unwrap();
        assert!(find_primary_model_onnx(d.path()).is_none());
    }

    #[test]
    fn test_find_primary_model_onnx_picks_first_unmatched() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("en_US-amy-low.onnx"), b"x").unwrap();
        let r = find_primary_model_onnx(d.path()).expect("found");
        assert!(r.to_str().unwrap().ends_with("en_US-amy-low.onnx"));
    }

    #[test]
    fn test_resolve_model_scan_dir_uses_top_when_files_present() {
        // If the top dir has tokens.txt or any .onnx, return it as-is.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("tokens.txt"), b"x").unwrap();
        let r = resolve_model_scan_dir(d.path());
        assert_eq!(r, d.path());
    }

    #[test]
    fn test_resolve_model_scan_dir_descends_into_single_subdir() {
        // GitHub archives often extract to <name>/<name>/. If the outer dir
        // is empty except for a single subdir with the actual model, descend.
        let d = tempfile::tempdir().unwrap();
        let inner = d.path().join("vits-piper-en_US-amy-low");
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join("model.onnx"), b"x").unwrap();

        let r = resolve_model_scan_dir(d.path());
        assert!(r.ends_with("vits-piper-en_US-amy-low"));
    }

    #[test]
    fn test_resolve_model_scan_dir_no_descent_when_multiple_subdirs() {
        // Ambiguous layout — don't guess, return the original.
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("a")).unwrap();
        fs::create_dir(d.path().join("b")).unwrap();
        let r = resolve_model_scan_dir(d.path());
        assert_eq!(r, d.path());
    }

    #[test]
    fn test_find_file_locates_named_child() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("foo.txt"), b"x").unwrap();
        let r = find_file(d.path(), "foo.txt").expect("found");
        assert!(r.to_str().unwrap().ends_with("foo.txt"));
        assert!(find_file(d.path(), "missing.txt").is_none());
    }

    // ===== SherpaOnnxEngine public-API tests (no model download) =====
    //
    // Construct engines with various modelId values and verify registry
    // lookup, voice enumeration, and graceful failure paths. None of these
    // need an actual model on disk because they exit before generate().

    #[test]
    fn test_engine_construction_with_model_id_does_not_load_yet() {
        // Setting a modelId is lazy — actual load happens on speak(). So
        // construction must succeed even when the model isn't downloaded.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"piper-en_US-amy-low"}"#);
        assert_eq!(engine.loaded_model_id, "piper-en_US-amy-low");
    }

    #[test]
    fn test_engine_get_voices_without_model_id_is_empty() {
        // No modelId configured → zero voices, not a phantom "Speaker 0"
        // that a UI would happily list and then fail to speak with
        // (mirrors the speak() guard; found by the Dasher-GTK
        // v1.11.0 integration).
        let engine = SherpaOnnxEngine::new("{}");
        assert!(engine.get_voices().expect("voices").is_empty());
    }

    #[test]
    fn test_engine_construction_accepts_numeric_credential_values() {
        // JSON numbers must be coerced to strings, not silently dropped
        // (a strict HashMap<String, String> parse rejects the whole object).
        let engine = SherpaOnnxEngine::new(
            r#"{"modelId":"piper-en_US-amy-low","numThreads":4,"numSteps":10}"#,
        );
        assert_eq!(engine.loaded_model_id, "piper-en_US-amy-low");
        assert_eq!(engine.num_threads, 4);
        assert_eq!(engine.num_steps, 10);
    }

    #[test]
    fn test_engine_speak_without_model_id_errors_clearly() {
        let engine = SherpaOnnxEngine::new("");
        let err = engine
            .speak("hi", None, 1.0, 1.0, 1.0, None, None, None)
            .unwrap_err();
        assert!(
            err.to_string().contains("modelId"),
            "missing-model error should mention modelId: {err}"
        );
    }

    #[test]
    fn test_registry_crate_supplies_the_models() {
        // The registry now ships as the sherpa-onnx-models crate; the old
        // parse_model JSON path is gone. What used to be per-field parse
        // tests is now: registry is large, typed, and defaults sane.
        let models = load_models();
        assert!(models.len() > 1700, "registry shrank: {}", models.len());
        // engines matches the family rule: upstream graphs are
        // sherpa-onnx-drivable; AACTools artifacts may list floravox /
        // rust-tts-wrapper (or a combination) instead; the GGUF engine
        // rows (Phase 2) name their own engine
        for m in models.values() {
            assert!(!m.engines.is_empty(), "{} has no engines value", m.id);
            assert!(
                m.engines.split(',').any(|e| e.trim() == "sherpa-onnx")
                    || m.engines.contains("floravox")
                    || m.engines.contains("rust-tts-wrapper")
                    || m.engines.contains("omnivoice-local"),
                "{} has an unknown engines value: {}",
                m.id,
                m.engines
            );
        }
        // a known MMS entry (no explicit model_type in raw data) parses
        // with the vits-family default
        let mms = models
            .values()
            .find(|m| m.id.starts_with("mms_"))
            .expect("MMS entries present");
        assert_eq!(mms.engines, "sherpa-onnx");
    }

    #[test]
    fn test_engine_speak_with_unknown_model_id_errors_with_count() {
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"not-a-real-model"}"#);
        let err = engine
            .speak("hi", None, 1.0, 1.0, 1.0, None, None, None)
            .unwrap_err();
        // Error message should hint at how many models ARE available so the
        // caller can pick a valid one.
        assert!(err.to_string().contains("not found in registry"));
        assert!(err.to_string().contains("models available"));
    }

    #[test]
    fn test_engine_get_voices_multi_speaker_enumeration() {
        // Pick a known multi-speaker model from the registry and verify
        // get_voices() enumerates `num_speakers` voice ids without needing
        // the actual model files (it reads from the registry only).
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"coqui-en-vctk"}"#);
        // If this particular id isn't in the registry, skip loudly so the
        // test output shows the skip rather than passing vacuously. A
        // silent `return` here previously masked the test becoming a no-op
        // when the model id was renamed.
        let known = engine.models.contains_key("coqui-en-vctk");
        if !known {
            eprintln!(
                "skipping: 'coqui-en-vctk' is no longer in the registry; \
                 update the model id in this test"
            );
            return;
        }
        let voices = engine.get_voices().expect("voices");
        assert!(
            !voices.is_empty(),
            "expected at least 1 voice for multi-speaker model"
        );
        // All voices must carry the sherpaonnx provider tag.
        assert!(voices.iter().all(|v| v.provider == "sherpaonnx"));
    }

    #[test]
    fn test_engine_get_voices_single_speaker_returns_one() {
        // kokoro-en-v0_19 is actually an 11-speaker model (the registry now
        // carries the real count), so use a genuinely single-speaker voice.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"piper-en_US-amy-low"}"#);
        let voices = engine.get_voices().expect("voices");
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].id, "0");
        assert_eq!(voices[0].name, "Speaker 0");
    }

    #[test]
    fn test_engine_get_voices_for_unloaded_model_id_is_empty() {
        // Unknown modelId: get_voices() must stay total (no panic) but
        // reports zero voices — a UI must not list a "Speaker 0" that
        // speak() would then reject with ModelNotFound.
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"doesnt-matter"}"#);
        let voices = engine.get_voices().expect("voices");
        assert!(voices.is_empty());
    }

    // ===== #160: Kokoro speaker names, BCP-47 tags, genders =====

    /// The sherpa-onnx docs' speaker table for kokoro-en-v0_19 (IDs 0–10).
    const KOKORO_EN_V0_19: [(&str, Gender, &str); 11] = [
        ("af", Gender::Female, "US"),
        ("af_bella", Gender::Female, "US"),
        ("af_nicole", Gender::Female, "US"),
        ("af_sarah", Gender::Female, "US"),
        ("af_sky", Gender::Female, "US"),
        ("am_adam", Gender::Male, "US"),
        ("am_michael", Gender::Male, "US"),
        ("bf_emma", Gender::Female, "GB"),
        ("bf_isabella", Gender::Female, "GB"),
        ("bm_george", Gender::Male, "GB"),
        ("bm_lewis", Gender::Male, "GB"),
    ];

    #[test]
    fn test_kokoro_speaker_traits_follow_the_name_convention() {
        assert_eq!(kokoro_speaker_traits("af"), Some((Gender::Female, "US")));
        assert_eq!(
            kokoro_speaker_traits("af_bella"),
            Some((Gender::Female, "US"))
        );
        assert_eq!(kokoro_speaker_traits("am_adam"), Some((Gender::Male, "US")));
        assert_eq!(
            kokoro_speaker_traits("bf_emma"),
            Some((Gender::Female, "GB"))
        );
        assert_eq!(
            kokoro_speaker_traits("bm_lewis"),
            Some((Gender::Male, "GB"))
        );
        // other Kokoro accents and foreign naming schemes → no traits
        assert_eq!(kokoro_speaker_traits("ef_dora"), None);
        assert_eq!(kokoro_speaker_traits("jf_alpha"), None);
        assert_eq!(kokoro_speaker_traits("zf_xiaoxiao"), None);
        assert_eq!(kokoro_speaker_traits("M1"), None);
        assert_eq!(kokoro_speaker_traits("F5"), None);
        // the prefix must end at `_` or at the name's end
        assert_eq!(kokoro_speaker_traits("afheart"), None);
        assert_eq!(kokoro_speaker_traits("a"), None);
        assert_eq!(kokoro_speaker_traits(""), None);
    }

    /// A registry-shaped Kokoro en pack with the documented voice table.
    fn kokoro_en_info(id: &str, named: bool) -> SherpaModelInfo {
        SherpaModelInfo {
            id: id.to_string(),
            model_type: "kokoro".to_string(),
            engines: "sherpa-onnx".to_string(),
            name: "v0_19".to_string(),
            language: vec![SherpaLanguage {
                lang_code: "en".to_string(),
                language_name: "English".to_string(),
                country: "US".to_string(),
            }],
            sample_rate: 24_000,
            num_speakers: 11,
            quality: String::new(),
            url: String::new(),
            compression: true,
            filesize_mb: 0.0,
            license: "Apache-2.0".to_string(),
            license_url: String::new(),
            voice_names: if named {
                KOKORO_EN_V0_19
                    .iter()
                    .enumerate()
                    .map(|(i, (n, _, _))| (i.to_string(), (*n).to_string()))
                    .collect()
            } else {
                std::collections::BTreeMap::default()
            },
            g2p_bundle: None,
        }
    }

    #[test]
    fn test_voices_for_info_kokoro_named_regional_and_gendered() {
        let voices = voices_for_info(&kokoro_en_info("kokoro-en-v0_19", true));
        assert_eq!(voices.len(), 11);
        for (i, (name, gender, region)) in KOKORO_EN_V0_19.iter().enumerate() {
            let v = &voices[i];
            // the numeric id stays the selection key (speak parses it)
            assert_eq!(v.id, i.to_string());
            assert_eq!(v.name, *name);
            assert_eq!(v.gender, *gender);
            assert_eq!(v.provider, "sherpaonnx");
            let lc = &v.language_codes[0];
            // per-speaker regional tag: American voices en-US, British en-GB
            assert_eq!(lc.bcp47, format!("en-{region}"), "speaker {i}");
            assert_eq!(lc.iso639_3, "eng");
            // the display name is derived from the tag through the one
            // canonical helper (ICU: "American English" / "British English"),
            // not from the registry's bare "English" language_name
            assert_eq!(
                lc.display,
                crate::types::locale_display_name(&lc.bcp47),
                "speaker {i}"
            );
            assert_ne!(
                lc.display, "English",
                "speaker {i}: display must reflect the region"
            );
        }
    }

    #[test]
    fn test_voices_for_info_kokoro_unnamed_falls_back_to_speaker_n_with_valid_tags() {
        // Before the registry carried names for the int8 build: still a
        // valid BCP-47 tag per row — never the display name — and the
        // generic label.
        let voices = voices_for_info(&kokoro_en_info("kokoro-en-int8-v0_19", false));
        assert_eq!(voices.len(), 11);
        for (i, v) in voices.iter().enumerate() {
            assert_eq!(v.id, i.to_string());
            assert_eq!(v.name, format!("Speaker {i}"));
            assert_eq!(v.gender, Gender::Unknown);
            assert_eq!(v.language_codes[0].bcp47, "en-US");
            assert_eq!(v.language_codes[0].iso639_3, "eng");
        }
    }

    #[test]
    fn test_voices_for_info_kokoro_traits_never_leave_the_english_pack() {
        // a non-English Kokoro pack with an `af_*`-style name: the prefix
        // must not re-tag the voice as English
        let mut info = kokoro_en_info("kokoro-zh_en-int8", true);
        info.language = vec![SherpaLanguage {
            lang_code: "zh".to_string(),
            language_name: "Chinese".to_string(),
            country: "CN".to_string(),
        }];
        info.voice_names = [("0".to_string(), "af_bella".to_string())]
            .into_iter()
            .collect();
        let voices = voices_for_info(&info);
        assert_eq!(voices[0].name, "af_bella");
        assert_eq!(voices[0].language_codes[0].bcp47, "zh-CN");
        // the gender from the name convention is still reported
        assert_eq!(voices[0].gender, Gender::Female);
    }

    #[test]
    fn test_voices_for_info_piper_single_speaker_keeps_id_and_gets_regional_tag() {
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"piper-en_US-amy-low"}"#);
        let info = engine
            .models
            .get("piper-en_US-amy-low")
            .expect("in registry");
        let voices = voices_for_info(info);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].id, "0");
        assert_eq!(voices[0].name, "Speaker 0");
        // `en` + country `US` → the regional tag, with the display name
        // derived from the tag rather than from the registry's "English"
        assert_eq!(voices[0].language_codes[0].bcp47, "en-US");
        assert_eq!(voices[0].language_codes[0].iso639_3, "eng");
        assert_eq!(
            voices[0].language_codes[0].display,
            crate::types::locale_display_name("en-US")
        );
        assert_ne!(voices[0].language_codes[0].display, "English");
    }

    #[test]
    fn test_voices_for_info_unresolved_language_has_no_tag_and_keeps_the_name() {
        // The registry's unresolved MMS rows: lang_code "unknown" with a
        // country NAME. No tag can be derived; the display name is the
        // registry's own rather than a compound like "unknown-Azerbaijan".
        let info = SherpaModelInfo {
            id: "mms_azj-script_cyrillic".to_string(),
            model_type: "mms".to_string(),
            engines: "sherpa-onnx".to_string(),
            name: "azj-script_cyrillic".to_string(),
            language: vec![SherpaLanguage {
                lang_code: "unknown".to_string(),
                language_name: "Unknown".to_string(),
                country: "Azerbaijan".to_string(),
            }],
            sample_rate: 16_000,
            num_speakers: 1,
            quality: String::new(),
            url: String::new(),
            compression: false,
            filesize_mb: 0.0,
            license: "CC-BY-NC-4.0".to_string(),
            license_url: String::new(),
            voice_names: std::collections::BTreeMap::default(),
            g2p_bundle: None,
        };
        let voices = voices_for_info(&info);
        assert_eq!(voices[0].language_codes[0].bcp47, "");
        assert_eq!(voices[0].language_codes[0].display, "Unknown");
        assert_eq!(voices[0].primary_language(), "");
    }

    #[test]
    fn test_voices_for_info_voice_names_only_name_addressable_speakers() {
        // a voice_names entry for a sid >= num_speakers is never emitted
        let mut info = kokoro_en_info("kokoro-en-v0_19", true);
        info.num_speakers = 3;
        let voices = voices_for_info(&info);
        assert_eq!(voices.len(), 3);
        assert_eq!(voices[2].name, "af_nicole");
    }

    #[test]
    fn test_voices_for_info_non_kokoro_names_do_not_get_kokoro_traits() {
        // Supertonic's M1/F5 labels go through supertonic_voices; a vits
        // pack with an `af_`-style label must not be read as Kokoro.
        let mut info = kokoro_en_info("vits-x", true);
        info.model_type = "vits".to_string();
        let voices = voices_for_info(&info);
        assert_eq!(voices[1].name, "af_bella");
        assert_eq!(voices[1].gender, Gender::Unknown);
        assert_eq!(voices[1].language_codes[0].bcp47, "en-US");
    }

    #[test]
    fn test_sherpa_bcp47_against_the_real_kokoro_entries() {
        // The exact rows from #160, through the real registry: both
        // builds, every speaker, a tag that starts with `en-` — and no
        // row carrying "English" where a tag belongs.
        for id in ["kokoro-en-int8-v0_19", "kokoro-en-v0_19"] {
            let engine = SherpaOnnxEngine::new(&format!(r#"{{"modelId":"{id}"}}"#));
            let voices = engine.get_voices().expect("voices");
            assert_eq!(voices.len(), 11, "{id}");
            for v in &voices {
                let tag = v.primary_language();
                assert!(tag.starts_with("en-"), "{id}: bcp47 '{tag}'");
                assert!(!tag.contains(' ') && !tag.starts_with('E'), "{id}: '{tag}'");
            }
        }
    }

    #[test]
    fn test_engine_num_threads_parsed_from_credentials() {
        let engine = SherpaOnnxEngine::new(r#"{"numThreads":"4","provider":"cpu"}"#);
        assert_eq!(engine.num_threads, 4);
        assert_eq!(engine.provider.as_deref(), Some("cpu"));
    }

    #[test]
    fn test_lexicon_compat_credentials_parsed() {
        // off by default
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"m"}"#);
        assert!(!engine.lexicon_compat);
        // JSON true (stringifies to "true"), string "true", "1"
        for creds in [
            r#"{"modelId":"m","lexiconCompat":true}"#,
            r#"{"modelId":"m","lexiconCompat":"true"}"#,
            r#"{"modelId":"m","lexiconCompat":"1"}"#,
        ] {
            assert!(SherpaOnnxEngine::new(creds).lexicon_compat, "{creds}");
        }
        // anything else is off
        let engine = SherpaOnnxEngine::new(r#"{"modelId":"m","lexiconCompat":"false"}"#);
        assert!(!engine.lexicon_compat);
        // cache override
        let engine =
            SherpaOnnxEngine::new(r#"{"modelId":"m","lexiconCachePath":"/tmp/lex-cache"}"#);
        assert_eq!(
            engine.lexicon_cache.as_deref(),
            Some(std::path::Path::new("/tmp/lex-cache"))
        );
    }

    /// The compat gate over the full pinned registry: exactly the
    /// allowlist-row single-language vits-family models qualify
    /// (de/en since the codepoints migration; fr/es/pt/it/ru since
    /// the v0.4.0 locale flips; ca/cs/da/nl/pl/sk/sl/sv batch-1;
    /// af cy eu hu is ka kk ko lb lv ml ne no sq sr uk batch-2,
    /// #92 wave 2: 395 → 483; ku+tn added unvalidated — activation
    /// keys on row presence, 560 → 564; vi rowed unvalidated (#215,
    /// +10) → 574; lt/gu rowed unvalidated (assume-working policy:
    /// piper-lt ×6 + mimic3-gu ×1; grapheme coqui-lt-cv stays
    /// excluded via the grapheme gate) → 581; registry 1.5.8
    /// upstream-deleted pl bass trio → 578); the multilingual
    /// supertonic and every other model do not. Resolution itself
    /// is pinned in sherpa_lang's registry test; this pins the
    /// model-family half.
    /// batch-2 pin: review deliberately on registry bumps
    const EXPECTED_COMPAT_ELIGIBLE: usize = 578;

    #[test]
    fn test_compat_gate_against_full_registry() {
        let mut eligible = 0;
        for (id, m) in sherpa_onnx_models::models() {
            let info = SherpaModelInfo {
                id: id.clone(),
                model_type: m.model_type.clone(),
                engines: String::new(),
                name: String::new(),
                language: m
                    .language
                    .iter()
                    .map(|l| SherpaLanguage {
                        lang_code: l.lang_code.clone(),
                        language_name: l.language_name.clone(),
                        country: l.country.clone(),
                    })
                    .collect(),
                sample_rate: m.sample_rate,
                num_speakers: m.num_speakers,
                quality: String::new(),
                url: String::new(),
                compression: false,
                filesize_mb: 0.0,
                license: String::new(),
                license_url: String::new(),
                voice_names: std::collections::BTreeMap::default(),
                g2p_bundle: None,
            };
            let lower = id.to_ascii_lowercase();
            let row = crate::sherpa_lang::default_bundle_for_model(&info);
            let gated = row.is_some() && should_compat_generate_lexicon(&m.model_type, &lower);
            if gated {
                eligible += 1;
                assert!(
                    row.is_some_and(|b| matches!(
                        b.bcp47,
                        "de" | "en"
                            | "fr"
                            | "es"
                            | "pt"
                            | "it"
                            | "ru"
                            | "ca"
                            | "cs"
                            | "da"
                            | "nl"
                            | "pl"
                            | "sk"
                            | "sl"
                            | "sv"
                            | "af"
                            | "cy"
                            | "eu"
                            | "hu"
                            | "is"
                            | "ka"
                            | "kk"
                            | "ko"
                            | "lb"
                            | "lv"
                            | "ku"
                            | "tn"
                            | "vi"
                            | "lt"
                            | "gu"
                            | "ml"
                            | "ne"
                            | "no"
                            | "sq"
                            | "sr"
                            | "uk"
                            | "fa"
                            | "ar"
                            | "hi"
                            | "tr"
                            | "fi"
                            | "el"
                            | "ro"
                            | "id"
                            | "ur"
                            | "bn"
                            | "sw"
                    )),
                    "id {id}"
                );
            }
        }
        assert_eq!(
            eligible, EXPECTED_COMPAT_ELIGIBLE,
            "validated-locale compat-eligible model count moved"
        );
    }

    #[test]
    fn test_engine_num_threads_invalid_falls_back_to_default() {
        let engine = SherpaOnnxEngine::new(r#"{"numThreads":"not-a-number"}"#);
        assert_eq!(engine.num_threads, 2); // default
    }

    /// The compat-fallback lexicon path must reach the vits config: an
    /// out-of-model-dir lexicon is merged into the `lexicon` field
    /// alongside (sorted, deduped) any in-model-dir lexicons.
    #[test]
    fn test_build_vits_config_merges_extra_lexicon() {
        let d = tempfile::tempdir().unwrap().keep();
        std::fs::write(d.join("tokens.txt"), "a 0\n").unwrap();
        let cfg = build_vits_config(&d, true, false, None);
        assert!(
            cfg.lexicon.is_none(),
            "no lexicons anywhere → field unset (was: {:?})",
            cfg.lexicon
        );

        // extra only
        let extra = d.join("generated-elsewhere.txt");
        std::fs::write(&extra, "haus||h a ʊ s\n").unwrap();
        let cfg = build_vits_config(&d, true, false, Some(&extra));
        assert_eq!(cfg.lexicon.as_deref(), Some(extra.to_str().unwrap()));

        // extra + in-model-dir lexicon: both, deterministic order, no dupes
        std::fs::write(d.join("lexicon.txt"), "a||a\n").unwrap();
        let cfg = build_vits_config(&d, true, false, Some(&extra));
        let joined = cfg.lexicon.expect("both present");
        let parts: Vec<&str> = joined.split(',').collect();
        assert_eq!(parts.len(), 2, "{joined}");
        assert!(parts.contains(&d.join("lexicon.txt").to_str().unwrap()));
        assert!(parts.contains(&extra.to_str().unwrap()));
        // sorted deterministically regardless of readdir order
        let mut sorted = parts.clone();
        sorted.sort_unstable();
        assert_eq!(parts, sorted, "{joined}");

        // dedup: extra pointing at the in-model lexicon collapses to one
        let same = d.join("lexicon.txt");
        let cfg = build_vits_config(&d, true, false, Some(&same));
        let joined = cfg.lexicon.expect("present");
        assert_eq!(joined.split(',').count(), 1, "{joined}");
    }

    #[test]
    fn test_engine_num_threads_zero_falls_back_to_default() {
        // 0 would cause sherpa-onnx to use no threads — clamp to default.
        let engine = SherpaOnnxEngine::new(r#"{"numThreads":"0"}"#);
        assert_eq!(engine.num_threads, 2);
    }

    #[test]
    fn test_engine_model_path_override() {
        let engine =
            SherpaOnnxEngine::new(r#"{"modelPath":"/tmp/custom-model-dir","modelId":"foo"}"#);
        assert_eq!(
            engine.model_dir,
            std::path::PathBuf::from("/tmp/custom-model-dir")
        );
        assert_eq!(engine.loaded_model_id, "foo");
    }
}
