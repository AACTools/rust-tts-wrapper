//! Local Qwen3-TTS engine via [qwen3-tts.cpp](https://github.com/predict-woo/qwen3-tts.cpp)
//! (GGML, MIT; Qwen3-TTS-12Hz models Apache-2.0). Feature `qwen3-local`;
//! the C++ library is built by the user (`scripts/build-qwen3-local.sh`)
//! and located via `QWEN3_TTS_LIB`.
//!
//! Third offline engine (after sherpa-onnx and floravox), and the only
//! local one with zero-shot voice cloning: a voice string passed to
//! `speak` is a reference-audio WAV path, an `emb:<base64>` speaker
//! embedding produced by the `qwen3-local` cloner, or
//! `icl:<wav>|<transcript>` for in-context cloning (see
//! `crate::cloning`).
//!
//! Output: PCM16 LE mono 24 kHz (`on_audio`), word boundaries are
//! duration-scaled estimates (the C++ pipeline exposes no timestamps).
//! `rate` and `pitch` have no C++ control: both are applied as shared
//! WSOLA post-processing (rate a pitch-preserving stretch, pitch a
//! duration-preserving shift) on the batch route — a request for
//! either switches streaming delivery to batch, and boundaries are
//! scaled onto the delivered length. `volume` is a linear PCM gain.
//!
//! # Cloning (2026-11 library: both routes)
//! `icl:<wav>|<transcript>` — in-context cloning (embedding +
//! reference codec tokens + transcript): accent and prosody are
//! preserved. `emb:<base64>` or a bare WAV path — x-vector-only
//! (ECAPA): timbre cloned, accent/prosody from the model prior (the
//! pre-2026-11 upstream mode; the 2026-10-10 "ICL unimplemented"
//! finding is retired). With an audio callback, plain and ICL
//! synthesis STREAM (first chunk during generation) and `stop()`
//! cancels mid-utterance; `emb:` clones have no upstream streaming
//! route and deliver batch. SSML-with-breaks segments synthesize
//! per-segment batch.

use crate::engine::{
    pitch_shift_pcm16, strip_ssml_to_text, time_stretch_pcm16, weighted_boundaries_scaled,
    TtsEngine,
};
use crate::qwen3_local_support::{
    apply_gain, decode_embedding, id_to_iso639_3, language_id_for, supported_languages,
    EMBEDDING_SIZE,
};
use crate::ssml_expand::expand_ssml_to_text;
use crate::types::{Gender, LanguageCode, TtsError, TtsResult, Voice};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_float, c_int};

// ==== FFI (src/qwen3tts_c_api.h — hand-declared; the surface is tiny) ====

// Wrapped in a macro: cbindgen's synth parser cannot expand
// macro_rules!, keeping these external-library bindings out of the
// generated C header (rustc expands this normally).
/// Process-wide lock around every C++ entry point (moved rationale:
/// upstream is not concurrent-safe — see qwen3_local_support for the
/// testable pure helpers). Callers can create/destroy/speak from any
/// threads; this serializes the calls.
static CPP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

macro_rules! qwen3_ffi {
    () => {
        #[derive(Clone)]
        #[repr(C)]
        pub(crate) struct Qwen3TtsParams {
            max_audio_tokens: i32,
            temperature: f32,
            top_p: f32,
            top_k: i32,
            n_threads: i32,
            repetition_penalty: f32,
            language_id: i32,
            /// Optional pre-computed codec tokens file (ICL only).
            /// THE ABI-FIX FIELD (#145-class drift): upstream added it
            /// after our initial port; without it the struct is 12
            /// bytes short and `qwen3_tts_default_params` wrote past
            /// our allocation — stack corruption against any library
            /// built from 2026-11 master onward.
            ref_code_path: *const c_char,
        }

        /// Pin the ABI: size AND the ref_code_path offset (a
        /// same-width field reorder would pass a size-only pin and
        /// still corrupt — loop review). 28 bytes of scalars + 4
        /// alignment padding + the 8-byte pointer at offset 32.
        /// A change here means the hand-declared FFI needs re-reading
        /// against `src/qwen3tts_c_api.h`.
        const _: () = assert!(std::mem::size_of::<Qwen3TtsParams>() == 40);
        const _: () = assert!(std::mem::offset_of!(Qwen3TtsParams, ref_code_path) == 32);

        #[repr(C)]
        pub(crate) struct Qwen3TtsAudio {
            samples: *const c_float,
            n_samples: i32,
            sample_rate: i32,
        }

        // Opaque C++ handle. An extern-type-pattern struct with no fields is
        // FFI-safe for opaque pointers.
        #[repr(C)]
        pub(crate) struct Qwen3Tts {
            pub(crate) _private: [u8; 0],
        }

        /// Streaming callback: `(samples, n, user_data) -> 0 stops
        /// generation early` (the C++ contract).
        pub(crate) type Qwen3StreamCallback =
            extern "C" fn(*const c_float, i32, *mut std::ffi::c_void) -> c_int;

        extern "C" {
            fn qwen3_tts_default_params(params: *mut Qwen3TtsParams);
            fn qwen3_tts_create(model_dir: *const c_char, n_threads: c_int) -> *mut Qwen3Tts;
            fn qwen3_tts_is_loaded(tts: *const Qwen3Tts) -> c_int;
            fn qwen3_tts_sample_rate(tts: *const Qwen3Tts) -> c_int;
            fn qwen3_tts_synthesize(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                params: *const Qwen3TtsParams,
            ) -> *mut Qwen3TtsAudio;
            fn qwen3_tts_free_audio(audio: *mut Qwen3TtsAudio);
            fn qwen3_tts_destroy(tts: *mut Qwen3Tts);
            fn qwen3_tts_synthesize_with_voice_file(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                reference_audio_path: *const c_char,
                params: *const Qwen3TtsParams,
            ) -> *mut Qwen3TtsAudio;
            /// Clone from RAW f32 samples (no temp WAV on disk).
            /// (Declared for parity; no call site yet — the cloner's
            /// emb: handles and file paths cover current routes.)
            fn qwen3_tts_synthesize_with_voice_samples(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                ref_samples: *const c_float,
                n_ref_samples: i32,
                params: *const Qwen3TtsParams,
            ) -> *mut Qwen3TtsAudio;
            fn qwen3_tts_extract_embedding_file(
                tts: *mut Qwen3Tts,
                reference_audio_path: *const c_char,
                embedding_out: *mut c_float,
                max_size: i32,
            ) -> c_int;
            fn qwen3_tts_synthesize_with_embedding(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                embedding: *const c_float,
                embedding_size: i32,
                params: *const Qwen3TtsParams,
            ) -> *mut Qwen3TtsAudio;
            fn qwen3_tts_get_error(tts: *const Qwen3Tts) -> *const c_char;
            /// In-context cloning (embedding + codec tokens + transcript)
            // (upstream quirk: the ICL batch entry drops top_p/
            // n_threads and reports failures to stderr, not via
            // get_error — the STREAMING ICL entry is the well-behaved
            // one; we route streaming first when a callback exists)
            fn qwen3_tts_synthesize_in_context(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                reference_audio_path: *const c_char,
                reference_text: *const c_char,
                params: *const Qwen3TtsParams,
            ) -> *mut Qwen3TtsAudio;
            /// Streaming: plain synthesis with progressive audio
            /// (first chunk after ~2 s of generated audio).
            fn qwen3_tts_synthesize_streaming(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                params: *const Qwen3TtsParams,
                callback: Qwen3StreamCallback,
                user_data: *mut std::ffi::c_void,
            ) -> *mut Qwen3TtsAudio;
            /// Streaming ICL: the reference is decode warmup (never
            /// delivered); the first delivered chunk additionally
            /// waits for the echo plus a transition margin.
            fn qwen3_tts_synthesize_in_context_streaming(
                tts: *mut Qwen3Tts,
                text: *const c_char,
                reference_audio_path: *const c_char,
                reference_text: *const c_char,
                params: *const Qwen3TtsParams,
                callback: Qwen3StreamCallback,
                user_data: *mut std::ffi::c_void,
            ) -> *mut Qwen3TtsAudio;
        }
    };
}

qwen3_ffi!();

/// The local engine. One `Qwen3Tts` per model directory; synthesis is
/// CPU-bound and single-utterance (the C++ pipeline is not re-entrant).
pub struct Qwen3LocalEngine {
    tts: *mut Qwen3Tts,
    params: Qwen3TtsParams,
}

impl std::fmt::Debug for Qwen3LocalEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Qwen3LocalEngine")
            .field("loaded", {
                let _guard = CPP_LOCK
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                &(unsafe { qwen3_tts_is_loaded(self.tts) != 0 })
            })
            .finish_non_exhaustive()
    }
}

// The C++ object owns GGML backends with per-call scheduling; the
// upstream API is single-threaded-per-handle and we never share it
// across threads within one engine instance.
unsafe impl Send for Qwen3LocalEngine {}
unsafe impl Sync for Qwen3LocalEngine {}

/// Test seam: set the cancellation flag (mirrors stop()).
#[doc(hidden)]
pub fn stop_for_tests() {
    QWEN_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Test seam: the params struct's size (the ABI pin, by name).
#[doc(hidden)]
#[must_use]
pub fn params_size_probe() -> usize {
    std::mem::size_of::<Qwen3TtsParams>()
}

/// Test seam: clear the cancellation flag (the engine resets per
/// speak; parallel tests need an explicit reset).
#[doc(hidden)]
pub fn reset_cancel_for_tests() {
    QWEN_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Read by the stream trampoline (crate-visible for it).
pub(crate) fn qwen_cancel_requested() -> bool {
    QWEN_CANCEL.load(std::sync::atomic::Ordering::SeqCst)
}

/// Cancellation for streaming synthesis: `stop()` sets it, the
/// stream callback returns 0 and the C++ pipeline stops generating
/// (the upstream contract). Reset at each speak, like sherpa's flag.
static QWEN_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a request takes the streaming route (#237): rate/pitch
/// post-processing is whole-buffer, and only the plain and in-context
/// voices have a streaming route upstream — `emb:` and reference-file
/// clones fall back to batch, and a voice that does not parse will not
/// get that far. (SSML with `<break>` is not visible here; it batches
/// per segment.)
fn streams_at_request(rate: f32, pitch: f32, voice: Option<&str>) -> bool {
    (rate - 1.0).abs() < f32::EPSILON
        && (pitch - 1.0).abs() < f32::EPSILON
        && matches!(
            parse_voice_spec(voice),
            Ok(VoiceSpec::Plain | VoiceSpec::InContext { .. })
        )
}

/// The parsed voice convention for one utterance.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceSpec {
    /// No reference audio (the default timbre; a language voice also
    /// lands here after setting `language_id`)
    Plain,
    /// `emb:<base64>` — cached x-vector embedding (timbre-only clone)
    Embedding(Vec<f32>),
    /// A WAV path — x-vector clone from file
    ReferenceFile(String),
    /// `icl:<wav-path>|<transcript>` — in-context cloning: accent and
    /// prosody are cloned too, not just timbre
    InContext {
        /// the reference WAV path
        path: String,
        /// the reference's transcript (what was said)
        transcript: String,
    },
}

/// Parse the engine's voice string into a [`VoiceSpec`]. `None`,
/// `""`, `"default"`, and supported language codes are Plain (the
/// language sets `language_id` separately); `emb:` and `icl:` carry
/// their payloads; anything else is a reference file path.
///
/// # Errors
/// Malformed `emb:` base64, or an `icl:` voice missing its
/// `<path>|<transcript>` pair — both caller fixable.
pub fn parse_voice_spec(voice: Option<&str>) -> TtsResult<VoiceSpec> {
    let v = voice
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "default");
    let Some(v) = v else {
        return Ok(VoiceSpec::Plain);
    };
    if let Some(rest) = v.strip_prefix("emb:") {
        let raw = decode_embedding(rest)
            .map_err(|e| TtsError(format!("qwen3-local: bad emb: voice: {e}")))?;
        return Ok(VoiceSpec::Embedding(raw));
    }
    if let Some(rest) = v.strip_prefix("icl:") {
        // `icl:<wav-path>|<transcript>` — the transcript is REQUIRED
        // (accent/prosody cloning reads it); split on the FIRST pipe
        // so transcripts may contain pipes
        let (path, transcript) = rest.split_once('|').ok_or_else(|| {
            TtsError(
                "qwen3-local: icl: voice needs '<wav-path>|<transcript>' — the transcript \
                 is what preserves accent and prosody"
                    .into(),
            )
        })?;
        if path.is_empty() || transcript.is_empty() {
            return Err(TtsError(
                "qwen3-local: icl: voice path and transcript must both be non-empty".into(),
            ));
        }
        return Ok(VoiceSpec::InContext {
            path: path.to_string(),
            transcript: transcript.to_string(),
        });
    }
    if language_id_for(v).is_some() {
        return Ok(VoiceSpec::Plain);
    }
    Ok(VoiceSpec::ReferenceFile(v.to_string()))
}

impl Qwen3LocalEngine {
    /// Create from credentials: `modelsDir` (required — holds the two
    /// GGUFs), `threads`, `temperature`, `topK`, `maxTokens`.
    ///
    /// # Errors
    /// When `modelsDir` is missing/invalid or the C++ engine fails to
    /// load the GGUF models.
    pub fn new(credentials: &HashMap<String, String>) -> TtsResult<Self> {
        let models_dir = credentials
            .get("modelsDir")
            .filter(|d| !d.is_empty())
            .ok_or_else(|| {
                TtsError("qwen3-local: credentials need modelsDir (dir with qwen3-tts-0.6b-f16.gguf + qwen3-tts-tokenizer-f16.gguf)".into())
            })?;
        let threads: i32 = credentials
            .get("threads")
            .and_then(|t| t.parse().ok())
            .unwrap_or(4);
        let c_dir =
            CString::new(models_dir.as_str()).map_err(|e| TtsError(format!("modelsDir: {e}")))?;
        let _guard = CPP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tts = unsafe { qwen3_tts_create(c_dir.as_ptr(), threads) };
        if tts.is_null() {
            return Err(TtsError("qwen3-local: qwen3_tts_create failed".into()));
        }
        let mut params = Qwen3TtsParams {
            max_audio_tokens: 4096,
            temperature: 0.9,
            top_p: 1.0,
            top_k: 50,
            n_threads: threads,
            repetition_penalty: 1.05,
            language_id: 2050, // en
            ref_code_path: std::ptr::null(),
        };
        unsafe { qwen3_tts_default_params(std::ptr::addr_of_mut!(params)) };
        // Upstream default_params RESETS n_threads to 4 (and create's
        // argument is ignored — the count is per-call via params), so
        // the credential must be re-applied here or `threads` is a no-op.
        params.n_threads = threads;
        // Credential overrides after defaults.
        if let Some(t) = credentials.get("temperature").and_then(|v| v.parse().ok()) {
            params.temperature = t;
        }
        if let Some(k) = credentials.get("topK").and_then(|v| v.parse().ok()) {
            params.top_k = k;
        }
        if let Some(m) = credentials.get("maxTokens").and_then(|v| v.parse().ok()) {
            params.max_audio_tokens = m;
        }
        Ok(Self { tts, params })
    }

    fn last_error(&self) -> String {
        unsafe {
            let err = qwen3_tts_get_error(self.tts);
            if err.is_null() {
                String::new()
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            }
        }
    }

    /// Run one BATCH synthesis and return PCM16 LE mono bytes plus the
    /// total sample count (for boundary estimation). `voice`: the
    /// engine convention (`None`/language/`emb:`/path/`icl:path|text`).
    fn synthesize_to_pcm16(
        &self,
        text: &str,
        voice: Option<&str>,
        mut params: Qwen3TtsParams,
    ) -> TtsResult<(Vec<u8>, i32, usize)> {
        let plain = plain_text_for_qwen(text);
        let spec = parse_voice_spec(voice)?;
        // a language voice selects the codec language token
        if let Some(lid) = voice.and_then(language_id_for) {
            params.language_id = lid;
        }
        let (pcm, rate, samples) = self.run_batch(&plain, &spec, &params)?;
        Ok((pcm, rate, samples))
    }

    /// The FFI dispatch for one batch utterance.
    fn run_batch(
        &self,
        plain: &str,
        spec: &VoiceSpec,
        params: &Qwen3TtsParams,
    ) -> TtsResult<(Vec<u8>, i32, usize)> {
        let c_text = CString::new(plain).map_err(|e| TtsError(format!("text: {e}")))?;
        // Upstream is not concurrent-safe: serialize at the C boundary.
        let _guard = CPP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let audio_ptr = match spec {
            VoiceSpec::Plain => unsafe { qwen3_tts_synthesize(self.tts, c_text.as_ptr(), params) },
            VoiceSpec::Embedding(raw) => unsafe {
                qwen3_tts_synthesize_with_embedding(
                    self.tts,
                    c_text.as_ptr(),
                    raw.as_ptr(),
                    raw.len() as i32,
                    params,
                )
            },
            VoiceSpec::ReferenceFile(path) => {
                let c_path = CString::new(path.as_str())
                    .map_err(|e| TtsError(format!("reference path: {e}")))?;
                unsafe {
                    qwen3_tts_synthesize_with_voice_file(
                        self.tts,
                        c_text.as_ptr(),
                        c_path.as_ptr(),
                        params,
                    )
                }
            }
            VoiceSpec::InContext { path, transcript } => {
                let c_path = CString::new(path.as_str())
                    .map_err(|e| TtsError(format!("reference path: {e}")))?;
                let c_text_ref = CString::new(transcript.as_str())
                    .map_err(|e| TtsError(format!("reference transcript: {e}")))?;
                unsafe {
                    qwen3_tts_synthesize_in_context(
                        self.tts,
                        c_text.as_ptr(),
                        c_path.as_ptr(),
                        c_text_ref.as_ptr(),
                        params,
                    )
                }
            }
        };
        if audio_ptr.is_null() {
            return Err(TtsError(format!(
                "qwen3-local: synthesis failed: {}",
                self.last_error()
            )));
        }
        // Convert f32 → PCM16 and free the C++ buffer even on early return.
        let mut pcm = Vec::new();
        unsafe {
            let audio = &*audio_ptr;
            #[allow(clippy::cast_possible_truncation)]
            let n = audio.n_samples.max(0) as usize;
            if !audio.samples.is_null() && n > 0 {
                pcm.reserve(n * 2);
                for i in 0..n {
                    let s = *audio.samples.add(i);
                    #[allow(clippy::cast_possible_truncation)]
                    let v = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
                    pcm.extend_from_slice(&v.to_le_bytes());
                }
            }
            let rate = audio.sample_rate;
            let n_samples = n;
            qwen3_tts_free_audio(audio_ptr);
            if pcm.is_empty() {
                return Err(TtsError("qwen3-local: synthesis produced no audio".into()));
            }
            Ok((pcm, rate, n_samples))
        }
    }

    /// STREAMING synthesis: delivers PCM16 chunks through `deliver`
    /// as the C++ pipeline produces them (first chunk after ~2 s of
    /// generated audio; in ICL the reference is decode WARMUP —
    /// it delays the first chunk and is never delivered as audio).
    /// Returns
    /// (sample_rate, total_f32_samples) — or None when the voice spec
    /// has no streaming route (`emb:` clones) and the caller should
    /// take the batch path.
    fn run_streaming(
        &self,
        plain: &str,
        spec: &VoiceSpec,
        params: &Qwen3TtsParams,
        gain: f32,
        deliver: &mut dyn FnMut(&[u8]),
    ) -> TtsResult<Option<(i32, usize)>> {
        // only Plain and ICL have streaming entry points; embeddings
        // (no streaming FFI) and plain reference files fall back
        let (use_icl, c_path, c_ref_text) = match spec {
            VoiceSpec::Plain => (false, None, None),
            VoiceSpec::InContext { path, transcript } => {
                let c_path = CString::new(path.as_str())
                    .map_err(|e| TtsError(format!("reference path: {e}")))?;
                let c_ref = CString::new(transcript.as_str())
                    .map_err(|e| TtsError(format!("reference transcript: {e}")))?;
                (true, Some(c_path), Some(c_ref))
            }
            VoiceSpec::Embedding(_) | VoiceSpec::ReferenceFile(_) => return Ok(None),
        };
        let c_text = CString::new(plain).map_err(|e| TtsError(format!("text: {e}")))?;
        let _guard = CPP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = crate::qwen3_stream::StreamState::new(deliver, gain);
        let audio_ptr = unsafe {
            if use_icl {
                qwen3_tts_synthesize_in_context_streaming(
                    self.tts,
                    c_text.as_ptr(),
                    c_path.as_ref().unwrap().as_ptr(),
                    c_ref_text.as_ref().unwrap().as_ptr(),
                    params,
                    crate::qwen3_stream::stream_trampoline,
                    std::ptr::addr_of_mut!(state).cast::<std::ffi::c_void>(),
                )
            } else {
                qwen3_tts_synthesize_streaming(
                    self.tts,
                    c_text.as_ptr(),
                    params,
                    crate::qwen3_stream::stream_trampoline,
                    std::ptr::addr_of_mut!(state).cast::<std::ffi::c_void>(),
                )
            }
        };
        let total = state.total_samples;
        let cancelled = state.cancelled;
        if audio_ptr.is_null() {
            return Err(TtsError(format!(
                "qwen3-local: synthesis failed: {}",
                self.last_error()
            )));
        }
        // the returned audio also contains the FULL buffer (contract)
        let rate = unsafe { (*audio_ptr).sample_rate };
        unsafe { qwen3_tts_free_audio(audio_ptr) };
        if total == 0 && !cancelled {
            // streaming delivered nothing and nobody cancelled: the
            // pipeline probably produced no audio
            return Err(TtsError("qwen3-local: synthesis produced no audio".into()));
        }
        Ok(Some((rate, total)))
    }

    /// Extract a speaker embedding from a reference WAV (for the
    /// cloner). Returns the f32 embedding.
    ///
    /// # Errors
    /// When the path is invalid or extraction fails in the C++ pipeline.
    pub(crate) fn extract_embedding(&self, reference_wav: &str) -> TtsResult<Vec<f32>> {
        let c_path =
            CString::new(reference_wav).map_err(|e| TtsError(format!("reference path: {e}")))?;
        let mut out = vec![0.0f32; EMBEDDING_SIZE];
        let _guard = CPP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = unsafe {
            qwen3_tts_extract_embedding_file(
                self.tts,
                c_path.as_ptr(),
                out.as_mut_ptr(),
                EMBEDDING_SIZE as i32,
            )
        };
        if n <= 0 {
            return Err(TtsError(format!(
                "qwen3-local: embedding extraction failed: {}",
                self.last_error()
            )));
        }
        out.truncate(n as usize);
        Ok(out)
    }
}

impl Drop for Qwen3LocalEngine {
    fn drop(&mut self) {
        if !self.tts.is_null() {
            let _guard = CPP_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            unsafe { qwen3_tts_destroy(self.tts) };
        }
    }
}

/// SSML-in for the qwen pipeline: the C++ side reads tags aloud, so
/// interpret the document locally first — `<say-as>` variants expand to
/// spoken words, `<sub alias>` substitutes, `<phoneme>` keeps its display
/// text. Falls back to plain tag-stripping for malformed documents.
#[cfg(feature = "ssml-expand")]
fn plain_text_for_qwen(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.to_ascii_lowercase().starts_with("<speak") {
        if let Some(expanded) = expand_ssml_to_text(trimmed) {
            return expanded;
        }
        return strip_ssml_to_text(trimmed);
    }
    text.to_string()
}

/// Parse SSML into break-separated segments; returns `None` for plain text.
#[cfg(feature = "ssml-expand")]
fn ssml_segments_for_qwen(text: &str) -> Option<Vec<crate::ssml_expand::SsmlSegment>> {
    let trimmed = text.trim();
    if trimmed.to_ascii_lowercase().starts_with("<speak") {
        return crate::ssml_expand::expand_ssml_to_segments(trimmed);
    }
    None
}

/// Hand `ms` of silence (PCM16 zeros at `sample_rate`) to the audio callback in
/// the usual 7200-byte pieces. Returns `false` when stop() cut it
/// short (checked between pieces).
fn deliver_silence(
    ms: u32,
    sample_rate: u32,
    on_audio: &mut Option<crate::engine::OnAudioCallback<'_>>,
) -> bool {
    let bytes = (ms as usize * sample_rate as usize / 1000) * 2;
    if let Some(cb) = on_audio.as_mut() {
        for chunk in vec![0u8; bytes].chunks(7200) {
            if qwen_cancel_requested() {
                return false;
            }
            cb(chunk);
        }
    }
    !qwen_cancel_requested()
}

/// Linear gain on an owned PCM16 buffer when it is not unity (no
/// copy otherwise).
#[must_use]
fn apply_gain_if(pcm: Vec<u8>, gain: f32) -> Vec<u8> {
    if (gain - 1.0).abs() > f32::EPSILON {
        apply_gain(&pcm, gain)
    } else {
        pcm
    }
}

/// Estimated word boundaries over `total_secs`, fired through `cb`.
/// No timestamps come out of the C++ pipeline (investigated: the
/// talker exposes no word-alignment signal), so offsets are -1 per the
/// callback contract; word shape comes from syllable/pause weights
/// rescaled onto the exact duration.
fn fire_estimated_boundaries(
    plain: &str,
    total_secs: f32,
    cb: crate::engine::OnBoundaryCallback<'_>,
) {
    for b in weighted_boundaries_scaled(plain, total_secs) {
        fire_estimated_boundaries_step(&b.text, b.offset, b.duration, 0.0, &mut *cb);
    }
}

/// Deliver a whole PCM16 buffer in step with its estimated boundaries:
/// the audio up to each word, then the word — the in-step pattern the
/// other buffered paths use, so a host that places events at the
/// current audio position keeps words aligned with sound. `offset_secs`
/// shifts the reported times (SSML segments after the first). `stop()`
/// is checked between pieces and before each event; returns `false`
/// when a stop cut the delivery short.
fn deliver_batch_in_step(
    pcm: &[u8],
    plain: &str,
    sample_rate: i32,
    offset_secs: f32,
    on_audio: &mut Option<crate::engine::OnAudioCallback<'_>>,
    on_boundary: &mut Option<crate::engine::OnBoundaryCallback<'_>>,
) -> bool {
    let boundaries = on_boundary.is_some().then(|| {
        #[allow(clippy::cast_precision_loss)]
        let total_secs = pcm.len() as f32 / (f64::from(sample_rate.max(1)) * 2.0) as f32;
        weighted_boundaries_scaled(plain, total_secs)
    });
    let sr = u64::try_from(sample_rate.max(1)).unwrap_or(1);
    #[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]
    let offset_ms = (offset_secs * 1000.0) as u64;
    let mut delivered = 0usize; // bytes
    let mut deliver_to = |pos: usize| -> bool {
        let pos = pos.min(pcm.len()).max(delivered);
        for chunk in pcm[delivered..pos].chunks(7200) {
            if qwen_cancel_requested() {
                return false;
            }
            if let Some(cb) = on_audio.as_mut() {
                cb(chunk);
            }
        }
        delivered = pos;
        true
    };
    if let Some((bcb, boundaries)) = on_boundary.as_deref_mut().zip(boundaries) {
        for b in &boundaries {
            // Bytes per millisecond at this rate, in u64 so a long
            // utterance cannot overflow a 32-bit target.
            let pos = usize::try_from((offset_ms + b.offset) * sr * 2 / 1000).unwrap_or(usize::MAX);
            if !deliver_to(pos) || qwen_cancel_requested() {
                return false;
            }
            fire_estimated_boundaries_step(&b.text, b.offset, b.duration, offset_secs, bcb);
        }
    }
    deliver_to(usize::MAX)
}

/// One estimated boundary (no source offsets: -1 per the contract).
#[allow(clippy::type_complexity)]
fn fire_estimated_boundaries_step(
    text: &str,
    offset: u64,
    duration: u64,
    offset_secs: f32,
    cb: &mut (dyn FnMut(&str, f32, f32, i32, i32, bool) + '_),
) {
    #[allow(clippy::cast_precision_loss)]
    let start = offset_secs + offset as f32 / 1000.0;
    #[allow(clippy::cast_precision_loss)]
    let end = offset_secs + (offset + duration) as f32 / 1000.0;
    cb(text, start, end, -1, -1, true);
}

/// Batch post-processing the C++ pipeline has no control for: rate
/// as a pitch-preserving WSOLA stretch (length ~1/rate), pitch as a
/// duration-preserving shift, then the linear volume gain. All three
/// are identity copies at 1.0.
#[allow(clippy::cast_sign_loss)]
fn post_process_pcm16(pcm: &[u8], sample_rate: i32, rate: f32, pitch: f32, gain: f32) -> Vec<u8> {
    let sr = sample_rate.max(1) as u32;
    let out = time_stretch_pcm16(pcm, rate, sr);
    let out = pitch_shift_pcm16(&out, pitch, sr);
    if (gain - 1.0).abs() > f32::EPSILON {
        apply_gain(&out, gain)
    } else {
        out
    }
}

/// Synthesise a list of segments with silence gaps between them,
/// concatenating the PCM and firing marks at segment boundaries.
/// Within each segment audio and estimated boundaries are delivered
/// in step (offset by the accumulated segment time), like the
/// whole-utterance batch route; marks fire at segment starts. A
/// stop() is honoured between segments, after each synthesis, between
/// audio pieces, and during break silence.
#[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
#[cfg(feature = "ssml-expand")]
fn speak_segments(
    engine: &Qwen3LocalEngine,
    segments: &[crate::ssml_expand::SsmlSegment],
    voice: Option<&str>,
    rate: f32,
    pitch: f32,
    volume: f32,
    mut on_audio: Option<crate::engine::OnAudioCallback<'_>>,
    mut on_boundary: Option<crate::engine::OnBoundaryCallback<'_>>,
    mut on_mark: Option<crate::engine::OnMarkCallback<'_>>,
) -> TtsResult<()> {
    // The pipeline's rate (24 kHz today, taken from synthesis results
    // as they arrive); silence before the first segment uses it too.
    let mut sr = 24_000u32;
    let gain = volume.clamp(0.0, 4.0);
    let mut offset_secs: f32 = 0.0;

    for seg in segments {
        // stop() between segments (each is an uninterruptible call).
        if qwen_cancel_requested() {
            return Ok(());
        }
        // fire marks at this segment's start
        if let Some(cb) = on_mark.as_mut() {
            for name in &seg.marks {
                cb(name, offset_secs, offset_secs, -1);
            }
        }
        // a mark callback may have pressed stop
        if qwen_cancel_requested() {
            return Ok(());
        }

        if seg.text.is_empty() {
            // pure break segment: silence only (a stop mid-break ends it)
            if !deliver_silence(seg.pause_after_ms, sr, &mut on_audio) {
                return Ok(());
            }
            offset_secs += seg.pause_after_ms as f32 / 1000.0;
            continue;
        }

        // synthesise this segment
        let seg_text = seg.text.as_str();
        let (pcm_bytes, pcm_rate, _n) =
            engine.synthesize_to_pcm16(seg_text, voice, engine.params.clone())?;
        sr = u32::try_from(pcm_rate.max(1)).unwrap_or(24_000);
        // stop() during the (uninterruptible) call: drop this segment
        // undelivered, like the batch routes.
        if qwen_cancel_requested() {
            return Ok(());
        }
        // Rate stretch / pitch shift / gain per segment. A stretch
        // changes the length, so seg_dur — and with it the
        // boundaries and the running offset — follows the delivered
        // audio.
        let pcm_bytes = post_process_pcm16(&pcm_bytes, pcm_rate, rate, pitch, gain);
        let seg_dur = pcm_bytes.len() as f32 / (sr as f32 * 2.0);

        // deliver this segment in step (offset by accumulated time);
        // a stop() between pieces ends the utterance here
        if !deliver_batch_in_step(
            &pcm_bytes,
            seg_text,
            pcm_rate,
            offset_secs,
            &mut on_audio,
            &mut on_boundary,
        ) {
            return Ok(());
        }

        offset_secs += seg_dur;

        // the break after this segment: real silence
        if seg.pause_after_ms > 0 {
            if !deliver_silence(seg.pause_after_ms, sr, &mut on_audio) {
                return Ok(());
            }
            offset_secs += seg.pause_after_ms as f32 / 1000.0;
        }
    }

    Ok(())
}

impl TtsEngine for Qwen3LocalEngine {
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        mut on_audio: Option<crate::engine::OnAudioCallback>,
        mut on_boundary: Option<crate::engine::OnBoundaryCallback>,
        on_mark: Option<crate::engine::OnMarkCallback>,
    ) -> TtsResult<()> {
        // Per-utterance cancel reset, BEFORE any route: the SSML-segments
        // path checks the flag between segments, and a flag left set by
        // an earlier stop() would mute every later break utterance.
        QWEN_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        // SSML with <break> tags: synthesise each segment independently,
        // insert silence gaps, fire marks at segment boundaries (#50)
        #[cfg(feature = "ssml-expand")]
        if let Some(segments) = ssml_segments_for_qwen(text) {
            if segments.len() > 1 || segments.first().is_some_and(|s| s.pause_after_ms > 0) {
                return speak_segments(
                    self,
                    &segments,
                    voice,
                    rate,
                    pitch,
                    volume,
                    on_audio,
                    on_boundary,
                    on_mark,
                );
            }
        }

        // SSML-in: strip once here — both the C++ input and the word
        // boundary estimates use the plain text (tags are never words).
        let plain = plain_text_for_qwen(text);
        let mut params = self.params.clone();
        let spec = parse_voice_spec(voice)?;
        // A language voice selects the codec language token. This MUST
        // happen on the plain path too — the SSML-segments path does
        // it inside synthesize_to_pcm16, and round-1's refactor
        // dropped it here (loop review, FFI-boundary-proven: fr/de
        // plain text reached the C++ entry with the default en token)
        if let Some(lid) = voice.and_then(language_id_for) {
            params.language_id = lid;
        }
        let gain = volume.clamp(0.0, 4.0);
        // Neither rate nor pitch has a C++ control, and the shared
        // WSOLA stretch/shift is whole-buffer: either request routes
        // through batch + post-processing instead of the streaming
        // trampoline. Boundary estimates below derive from the
        // delivered buffer length, so a rate stretch keeps them
        // aligned.
        let post = (pitch - 1.0).abs() > f32::EPSILON || (rate - 1.0).abs() > f32::EPSILON;
        // STREAMING FIRST (when a callback wants audio and the voice
        // has a streaming route): chunks arrive while the model still
        // generates — first audio after ~2 s instead of after the
        // whole utterance. The volume gain rides each chunk (linear,
        // so per-chunk == whole-buffer).
        let (pcm, rate, n_samples) = if post {
            let (pcm, sample_rate, n) = self.run_batch(&plain, &spec, &params)?;
            // The batch call cannot be interrupted; a stop() that landed
            // meanwhile drops the audio — nothing has been delivered
            // yet (phonon buffered-path precedent).
            if qwen_cancel_requested() {
                return Ok(());
            }
            (
                post_process_pcm16(&pcm, sample_rate, rate, pitch, gain),
                sample_rate,
                n,
            )
        } else if let Some(cb) = on_audio.as_mut() {
            match self.run_streaming(&plain, &spec, &params, gain, cb) {
                Ok(Some((rate, n))) => (Vec::new(), rate, n),
                // no streaming route (emb:): batch below
                Ok(None) => {
                    let (pcm, sample_rate, n) = self.run_batch(&plain, &spec, &params)?;
                    if qwen_cancel_requested() {
                        return Ok(());
                    }
                    (apply_gain_if(pcm, gain), sample_rate, n)
                }
                Err(e) => return Err(e),
            }
        } else {
            let (pcm, sample_rate, n) = self.run_batch(&plain, &spec, &params)?;
            if qwen_cancel_requested() {
                return Ok(());
            }
            (apply_gain_if(pcm, gain), sample_rate, n)
        };
        if !pcm.is_empty() {
            // Batch route: hand the buffer over in step with its
            // boundaries (audio up to each word, then the word), as the
            // other buffered paths do; a stop() mid-delivery ends it.
            if !deliver_batch_in_step(&pcm, &plain, rate, 0.0, &mut on_audio, &mut on_boundary) {
                return Ok(());
            }
            return Ok(());
        }
        if let Some(cb) = on_boundary {
            // No timestamps from the C++ pipeline (investigated: the
            // talker exposes no word-alignment signal — see the
            // attention-dump research in qwen3-tts.cpp). Word shape from
            // syllable/pause weights, rescaled onto the exact duration:
            // long words get proportionally more time, punctuation beats
            // pause, and the last word ends at the audio end. The
            // streamed utterance carries its sample count.
            #[allow(clippy::cast_precision_loss)]
            let total_secs = n_samples as f32 / rate.max(1) as f32;
            fire_estimated_boundaries(&plain, total_secs, cb);
        }
        Ok(())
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
        // Streaming synthesis checks this from the stream callback
        // and returns 0 — the C++ pipeline stops generating mid-
        // utterance. The batch paths cannot interrupt the call, so they
        // check the flag once generation returns (dropping audio that
        // was never delivered) and again between delivered pieces.
        QWEN_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        // The default timbre plus one voice per supported language;
        // beyond the catalogue, ANY reference WAV works as a "voice"
        // (zero-shot cloning — pass its path, or an emb: handle).
        let mut voices = vec![Voice {
            id: "default".into(),
            name: "Qwen3-TTS local (default)".into(),
            gender: Gender::Unknown,
            provider: "qwen3-local".into(),
            language_codes: vec![LanguageCode {
                bcp47: "en".into(),
                iso639_3: "eng".into(),
                display: "English".into(),
            }],
        }];
        for (id, bcp47, display, _) in supported_languages() {
            voices.push(Voice {
                id: (*id).into(),
                name: format!("Qwen3-TTS local ({display})"),
                gender: Gender::Unknown,
                provider: "qwen3-local".into(),
                language_codes: vec![LanguageCode {
                    bcp47: (*bcp47).into(),
                    iso639_3: id_to_iso639_3(id),
                    display: (*display).into(),
                }],
            });
        }
        Ok(voices)
    }

    fn engine_id(&self) -> &'static str {
        "qwen3-local"
    }

    /// The runtime's fixed output rate: qwen3-tts.cpp's
    /// `qwen3_tts_sample_rate` is a constant 24 000 whatever the voice,
    /// so this never touches the C++ handle (and never waits behind a
    /// synthesis holding `CPP_LOCK`).
    fn output_sample_rate(&self) -> u32 {
        24_000
    }

    fn streams_at(&self, request: crate::engine::RequestShape<'_>) -> bool {
        request.wants_audio && streams_at_request(request.rate, request.pitch, request.voice)
    }

    /// Models actually loaded (mirrors the cloud engines' credential
    /// check — for a local engine this is "are the GGUFs valid").
    fn check_credentials(&self) -> TtsResult<bool> {
        let _guard = CPP_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(unsafe { qwen3_tts_is_loaded(self.tts) != 0 })
    }

    /// The GGUFs were loaded at construction (GH #69) — a live engine
    /// means a working setup, so report Verified. (A live engine whose
    /// models somehow unloaded reads Unverified — "setup state unknown"
    /// — rather than a rejection.)
    fn check_credentials_status(&self) -> TtsResult<crate::engine::CredentialCheck> {
        use crate::engine::CredentialCheck;
        if self.check_credentials()? {
            Ok(CredentialCheck::Verified)
        } else {
            Ok(CredentialCheck::Unverified)
        }
    }
}

#[cfg(test)]
mod nuget_build_tests {
    use super::*;

    /// GH #62: this test compiling at all proves the qwen3-local engine
    /// is IN the build (the factory's "not enabled" path is cfg'd out).
    /// With empty credentials the engine must fail gracefully — a
    /// credential error, never a panic or a "not enabled" message.
    #[test]
    fn qwen3_local_compiled_in_and_fails_gracefully() {
        let creds: HashMap<String, String> = HashMap::new();
        let err = Qwen3LocalEngine::new(&creds)
            .expect_err("empty credentials must be a credential error");
        assert!(
            err.0.contains("modelsDir"),
            "expected a modelsDir credential error, got: {}",
            err.0
        );
    }

    /// Batch delivery is in step — the audio up to each word, then the
    /// word — and a stop() between pieces ends it: nothing further is
    /// delivered or fired, and the caller is told.
    /// #237: the streaming route only at default rate/pitch and for
    /// voices that have one (plain and in-context; `emb:` and
    /// reference-file clones fall back to batch, and a voice that does
    /// not parse never gets a streaming route).
    #[test]
    fn streams_at_follows_rate_pitch_and_voice() {
        let emb = crate::qwen3_local_support::encode_embedding(&vec![0.0; EMBEDDING_SIZE]);
        assert!(streams_at_request(1.0, 1.0, None));
        assert!(streams_at_request(1.0, 1.0, Some("en")));
        assert!(streams_at_request(1.0, 1.0, Some("default")));
        assert!(streams_at_request(
            1.0,
            1.0,
            Some("icl:/tmp/ref.wav|hello there")
        ));
        assert!(
            !streams_at_request(0.8, 1.0, None),
            "a rate stretch buffers"
        );
        assert!(!streams_at_request(1.0, 1.2, None), "a pitch shift buffers");
        assert!(
            !streams_at_request(1.0, 1.0, Some(&emb)),
            "emb: has no streaming route"
        );
        assert!(
            !streams_at_request(1.0, 1.0, Some("/tmp/ref.wav")),
            "a reference-file clone has no streaming route"
        );
        assert!(
            !streams_at_request(1.0, 1.0, Some("icl:/tmp/ref.wav")),
            "an icl: handle without a transcript does not parse"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn batch_delivery_is_in_step_and_honours_stop() {
        let pcm = vec![0u8; 48_000]; // 0.5 s of 24 kHz PCM16
        let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let audio_log = std::rc::Rc::clone(&log);
        let word_log = std::rc::Rc::clone(&log);
        reset_cancel_for_tests();
        assert!(deliver_batch_in_step(
            &pcm,
            "one two three",
            24_000,
            0.0,
            &mut Some(&mut move |c: &[u8]| {
                audio_log.borrow_mut().push(format!("audio {}", c.len()));
            }),
            &mut Some(
                &mut move |w: &str, start: f32, _: f32, _: i32, _: i32, _: bool| {
                    word_log.borrow_mut().push(format!("word {w} {start}"));
                }
            ),
        ));
        let log = log.borrow();
        let words: Vec<(String, f32)> = log
            .iter()
            .filter_map(|e| {
                e.strip_prefix("word ")
                    .and_then(|w| w.rsplit_once(' '))
                    .and_then(|(w, s)| s.parse::<f32>().ok().map(|s| (w.to_string(), s)))
            })
            .collect();
        assert_eq!(words.len(), 3, "three estimated words: {log:?}");
        // Audio before each word = its offset (48 bytes per ms); the
        // first word sits at 0 and the last word is followed by the rest.
        let mut seen = 0usize;
        for (word, start) in &words {
            let at = log
                .iter()
                .position(|e| e == &format!("word {word} {start}"))
                .expect("logged");
            let before: usize = log[..at]
                .iter()
                .filter_map(|e| {
                    e.strip_prefix("audio ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .sum();
            #[allow(clippy::cast_precision_loss)]
            let want = ((start * 1000.0) as usize * 48).min(48_000);
            assert_eq!(before, want.max(seen), "audio before {word:?}");
            seen = before;
        }
        let last = log.iter().rposition(|e| e.starts_with("word ")).unwrap();
        let after: usize = log[last + 1..]
            .iter()
            .filter_map(|e| {
                e.strip_prefix("audio ")
                    .and_then(|n| n.parse::<usize>().ok())
            })
            .sum();
        assert_eq!(seen + after, 48_000, "every byte delivered once");

        // stop() set before delivery: nothing is delivered, not even the
        // first piece.
        reset_cancel_for_tests();
        stop_for_tests();
        let mut pieces = 0;
        let mut words = 0;
        assert!(!deliver_batch_in_step(
            &pcm,
            "one two three",
            24_000,
            0.0,
            &mut Some(&mut |_| pieces += 1),
            &mut Some(&mut |_: &str, _: f32, _: f32, _: i32, _: i32, _: bool| words += 1),
        ));
        assert_eq!((pieces, words), (0, 0));
        reset_cancel_for_tests();

        // stop() from inside the first word's callback: that word is
        // the last event, the rest of the audio is never delivered.
        let mut pieces = 0;
        let mut words = 0;
        assert!(!deliver_batch_in_step(
            &pcm,
            "one two three",
            24_000,
            0.0,
            &mut Some(&mut |_| pieces += 1),
            &mut Some(&mut |_: &str, _: f32, _: f32, _: i32, _: i32, _: bool| {
                words += 1;
                stop_for_tests();
            }),
        ));
        assert_eq!(words, 1);
        assert_eq!(pieces, 0, "no audio after the stop");
        reset_cancel_for_tests();

        // stop() from inside the first AUDIO callback (after a real
        // piece was delivered, mid-delivery): exactly that piece was
        // handed over, no further word fires, delivery reports false.
        let mut pieces = 0;
        let mut words = 0;
        assert!(!deliver_batch_in_step(
            &pcm,
            "one two three",
            24_000,
            0.0,
            &mut Some(&mut |_| {
                pieces += 1;
                stop_for_tests();
            }),
            &mut Some(&mut |_: &str, _: f32, _: f32, _: i32, _: i32, _: bool| words += 1),
        ));
        assert_eq!(pieces, 1, "only the piece that saw stop() was delivered");
        assert_eq!(
            words, 1,
            "the word at 0 ms fired before the audio; none after"
        );
        reset_cancel_for_tests();

        // Offset (SSML segments after the first): times shift by the
        // offset and the audio is delivered up to the shifted positions.
        let mut last_start = 0.0f32;
        let mut audio_before_first = None;
        let audio = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let mut audio_cb = {
            let audio = std::rc::Rc::clone(&audio);
            move |c: &[u8]| audio.set(audio.get() + c.len())
        };
        let mut word_cb = |_: &str, start: f32, _: f32, _: i32, _: i32, _: bool| {
            if audio_before_first.is_none() {
                audio_before_first = Some(audio.get());
            }
            last_start = start;
        };
        assert!(deliver_batch_in_step(
            &pcm,
            "one two three",
            24_000,
            0.5,
            &mut Some(&mut audio_cb),
            &mut Some(&mut word_cb),
        ));
        assert_eq!(
            audio_before_first,
            Some(24_000),
            "half a second precedes word one"
        );
        assert!(
            last_start >= 0.5,
            "times shifted by the offset: {last_start}"
        );
        assert_eq!(audio.get(), 48_000);
    }

    /// Regression: a stop() from an earlier utterance must not mute
    /// later SSML-with-`<break>` utterances. The segments path checks
    /// the cancel flag between segments, so `speak` must reset it before
    /// choosing a route — with a stale flag set, the utterance must
    /// still reach synthesis (against the dev stub that fails loudly,
    /// rather than returning Ok with no audio). Needs `QWEN3_TEST_DIR`
    /// (any non-empty dir against the stub); skipped otherwise.
    #[test]
    fn stale_stop_does_not_mute_break_utterances() {
        let Ok(dir) = std::env::var("QWEN3_TEST_DIR") else {
            eprintln!("skipping: QWEN3_TEST_DIR not set");
            return;
        };
        let creds: HashMap<String, String> = [("modelsDir".to_string(), dir)].into_iter().collect();
        let engine = Qwen3LocalEngine::new(&creds).expect("engine against the stub");
        let text = "One <break time=\"100ms\"/> two.";
        reset_cancel_for_tests();
        let fresh = engine.speak(text, None, 1.0, 1.0, 1.0, Some(&mut |_| {}), None, None);
        stop_for_tests();
        let stale = engine.speak(text, None, 1.0, 1.0, 1.0, Some(&mut |_| {}), None, None);
        reset_cancel_for_tests();
        assert!(fresh.is_err(), "the stub fails synthesis loudly");
        assert_eq!(
            fresh.is_err(),
            stale.is_err(),
            "a stale stop() must not mute a later break utterance (stale: {stale:?})"
        );
        let msg = stale.err().map_or_else(String::new, |e| e.0);
        assert!(
            !msg.to_lowercase().contains("cancel"),
            "the failure must come from synthesis, not the stale flag: {msg}"
        );
    }

    /// Rate, pitch and gain all reach the delivered PCM: 0.5 s of 200 Hz
    /// at 24 kHz, stretched 2x (half length), then shifted up (same
    /// length again), then gained 2x (every sample doubled).
    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn post_process_applies_rate_pitch_and_gain() {
        let mut pcm: Vec<u8> = Vec::new();
        for i in 0..12_000i64 {
            let phase = 2.0 * std::f64::consts::PI * 200.0 * i as f64 / 24_000.0;
            let v = (phase.sin() * 0.25 * 32768.0) as i16;
            pcm.extend_from_slice(&v.to_le_bytes());
        }
        let identity = post_process_pcm16(&pcm, 24_000, 1.0, 1.0, 1.0);
        assert_eq!(identity, pcm, "all 1.0 is an exact copy");
        let fast = post_process_pcm16(&pcm, 24_000, 2.0, 1.0, 1.0);
        assert!(
            (fast.len() as f64 / pcm.len() as f64 - 0.5).abs() < 0.06,
            "2x rate halves the length: {} vs {}",
            fast.len(),
            pcm.len()
        );
        let up = post_process_pcm16(&pcm, 24_000, 1.0, 1.5, 1.0);
        assert_eq!(up.len(), pcm.len(), "pitch preserves duration");
        assert_ne!(up, pcm, "pitch changes the samples");
        let loud = post_process_pcm16(&pcm, 24_000, 1.0, 1.0, 2.0);
        assert_eq!(loud.len(), pcm.len());
        for (a, b) in pcm
            .as_chunks::<2>()
            .0
            .iter()
            .zip(loud.as_chunks::<2>().0.iter())
        {
            let ia = i16::from_le_bytes(*a);
            let ib = i16::from_le_bytes(*b);
            assert!(
                (f32::from(ib) - f32::from(ia) * 2.0).abs() <= 1.0,
                "{ia} -> {ib}"
            );
        }
    }
}
