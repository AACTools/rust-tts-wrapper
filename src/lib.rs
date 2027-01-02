//! # rust-tts-wrapper
//!
//! Cross-platform TTS (Text-to-Speech) wrapper with a C ABI.
//! Mirrors [`js-tts-wrapper`] and `SwiftTTSWrapper`, supporting 28 engines:
//! system (speech-dispatcher), AVSpeech (macOS), SAPI (Windows),
//! Sherpa-ONNX + floravox + qwen3-local + omnivoice-local + pocket
//! (local ONNX/GGML voices — 1300+ models / ~1,100 languages), and 22
//! cloud providers.
//!
//! Guides: [engines](https://github.com/AACTools/rust-tts-wrapper/blob/main/docs/engines.md)
//! · [voice cloning](https://github.com/AACTools/rust-tts-wrapper/blob/main/docs/voice-cloning.md)
//! · [C ABI](https://github.com/AACTools/rust-tts-wrapper/blob/main/docs/c-abi.md)
//! · language bindings in `docs/`.
//!
//! ## Quick start (C)
//!
//! ```c
//! tts_ctx* ctx = tts_create("system", NULL);
//! tts_speak(ctx, "Hello world");
//! tts_destroy(ctx);
//! ```
//!
//! ## Quick start (Rust)
//!
//! ```no_run
//! use rust_tts_wrapper::{create_engine, TtsEngine};
//!
//! let engine = create_engine("openai", r#"{"apiKey":"key"}"#)?;
//! engine.speak_sync("Hello world", None, 1.0, 1.0, 1.0, None, None, None)?;
//! # Ok::<(), rust_tts_wrapper::types::TtsError>(())
//! ```
//!
//! [`js-tts-wrapper`]: https://github.com/AACTools/js-tts-wrapper

#![warn(missing_docs)]
#![allow(
    clippy::missing_panics_doc,
    clippy::not_unsafe_ptr_arg_deref,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::ptr_as_ptr,
    clippy::cast_ptr_alignment,
    clippy::doc_markdown,
    clippy::multiple_crate_versions,
    clippy::field_reassign_with_default,
    non_camel_case_types,
    dead_code
)]

#[cfg(all(feature = "avsynth", target_os = "macos"))]
mod avsynth_engine;
#[cfg(test)]
mod bcp_audit;
pub mod boundaries;
#[cfg(feature = "byt5-p2g")]
pub mod byt5_p2g;
#[cfg(any(
    feature = "pocket-timing",
    feature = "word-align",
    feature = "byt5-p2g"
))]
pub(crate) mod ort_shared;
pub mod p2g_lang;
#[cfg(feature = "ssml-phoneme")]
pub mod ssml_transform;
pub mod word_aligner;
#[cfg(feature = "word-align")]
pub mod word_aligner_mw;
#[cfg(feature = "word-align")]
pub mod word_aligner_rt;

#[cfg(feature = "omnivoice-local")]
pub mod omnivoice_local_engine;
#[cfg(feature = "omnivoice-local")]
pub mod omnivoice_local_support;
#[cfg(feature = "omnivoice-local")]
pub mod omnivoice_stream;
#[cfg(feature = "phonon")]
pub mod phonon_engine;
#[cfg(feature = "phonon")]
pub mod phonon_model_source;
#[cfg(feature = "ssml-expand")]
pub mod ssml_expand;

pub mod clone_ffi;
/// Voice cloning: bank a voice once (Personal Voice export / LJSpeech
/// corpus), enroll it with cloning-capable engines, speak it everywhere.
/// Enable the `cloning` feature; embedding hosts use this module directly,
/// linked hosts use the `tts_clone_*` C ABI in [`clone_ffi`].
#[cfg(feature = "cloning")]
pub mod cloning;
#[cfg(any(feature = "cloud", feature = "cloud-core"))]
mod cloud_engine;

/// The pure cloud provider shapes shared by the native engine and the
/// wasm/js crate: sigv4 signing, request builders, response parsers,
/// provider configs. Enabled by `cloud-core` (implied by `cloud`).
#[cfg(feature = "cloud-core")]
pub mod cloud_core {
    pub use crate::cloud_engine::{
        authorization_header, build_gemini_request, build_google_request, edge_sec_ms_gec_v2_at,
        elevenlabs_smd_platform, parse_elevenlabs_alignment, parse_gemini_interaction_audio,
        sha256_hex, ssml_to_dialect, CloudConfig, GeminiAudioBlock, SigV4Credentials, SignedUrl,
    };
}
pub mod engine;
pub mod engine_schema;
pub mod error_codes;
#[cfg(all(
    feature = "espeak-ng",
    any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "ios",
        target_os = "android"
    )
))]
pub mod espeak_data;
#[cfg(all(
    feature = "espeak-ng",
    any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "ios",
        target_os = "android"
    )
))]
mod espeak_engine;
#[cfg(any(feature = "espeak-ng", feature = "googletrans"))]
mod estimated_pcm;
pub mod factory;
#[cfg(feature = "floravox")]
pub mod floravox_engine;
#[cfg(feature = "floravox")]
pub mod floravox_model_source;
#[cfg(feature = "googletrans")]
mod googletrans_engine;
/// Engine-agnostic local-model management (#102): the catalogue,
/// availability vocabulary, and shared install machinery. Always
/// compiled — with no local engine features the catalogue is simply
/// empty (the FFI symbols exist for ABI stability regardless).
pub mod local_models;
/// Per-language number normalizers on their own (feature
/// `number-normalizers`): the pure part of [`sherpa_g2p`].
#[cfg(feature = "number-normalizers")]
pub mod number_norm;
#[cfg(feature = "omnivoice-local")]
pub mod omnivoice_model_source;
pub mod pronunciation;
pub mod pronunciation_mw;
pub mod registry;
#[cfg(all(feature = "sapi", target_os = "windows"))]
mod sapi_engine;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_catalog;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_convention;
#[cfg(any(
    feature = "number-normalizers",
    all(feature = "sherpaonnx", feature = "sherpa-g2p")
))]
pub mod sherpa_g2p;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_lang;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_lexicon;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_model_source;
#[cfg(feature = "sherpaonnx")]
pub mod sherpa_p2p;
#[cfg(feature = "sherpaonnx")]
pub mod sherpaonnx_engine;

/// Pure helpers for the qwen3-local engine — always compiled (and
/// unit-tested in CI) even when the engine feature is off.
pub mod qwen3_local_support;
#[cfg(feature = "qwen3-local")]
pub mod qwen3_stream;

/// Local Qwen3-TTS via qwen3-tts.cpp (GGML). Requires the user-built C++
/// library — see `scripts/build-qwen3-local.sh` and the feature docs in
/// Cargo.toml. Zero-shot voice cloning: pass a reference WAV path (or an
/// `emb:` handle from the cloning cloner) as the voice string.
#[cfg(feature = "qwen3-local")]
pub mod qwen3_local_engine;
#[cfg(feature = "qwen3-local")]
pub mod qwen3_model_source;
#[cfg(all(feature = "system", target_os = "linux"))]
mod system_engine;
pub mod timeline;
pub mod types;
pub mod word_search;

/// Pocket-TTS with real word timings (own streaming loop over the tapped
/// Kyutai ONNX graphs; attention-based alignment — no estimator).
#[cfg(feature = "pocket-timing")]
pub mod pocket;

// Re-exports for user-friendly API
pub use engine::TtsEngine;
pub use factory::create_engine;
/// Re-export of the `inventory` crate used by [`registry::EngineRegistration`].
///
/// External engine crates submit registrations through
/// `rust_tts_wrapper::inventory::submit!` and do not need their own
/// `inventory` dependency.
pub use inventory;
#[cfg(feature = "sherpaonnx")]
pub use sherpaonnx_engine::SherpaOnnxEngine;

use crate::error_codes::{ErrorDetail, TtsErrorCode};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::ptr;
use std::sync::{Arc, Mutex};

/// Shared engine handle. Using `Arc<dyn TtsEngine>` instead of
/// `Mutex<Box<dyn TtsEngine>>` means synthesis no longer blocks
/// `tts_stop` / `tts_set_*` / `tts_destroy`. It also keeps the
/// engine alive if `tts_destroy` is called while synthesis is still
/// running — the Arc is cloned before speak() and dropped afterwards.
type BoxedEngine = Arc<dyn TtsEngine>;

/// Opaque context holding an engine instance and its per-instance settings.
pub type CAudioCb = Option<extern "C" fn(*const u8, usize, *mut std::ffi::c_void)>;
/// Word-boundary callback:
/// cb(word, byte_offset, byte_len, start_s, end_s, estimated, userdata).
/// byte_offset is a UTF-8 byte index into the spoken text, byte_len a
/// byte length — pair them to slice the text safely. An unlocatable
/// word holds the last known offset (0 if nothing matched) with
/// byte_len -1. `estimated` is 1 when the timings are proportional
/// estimates (unpatched voice, wpm model), 0 when measured (cloud
/// provider timings). Exceptions: the Windows
/// SAPI native-boundary path reports UTF-16 code-unit offsets/lengths
/// (the units ISpVoice events provide), and the Azure/Edge WebSocket
/// path passes Azure's own text.Offset/text.Length through unchanged
/// when Azure supplies them (units per Azure's documentation; the
/// wrapper's fallback arithmetic when they are absent is UTF-8 bytes).
pub type CBoundaryCb =
    Option<extern "C" fn(*const c_char, i32, i32, f32, f32, i32, *mut std::ffi::c_void)>;
/// Mark/bookmark callback: cb(name, char_offset, start_s, end_s, userdata).
/// char_offset is -1 when unknown; start/end are the measured (or
/// estimated) audio position the mark fires at.
pub type CMarkCb = Option<extern "C" fn(*const c_char, i32, f32, f32, *mut std::ffi::c_void)>;
/// Viseme callback: cb(viseme_id, audio_offset_sec, userdata).
pub type CVisemeCb = Option<extern "C" fn(i32, f32, *mut std::ffi::c_void)>;
/// Payload-free lifecycle callback (start/end): cb(userdata).
pub type CVoidCb = Option<extern "C" fn(*mut std::ffi::c_void)>;
/// Error callback: cb(message_cstr, userdata). The message pointer is
/// valid only for the duration of the call.
pub type CErrorCb = Option<extern "C" fn(*const c_char, *mut std::ffi::c_void)>;
type BoxedAudioCb = Box<dyn FnMut(&[u8])>;
type BoxedBoundaryCb = Box<dyn FnMut(&str, f32, f32, i32, i32, bool)>;
type BoxedMarkCb = Box<dyn FnMut(&str, f32, f32, i32)>;

/// Opaque engine context returned by [`tts_create`] and consumed by
/// every other `tts_*` function. Destroy with [`tts_destroy`].
pub struct tts_ctx {
    // The TtsEngine trait already requires Send + Sync, and every engine
    // impl uses internal Mutexes (or atomic state) for thread safety. The
    // outer Mutex that used to wrap the engine was held for the entire
    // synthesis call, blocking concurrent tts_stop / tts_set_*. Removing
    // it lets those calls proceed while synthesis runs.
    engine: BoxedEngine,
    // Credentials JSON as passed to tts_create — kept for
    // tts_check_credentials' required-field validation (GH #69).
    credentials_json: String,
    voice_id: Mutex<Option<String>>,
    rate: Mutex<f32>,
    pitch: Mutex<f32>,
    volume: Mutex<f32>,
    // Cached error for this context (GH #69): the structured detail
    // plus the cached CString we hand out from tts_get_last_error —
    // the pointer must outlive the call, so the allocation is stored
    // here until the next error replaces it (use-after-free guard).
    last_error: Mutex<CtxLastError>,
    last_error_detail: Mutex<ErrorDetail>,
    // Callback + userdata are bundled into a single Mutex each so a reader
    // can never observe a new callback paired with stale userdata (or vice
    // versa). The `Send` wrapper below lets us ship the raw pointer across
    // threads safely because access is mediated by the Mutex.
    on_audio: Mutex<AudioCallback>,
    on_start: Mutex<VoidCallback>,
    on_end: Mutex<VoidCallback>,
    on_error: Mutex<ErrorCallback>,
    on_boundary: Mutex<BoundaryCallback>,
    on_mark: Mutex<MarkCallback>,
    on_viseme: Mutex<VisemeCallback>,
}

/// Bundled audio callback + userdata so updates are atomic.
#[derive(Clone, Copy)]
struct AudioCallback {
    cb: CAudioCb,
    userdata: *mut std::ffi::c_void,
}

/// Bundled start/end callback (no payload, just a lifecycle signal).
#[derive(Clone, Copy)]
struct VoidCallback {
    cb: CVoidCb,
    userdata: *mut std::ffi::c_void,
}

/// Bundled error callback (error message + userdata).
#[derive(Clone, Copy)]
struct ErrorCallback {
    cb: CErrorCb,
    userdata: *mut std::ffi::c_void,
}

/// Extended boundary callback with source-text offsets.
#[derive(Clone, Copy)]
struct BoundaryCallback {
    cb: CBoundaryCb,
    userdata: *mut std::ffi::c_void,
}

#[derive(Clone, Copy)]
struct MarkCallback {
    cb: CMarkCb,
    userdata: *mut std::ffi::c_void,
}

/// Bundled viseme callback.
#[derive(Clone, Copy)]
struct VisemeCallback {
    cb: CVisemeCb,
    userdata: *mut std::ffi::c_void,
}

// SAFETY: the raw userdata pointers are only dereferenced via the C callback
// signatures, and access is serialised by the surrounding Mutex on each
// `tts_ctx` field. The host is responsible for the userdata lifetime, which
// is the standard FFI callback contract.
unsafe impl Send for AudioCallback {}
unsafe impl Sync for AudioCallback {}
unsafe impl Send for VoidCallback {}
unsafe impl Sync for VoidCallback {}
unsafe impl Send for ErrorCallback {}
unsafe impl Sync for ErrorCallback {}
unsafe impl Send for BoundaryCallback {}
unsafe impl Sync for BoundaryCallback {}
unsafe impl Send for VisemeCallback {}
unsafe impl Sync for VisemeCallback {}

// All mutex locks in this file recover from poisoning
// (`PoisonError::into_inner`): a poisoned lock must not turn every
// subsequent FFI call into a panic (UB across the C boundary). The
// realistic poison vector is an allocation failing mid-update (engines
// and callbacks run after the guards are snapshot and dropped); the
// guarded fields are all wholesale-replaced values, so recovery cannot
// expose a half-written state.

/// Cached message for `tts_get_last_error` (the pointer must outlive
/// the call).
type CtxLastError = Option<CString>;

/// Global last-error record (GH #69): structured detail + the cached
/// message C string for `tts_get_last_error(null)`.
static LAST_ERROR: Mutex<Option<(ErrorDetail, CString)>> = Mutex::new(None);

fn set_error(msg: &str) {
    let detail = ErrorDetail::from_engine_message(None, msg);
    set_error_detail(detail);
}

fn set_error_detail(detail: ErrorDetail) {
    let cs = safe_cstring(&detail.message);
    let mut guard = LAST_ERROR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some((detail, cs));
}

/// Helper macro to wrap FFI functions with panic catching
macro_rules! ffi_catch {
    ($expr:expr) => {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $expr)).unwrap_or(-1)
    };
}

/// Create a CString from any string, replacing interior null bytes with a
/// replacement character so it never panics. Used for all FFI string
/// conversions where the source data comes from engine APIs (voice names,
/// error messages, etc.) and should never contain nulls, but we must not
/// panic across the FFI boundary if it does.
pub(crate) fn safe_cstring(s: impl AsRef<str>) -> CString {
    let s = s.as_ref();
    if let Ok(cs) = CString::new(s) {
        return cs;
    }
    // Replace interior nulls and retry.
    let cleaned: String = s.chars().filter(|&c| c != '\0').collect();
    CString::new(cleaned).unwrap_or_default()
}

/// Record a classified error on a context (message cache + structured
/// detail), for `tts_get_last_error` / `tts_get_last_error_code` /
/// `tts_get_last_error_detail_json` (GH #69).
fn set_ctx_error(ctx: &tts_ctx, detail: ErrorDetail) {
    let cs = safe_cstring(&detail.message);
    *ctx.last_error
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cs);
    *ctx.last_error_detail
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = detail;
}

/// Create a new TTS engine instance.
///
/// Returns an opaque context pointer on success, or null on failure.
/// Call [`tts_get_last_error`] to retrieve the error message on failure.
///
/// # Safety
///
/// `engine_id` must be a valid null-terminated C string.
/// `credentials_json` may be null or a valid null-terminated JSON string.
#[no_mangle]
pub extern "C" fn tts_create(
    engine_id: *const c_char,
    credentials_json: *const c_char,
) -> *mut tts_ctx {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tts_create_inner(engine_id, credentials_json)
    }));
    if let Ok(ptr) = result {
        ptr
    } else {
        set_error("engine creation panicked");
        ptr::null_mut()
    }
}

fn tts_create_inner(engine_id: *const c_char, credentials_json: *const c_char) -> *mut tts_ctx {
    if engine_id.is_null() {
        set_error("engine_id is null");
        return ptr::null_mut();
    }
    let engine_id_str = unsafe { CStr::from_ptr(engine_id) }
        .to_string_lossy()
        .into_owned();
    let creds = if credentials_json.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(credentials_json) }
            .to_string_lossy()
            .into_owned()
    };

    match create_engine(&engine_id_str, &creds) {
        Ok(engine) => {
            let ctx = Box::new(tts_ctx {
                engine,
                credentials_json: creds,
                voice_id: Mutex::new(None),
                rate: Mutex::new(1.0),
                pitch: Mutex::new(1.0),
                volume: Mutex::new(1.0),
                last_error: Mutex::new(None),
                last_error_detail: Mutex::new(ErrorDetail::new(
                    TtsErrorCode::Unknown,
                    None,
                    None,
                    "",
                )),
                on_audio: Mutex::new(AudioCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
                on_start: Mutex::new(VoidCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
                on_end: Mutex::new(VoidCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
                on_error: Mutex::new(ErrorCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
                on_mark: Mutex::new(MarkCallback {
                    cb: None,
                    userdata: std::ptr::null_mut(),
                }),
                on_boundary: Mutex::new(BoundaryCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
                on_viseme: Mutex::new(VisemeCallback {
                    cb: None,
                    userdata: ptr::null_mut(),
                }),
            });
            Box::into_raw(ctx)
        }
        Err(e) => {
            set_error_detail(ErrorDetail::new(
                e.code,
                Some(&e.engine_id),
                e.field_key.as_deref(),
                e.message,
            ));
            ptr::null_mut()
        }
    }
}

/// Destroy a TTS context and free all associated resources.
///
/// Attempts to stop any in-progress speech before dropping the engine so the
/// underlying resources (speech-dispatcher connection, COM objects, etc.) get
/// a chance to clean up
///
/// # Safety
///
/// `ctx` must be a pointer previously returned by [`tts_create`],
/// or null (no-op).
#[no_mangle]
pub extern "C" fn tts_destroy(ctx: *mut tts_ctx) {
    if ctx.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Safety: ctx is non-null and was produced by Box::into_raw above.
        let boxed = unsafe { Box::from_raw(ctx) };
        // Best-effort stop before drop. The engine's Drop impl is responsible
        // for any additional cleanup (closing sockets, releasing COM refs).
        let _ = boxed.engine.stop();
        drop(boxed);
    }));
}

/// Speak `text` asynchronously using the engine in `ctx`.
///
/// Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `ctx` must be a valid pointer from [`tts_create`].
/// `text` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_speak(ctx: *mut tts_ctx, text: *const c_char) -> i32 {
    tts_speak_impl(ctx, text, false)
}

/// Speak pre-built SSML using the engine in `ctx`.
///
/// The SSML bypasses rate/pitch/volume wrapping; callers are
/// responsible for embedding all prosody in the SSML. Engines that
/// parse SSML receive it directly; engines that do not (ElevenLabs)
/// get it translated via SpeechMarkdown into their model-matched
/// prompt dialect.
///
/// Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `ctx` must be a valid pointer from [`tts_create`].
/// `ssml` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_speak_ssml(ctx: *mut tts_ctx, ssml: *const c_char) -> i32 {
    tts_speak_impl(ctx, ssml, true)
}

fn tts_speak_impl(ctx: *mut tts_ctx, text: *const c_char, raw_ssml: bool) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tts_speak_impl_inner(ctx, text, raw_ssml)
    }))
    .unwrap_or(-1)
}

#[allow(clippy::too_many_lines)]
fn tts_speak_impl_inner(ctx: *mut tts_ctx, text: *const c_char, raw_ssml: bool) -> i32 {
    ffi_catch!({
        if ctx.is_null() || text.is_null() {
            return -1;
        }
        let ctx_ref = unsafe { &*ctx };
        let text_str = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        let voice = ctx_ref
            .voice_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let rate = if raw_ssml {
            1.0
        } else {
            *ctx_ref
                .rate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let pitch = if raw_ssml {
            1.0
        } else {
            *ctx_ref
                .pitch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let volume = if raw_ssml {
            1.0
        } else {
            *ctx_ref
                .volume
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };

        let audio = {
            *ctx_ref
                .on_audio
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let boundary = {
            *ctx_ref
                .on_boundary
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let mark = {
            *ctx_ref
                .on_mark
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };

        let mut on_audio_closure: Option<BoxedAudioCb> = match audio.cb {
            Some(cb) => Some(Box::new(move |bytes: &[u8]| {
                cb(bytes.as_ptr(), bytes.len(), audio.userdata);
            })),
            None => None,
        };

        let mut on_boundary_closure: Option<BoxedBoundaryCb> = boundary.cb.map(|cb| {
            let ud = boundary.userdata;
            let b: BoxedBoundaryCb = Box::new(
                move |word: &str,
                      start: f32,
                      end: f32,
                      char_offset: i32,
                      char_len: i32,
                      estimated: bool| {
                    if let Ok(c_word) = CString::new(word) {
                        cb(
                            c_word.as_ptr(),
                            char_offset,
                            char_len,
                            start,
                            end,
                            i32::from(estimated),
                            ud,
                        );
                    }
                },
            );
            b
        });

        let mut on_mark_closure: Option<BoxedMarkCb> = mark.cb.map(|cb| {
            let ud = mark.userdata;
            let b: BoxedMarkCb =
                Box::new(move |name: &str, start: f32, end: f32, char_offset: i32| {
                    if let Ok(c_name) = CString::new(name) {
                        cb(c_name.as_ptr(), char_offset, start, end, ud);
                    }
                });
            b
        });

        let start_cb = {
            *ctx_ref
                .on_start
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let end_cb = {
            *ctx_ref
                .on_end
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let error_cb = {
            *ctx_ref
                .on_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };

        if let Some(cb) = start_cb.cb {
            cb(start_cb.userdata);
        }

        #[cfg(feature = "cloud")]
        {
            let vis = {
                *ctx_ref
                    .on_viseme
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            };
            let vbox: Option<Box<dyn FnMut(i32, f32)>> = vis.cb.map(|cb| {
                let ud = vis.userdata;
                Box::new(move |id: i32, off: f32| {
                    cb(id, off, ud);
                }) as Box<dyn FnMut(i32, f32)>
            });
            crate::cloud_engine::set_viseme_callback(vbox);
        }

        let engine = &ctx_ref.engine;
        let result = engine.speak(
            &text_str,
            voice.as_deref(),
            rate,
            pitch,
            volume,
            on_audio_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&[u8])),
            on_boundary_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&str, f32, f32, i32, i32, bool)),
            on_mark_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&str, f32, f32, i32)),
        );

        match result {
            Ok(()) => {
                if let Some(cb) = end_cb.cb {
                    cb(end_cb.userdata);
                }
                0
            }
            Err(e) => {
                let detail = ErrorDetail::from_engine_message(
                    Some(ctx_ref.engine.engine_id()),
                    &e.to_string(),
                );
                set_ctx_error(ctx_ref, detail.clone());
                if let Some(cb) = error_cb.cb {
                    if let Ok(c_msg) = CString::new(detail.message) {
                        cb(c_msg.as_ptr(), error_cb.userdata);
                    }
                }
                -1
            }
        }
    })
}

/// Speak `text` synchronously (blocks until complete).
///
/// Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `ctx` must be a valid pointer from [`tts_create`].
/// `text` must be a valid null-terminated C string.
#[no_mangle]
#[allow(clippy::too_many_lines)]
pub extern "C" fn tts_speak_sync(ctx: *mut tts_ctx, text: *const c_char) -> i32 {
    ffi_catch!({
        if ctx.is_null() || text.is_null() {
            return -1;
        }
        let ctx_ref = unsafe { &*ctx };
        let text_str = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        let voice = ctx_ref
            .voice_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let rate = *ctx_ref
            .rate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pitch = *ctx_ref
            .pitch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let volume = *ctx_ref
            .volume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let audio = {
            *ctx_ref
                .on_audio
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let boundary = {
            *ctx_ref
                .on_boundary
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let mark = {
            *ctx_ref
                .on_mark
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };

        let mut on_mark_closure: Option<BoxedMarkCb> = mark.cb.map(|cb| {
            let ud = mark.userdata;
            let b: BoxedMarkCb =
                Box::new(move |name: &str, start: f32, end: f32, char_offset: i32| {
                    if let Ok(c_name) = CString::new(name) {
                        cb(c_name.as_ptr(), char_offset, start, end, ud);
                    }
                });
            b
        });

        let mut on_audio_closure: Option<BoxedAudioCb> = match audio.cb {
            Some(cb) => Some(Box::new(move |bytes: &[u8]| {
                cb(bytes.as_ptr(), bytes.len(), audio.userdata);
            })),
            None => None,
        };

        let mut on_boundary_closure: Option<BoxedBoundaryCb> = boundary.cb.map(|cb| {
            let ud = boundary.userdata;
            let b: BoxedBoundaryCb = Box::new(
                move |word: &str,
                      start: f32,
                      end: f32,
                      char_offset: i32,
                      char_len: i32,
                      estimated: bool| {
                    if let Ok(c_word) = CString::new(word) {
                        cb(
                            c_word.as_ptr(),
                            char_offset,
                            char_len,
                            start,
                            end,
                            i32::from(estimated),
                            ud,
                        );
                    }
                },
            );
            b
        });

        // Snapshot lifecycle callbacks atomically.
        let start_cb = {
            *ctx_ref
                .on_start
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let end_cb = {
            *ctx_ref
                .on_end
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let error_cb = {
            *ctx_ref
                .on_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };

        // Fire on_start before synthesis.
        if let Some(cb) = start_cb.cb {
            cb(start_cb.userdata);
        }

        #[cfg(feature = "cloud")]
        {
            let vis = {
                *ctx_ref
                    .on_viseme
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            };
            let vbox: Option<Box<dyn FnMut(i32, f32)>> = vis.cb.map(|cb| {
                let ud = vis.userdata;
                Box::new(move |id: i32, off: f32| {
                    cb(id, off, ud);
                }) as Box<dyn FnMut(i32, f32)>
            });
            crate::cloud_engine::set_viseme_callback(vbox);
        }

        let engine = &ctx_ref.engine;
        let result = engine.speak_sync(
            &text_str,
            voice.as_deref(),
            rate,
            pitch,
            volume,
            on_audio_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&[u8])),
            on_boundary_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&str, f32, f32, i32, i32, bool)),
            on_mark_closure
                .as_mut()
                .map(|f| &mut **f as &mut dyn FnMut(&str, f32, f32, i32)),
        );

        match result {
            Ok(()) => {
                if let Some(cb) = end_cb.cb {
                    cb(end_cb.userdata);
                }
                0
            }
            Err(e) => {
                let detail = ErrorDetail::from_engine_message(
                    Some(ctx_ref.engine.engine_id()),
                    &e.to_string(),
                );
                set_ctx_error(ctx_ref, detail.clone());
                if let Some(cb) = error_cb.cb {
                    if let Ok(c_msg) = CString::new(detail.message) {
                        cb(c_msg.as_ptr(), error_cb.userdata);
                    }
                }
                -1
            }
        }
    })
}

/// Stop any in-progress speech.
///
/// # Safety
///
/// `ctx` must be a valid pointer from [`tts_create`].
#[no_mangle]
pub extern "C" fn tts_stop(ctx: *mut tts_ctx) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        let _ = ctx_ref.engine.stop();
    }));
}

/// Retrieve the list of available voices for the engine.
///
/// On success, writes a heap-allocated array to `*out_voices` and its length
/// to `*out_count`. Caller must free with [`tts_free_voices`].
///
/// Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `ctx` must be valid. `out_voices` and `out_count` must be non-null.
#[no_mangle]
pub extern "C" fn tts_get_voices(
    ctx: *mut tts_ctx,
    out_voices: *mut *mut types::tts_voice,
    out_count: *mut i32,
) -> i32 {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tts_get_voices_inner(ctx, out_voices, out_count)
    }));
    result.unwrap_or(-1)
}

fn tts_get_voices_inner(
    ctx: *mut tts_ctx,
    out_voices: *mut *mut types::tts_voice,
    out_count: *mut i32,
) -> i32 {
    if ctx.is_null() || out_voices.is_null() || out_count.is_null() {
        return -1;
    }
    let ctx_ref = unsafe { &*ctx };
    let engine = &ctx_ref.engine;
    match engine.get_voices() {
        Ok(voices) => {
            let len = voices.len();
            if len == 0 {
                unsafe {
                    *out_voices = ptr::null_mut();
                    *out_count = 0;
                }
                return 0;
            }
            let Ok(layout) = std::alloc::Layout::array::<types::tts_voice>(len) else {
                set_error(&format!("Voice array too large: {len} entries"));
                unsafe {
                    *out_voices = ptr::null_mut();
                    *out_count = 0;
                }
                return -1;
            };
            let arr_ptr = unsafe { std::alloc::alloc(layout).cast::<types::tts_voice>() };
            for (i, v) in voices.iter().enumerate() {
                unsafe {
                    let entry = arr_ptr.add(i);
                    std::ptr::write(
                        entry,
                        types::tts_voice {
                            id: safe_cstring(&v.id).into_raw(),
                            name: safe_cstring(&v.name).into_raw(),
                            language: safe_cstring({
                                let lc = v.language_codes.first();
                                match lc {
                                    Some(lc) if !lc.display.is_empty() => {
                                        format!("{} [{}]", lc.display, lc.bcp47)
                                    }
                                    _ => v.primary_language().to_string(),
                                }
                            })
                            .into_raw(),
                            gender: safe_cstring(v.gender.to_string()).into_raw(),
                            engine: safe_cstring(&v.provider).into_raw(),
                        },
                    );
                }
            }
            unsafe {
                *out_voices = arr_ptr;
                *out_count = len as i32;
            }
            0
        }
        Err(e) => {
            set_ctx_error(
                ctx_ref,
                ErrorDetail::from_engine_message(Some(engine.engine_id()), &e.to_string()),
            );
            -1
        }
    }
}

/// The voice catalog as JSON, carrying each voice's FULL language array
/// (the `tts_voice` struct exposes only the first) and its default locale.
///
/// Shape: an array of objects
/// `{"id","name","gender","engine","defaultLanguage",
///   "languages":[{"bcp47","iso639_3","display"}, ...]}`.
/// `defaultLanguage` is the voice's primary (first) BCP-47 tag. The
/// array order and identity match `tts_get_voices` for the same ctx.
///
/// Caller must free the returned string with [`tts_free_string`].
/// Returns null when `ctx` is null or the engine fails (see
/// `tts_get_last_error`).
#[no_mangle]
pub extern "C" fn tts_get_voices_json(ctx: *mut tts_ctx) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return ptr::null_mut();
        }
        let ctx_ref = unsafe { &*ctx };
        match ctx_ref.engine.get_voices() {
            Ok(voices) => {
                let arr: Vec<serde_json::Value> = voices
                    .iter()
                    .map(|v| {
                        serde_json::json!({
                            "id": v.id,
                            "name": v.name,
                            "gender": v.gender.to_string(),
                            "engine": v.provider,
                            "defaultLanguage": v.primary_language(),
                            "languages": v
                                .language_codes
                                .iter()
                                .map(|lc| serde_json::json!({
                                    "bcp47": lc.bcp47,
                                    "iso639_3": lc.iso639_3,
                                    "display": lc.display,
                                }))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                let json = serde_json::Value::Array(arr).to_string();
                CString::new(json).map_or(ptr::null_mut(), CString::into_raw)
            }
            Err(e) => {
                set_error(&e.to_string());
                ptr::null_mut()
            }
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Free a voice array previously returned by [`tts_get_voices`].
///
/// # Safety
///
/// `voices` must be a pointer from `tts_get_voices` with the matching `count`.
#[no_mangle]
pub extern "C" fn tts_free_voices(voices: *mut types::tts_voice, count: i32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if voices.is_null() || count <= 0 {
            return;
        }
        for i in 0..count {
            unsafe {
                let v = voices.add(i as usize);
                if !(*v).id.is_null() {
                    let _ = CString::from_raw((*v).id);
                }
                if !(*v).name.is_null() {
                    let _ = CString::from_raw((*v).name);
                }
                if !(*v).language.is_null() {
                    let _ = CString::from_raw((*v).language);
                }
                if !(*v).gender.is_null() {
                    let _ = CString::from_raw((*v).gender);
                }
                if !(*v).engine.is_null() {
                    let _ = CString::from_raw((*v).engine);
                }
            }
        }
        let Ok(layout) = std::alloc::Layout::array::<types::tts_voice>(count as usize) else {
            return;
        };
        unsafe {
            std::alloc::dealloc(voices.cast::<u8>(), layout);
        }
    }));
}

/// Set the voice for subsequent speak calls.
///
/// # Safety
///
/// `ctx` must be valid. `voice_id` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_set_voice(ctx: *mut tts_ctx, voice_id: *const c_char) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || voice_id.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        let id = unsafe { CStr::from_ptr(voice_id) }
            .to_string_lossy()
            .into_owned();
        *ctx_ref
            .voice_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id);
    }));
}

/// Set the speech rate (1.0 = normal).
///
/// # Safety
///
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_rate(ctx: *mut tts_ctx, rate: f32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        *unsafe { &*ctx }
            .rate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = rate;
    }));
}

/// Whether the engine will hand audio to this context's `on_audio`
/// callback during a request at `rate`/`pitch` (#237), i.e. before the
/// whole utterance is finished.
///
/// Returns `1` when audio is delivered as it is synthesised, `0` when
/// the engine must finish (or buffer) the whole utterance first —
/// because it applies rate or pitch to the finished audio, delivers
/// one buffer at the end, answers with a single JSON document, or (the
/// OS-playback engines: system, SAPI, AVSpeech) never invokes
/// `on_audio` at all. Register `on_audio` (and any boundary callback)
/// before asking: engines track what is registered. A host with a
/// no-audio watchdog (macOS kills a speech request that has produced
/// no audio for ten seconds) can split its text when the answer is `0`
/// without knowing each engine's rule. The request's text is not
/// visible here: shapes an engine batches anyway (qwen3-local SSML
/// with `<break>`) are not reflected.
///
/// A null `ctx` returns `0` and sets the global error message.
///
/// # Safety
///
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_engine_streams(ctx: *mut tts_ctx, rate: f32, pitch: f32) -> i32 {
    use crate::engine::RequestShape;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            set_error("tts_engine_streams: ctx is null");
            return 0;
        }
        let ctx_ref = unsafe { &*ctx };
        let voice = ctx_ref
            .voice_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let wants_audio = ctx_ref
            .on_audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cb
            .is_some();
        let wants_boundaries = ctx_ref
            .on_boundary
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cb
            .is_some();
        i32::from(ctx_ref.engine.streams_at(RequestShape {
            rate,
            pitch,
            voice: voice.as_deref(),
            wants_audio,
            wants_boundaries,
        }))
    }))
    .unwrap_or(0)
}

/// Sample rate in Hz of the PCM16 mono audio this client's engine
/// delivers through `on_audio` and `tts_synth_to_bytes` — for a local
/// model, the model's own rate, so a host can size its output converter
/// or its audio unit's input bus before the first request (#244: hosts
/// that sized theirs from a catalogue value played 22.05 kHz voices as
/// 16 kHz). For sherpa-onnx it is the loaded model's rate once the model
/// is loaded and its registry value before that.
///
/// Returns 0 when the engine cannot say in advance — cloud engines
/// deliver whatever the provider returns — or when no model is selected
/// (or a model given by path is not in the registry and not yet loaded);
/// the WAV from `tts_synth_to_wav` then carries the authoritative rate
/// in its header. A null `ctx` returns 0 and sets the global error
/// message.
///
/// # Safety
///
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_get_sample_rate(ctx: *mut tts_ctx) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            set_error("tts_get_sample_rate: ctx is null");
            return 0;
        }
        let ctx_ref = unsafe { &*ctx };
        i32::try_from(ctx_ref.engine.output_sample_rate()).unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// Set the speech pitch (1.0 = normal).
///
/// # Safety
///
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_pitch(ctx: *mut tts_ctx, pitch: f32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        *unsafe { &*ctx }
            .pitch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = pitch;
    }));
}

/// Set the speech volume (1.0 = normal).
///
/// # Safety
///
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_volume(ctx: *mut tts_ctx, volume: f32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        *unsafe { &*ctx }
            .volume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = volume;
    }));
}
/// Set the callback for streaming audio chunks.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_audio(
    ctx: *mut tts_ctx,
    cb: CAudioCb,
    userdata: *mut std::ffi::c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        // Single critical section: a reader can never observe a new cb
        // paired with stale userdata.
        *ctx_ref
            .on_audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = AudioCallback { cb, userdata };
    }));
}

/// Set the word-boundary callback:
/// cb(word, byte_offset, byte_len, start_s, end_s, estimated, userdata).
/// byte_offset/byte_len are UTF-8 bytes into the spoken text; an
/// unlocatable word holds the last known offset with byte_len -1 (see
/// CBoundaryCb for the full contract and the SAPI UTF-16 exception).
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_boundary(
    ctx: *mut tts_ctx,
    cb: CBoundaryCb,
    userdata: *mut std::ffi::c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_boundary
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = BoundaryCallback { cb, userdata };
    }));
}

/// Set the mark/bookmark callback: cb(name, char_offset, start_s, end_s, userdata).
/// Fires for `<mark>`/`<bookmark>` SSML tags at their measured audio
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_mark(ctx: *mut tts_ctx, cb: CMarkCb, userdata: *mut std::ffi::c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_mark
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = MarkCallback { cb, userdata };
    }));
}

/// Viseme callback for lip-sync / facial animation.
/// cb(viseme_id, audio_offset_sec, userdata)
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_viseme(
    ctx: *mut tts_ctx,
    cb: CVisemeCb,
    userdata: *mut std::ffi::c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_viseme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = VisemeCallback { cb, userdata };
    }));
}

/// Set the callback fired when speech starts.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_start(
    ctx: *mut tts_ctx,
    cb: CVoidCb,
    userdata: *mut std::ffi::c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = VoidCallback { cb, userdata };
    }));
}

/// Set the callback fired when speech completes successfully.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_end(ctx: *mut tts_ctx, cb: CVoidCb, userdata: *mut std::ffi::c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_end
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = VoidCallback { cb, userdata };
    }));
}

/// Set the callback fired when speech fails.
///
/// The error message is a null-terminated C string valid for the duration
/// of the callback only.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_set_on_error(
    ctx: *mut tts_ctx,
    cb: CErrorCb,
    userdata: *mut std::ffi::c_void,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        *ctx_ref
            .on_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ErrorCallback { cb, userdata };
    }));
}

/// Point the user pronunciation overrides (#125) at an explicit
/// file (see `include/tts_wrapper.h`). Empty/NULL resets to the
/// default resolution. Returns 1 on success.
///
/// # Safety
///
/// `path` must be a valid null-terminated C string when non-null.
#[no_mangle]
pub extern "C" fn tts_set_pronunciations_file(path: *const c_char) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let raw = if path.is_null() {
            None
        } else {
            Some(
                unsafe { CStr::from_ptr(path) }
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let file = raw.filter(|s| !s.is_empty()).map(std::path::PathBuf::from);
        pronunciation::set_file(file);
        1
    }))
    .unwrap_or(0)
}

/// The Sherpa catalog schema/semantics version (#132): bumped when
/// the readiness vocabulary changes or a release flips values
/// wholesale. Consumers gate their readiness switches on it; the
/// models JSON itself keeps its array shape byte-for-byte (embedding
/// the version there would break every existing decoder — the exact
/// silent-breakage class #132 files).
#[no_mangle]
pub extern "C" fn tts_get_sherpa_catalog_version() -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(feature = "sherpaonnx")]
        return i32::try_from(crate::sherpa_catalog::CATALOG_VERSION).unwrap_or(0);
        #[allow(unreachable_code)]
        0
    }))
    .unwrap_or(0)
}

/// Are user pronunciation overrides (#125) active? 1 when a file
/// resolved and carries at least one entry, 0 otherwise (no file,
/// unreadable, or empty). Frontends badge their editor with this —
/// a bindings pin older than the feature silently ignores the file
/// (#131).
#[no_mangle]
pub extern "C" fn tts_pronunciations_active() -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        i32::from(pronunciation::active().is_some_and(|p| !p.is_empty()))
    }))
    .unwrap_or(0)
}

/// Dry-run the text-form pronunciation overrides (#131): returns the
/// text after respell substitutions — what a plain-text engine will
/// speak, for editor previews and frontend self-tests. Phoneme-form
/// entries are NOT substituted (only a phoneme front-end uses them).
/// With no active file the input is returned unchanged.
///
/// Caller must free with [`tts_free_string`]. Never returns null on
/// non-null input.
///
/// # Safety
///
/// `text` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_apply_pronunciations(text: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if text.is_null() {
            return ptr::null_mut();
        }
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        CString::new(pronunciation::preview(&text)).map_or(ptr::null_mut(), CString::into_raw)
    }))
    .unwrap_or(ptr::null_mut())
}

/// Stats for the active pronunciation file (#131): writes the entry
/// count and the malformed-line count from the last successful load
/// to `out_entries` / `out_skipped` (either may be null to skip).
/// Returns 1 when a file is loaded, 0 when none (outputs zeroed).
#[no_mangle]
pub extern "C" fn tts_pronunciations_stats(out_entries: *mut i32, out_skipped: *mut i32) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (entries, skipped) = pronunciation::stats();
        unsafe {
            if !out_entries.is_null() {
                *out_entries = i32::try_from(entries).unwrap_or(i32::MAX);
            }
            if !out_skipped.is_null() {
                *out_skipped = i32::try_from(skipped).unwrap_or(i32::MAX);
            }
        }
        i32::from(pronunciation::file_loaded())
    }))
    .unwrap_or(0)
}

/// Return the number of registered engines.
#[no_mangle]
pub extern "C" fn tts_get_engine_count() -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        factory::engine_count() as i32
    }))
    .unwrap_or(0)
}
/// Get the list of available engine descriptors.
///
/// On success, writes a heap-allocated array to `*out_engines` and its length
/// to `*out_count`. Caller must free with [`tts_free_engines`].
///
/// Returns 0 on success, -1 on failure.
///
/// # Safety
///
/// `out_engines` and `out_count` must be non-null.
#[no_mangle]
pub extern "C" fn tts_get_engines(
    out_engines: *mut *mut types::tts_engine_info,
    out_count: *mut i32,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if out_engines.is_null() || out_count.is_null() {
            return -1;
        }

        let engines = factory::engine_list();
        let count = engines.len();

        if count == 0 {
            unsafe {
                *out_engines = ptr::null_mut();
                *out_count = 0;
            }
            return 0;
        }

        let Ok(layout) = std::alloc::Layout::array::<types::tts_engine_info>(count) else {
            return -1;
        };
        let ptr = unsafe { std::alloc::alloc(layout) } as *mut types::tts_engine_info;

        if ptr.is_null() {
            return -1;
        }

        for (i, e) in engines.iter().enumerate() {
            unsafe {
                let entry = ptr.add(i);
                std::ptr::write(
                    entry,
                    types::tts_engine_info {
                        id: safe_cstring(&e.id).into_raw(),
                        name: safe_cstring(&e.name).into_raw(),
                        needs_credentials: e.needs_credentials,
                        credential_keys_json: safe_cstring(&e.credential_keys_json).into_raw(),
                    },
                );
            }
        }

        unsafe {
            *out_engines = ptr;
            *out_count = count as i32;
        }

        0
    }))
    .unwrap_or(-1)
}

/// Free an engine info array previously returned by [`tts_get_engines`].
///
/// # Safety
///
/// `engines` must be a pointer from `tts_get_engines` with the matching `count`.
#[no_mangle]
pub extern "C" fn tts_free_engines(engines: *mut types::tts_engine_info, count: i32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if engines.is_null() || count <= 0 {
            return;
        }
        for i in 0..count {
            unsafe {
                let e = engines.add(i as usize);
                if !(*e).id.is_null() {
                    let _ = CString::from_raw((*e).id);
                }
                if !(*e).name.is_null() {
                    let _ = CString::from_raw((*e).name);
                }
                if !(*e).credential_keys_json.is_null() {
                    let _ = CString::from_raw((*e).credential_keys_json);
                }
            }
        }
        let Ok(layout) = std::alloc::Layout::array::<types::tts_engine_info>(count as usize) else {
            return;
        };
        unsafe {
            std::alloc::dealloc(engines.cast::<u8>(), layout);
        }
    }));
}

/// Return the last error message as a C string, or null if none.
///
/// If ctx is provided, returns the per-context error. If ctx is null,
/// returns the global error (for tts_create failures).
///
/// The returned pointer is valid until the next call to any TTS function.
///
/// # Safety
///
/// `ctx` may be null (returns global error), or a valid context pointer.
#[no_mangle]
pub extern "C" fn tts_get_last_error(ctx: *mut tts_ctx) -> *const c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // If context provided and valid, return per-context error.
        //
        // The CString is stored in the ctx (Mutex<Option<CString>>) so the
        // returned pointer's backing allocation lives until the next error
        // replaces it. The caller must copy if they need the string beyond
        // the next synth/speak call on this ctx.
        if !ctx.is_null() {
            let ctx_ref = unsafe { &*ctx };
            if let Ok(guard) = ctx_ref.last_error.lock() {
                if let Some(cs) = guard.as_ref() {
                    return cs.as_ptr();
                }
            }
        }

        // Fallback to global error (for tts_create failures or null
        // context); poison-tolerant like every other lock here.
        let guard = LAST_ERROR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref() {
            Some((_, cs)) => cs.as_ptr(),
            None => ptr::null(),
        }
    }))
    .unwrap_or(ptr::null())
}

/// Stable classification of the last error (GH #69).
///
/// Returns the [`TtsErrorCode`] value as a u32 (0 = no error recorded).
/// Per-context when `ctx` is provided; the global record (create
/// failures) when null. The mapping is part of the ABI: see
/// `src/error_codes.rs` and the header docs.
///
/// # Safety
///
/// `ctx` may be null (global error) or a valid context pointer.
#[no_mangle]
pub extern "C" fn tts_get_last_error_code(ctx: *mut tts_ctx) -> u32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !ctx.is_null() {
            // Per-context only: an empty ctx record must NOT fall back
            // to a stale global error from an unrelated create failure.
            let ctx_ref = unsafe { &*ctx };
            if let Ok(guard) = ctx_ref.last_error_detail.lock() {
                return guard.code as u32;
            }
            return TtsErrorCode::Unknown as u32;
        }
        let guard = LAST_ERROR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_ref()
            .map_or(TtsErrorCode::Unknown as u32, |(d, _)| d.code as u32)
    }))
    .unwrap_or(TtsErrorCode::Unknown as u32)
}

/// Full structured error detail as a JSON string (GH #69):
///
/// `{"code":1,"name":"MissingConfiguration","message":"…",`
/// `"displayMessage":"…","engineId":"azure","fieldKey":"subscriptionKey"}`
///
/// `message` is the engine message with obvious secrets redacted;
/// `displayMessage` is a safe, display-ready hint (never contains
/// message content). `engineId`/`fieldKey` are empty strings when not
/// applicable. Caller must free with [`tts_free_string`]. Returns null
/// when no error is recorded.
///
/// # Safety
///
/// `ctx` may be null (global error) or a valid context pointer.
#[no_mangle]
pub extern "C" fn tts_get_last_error_detail_json(ctx: *mut tts_ctx) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Per-context when ctx is provided (no stale-global fallback —
        // an unrelated create failure must not leak into a healthy
        // ctx's detail); the global record only for null ctx.
        let detail = if ctx.is_null() {
            let guard = LAST_ERROR
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(|(d, _)| d.clone())
        } else {
            let ctx_ref = unsafe { &*ctx };
            let guard = ctx_ref
                .last_error_detail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (!guard.message.is_empty()).then(|| guard.clone())
        };
        match detail {
            Some(d) => d.into_c_string().map_or(ptr::null_mut(), CString::into_raw),
            None => ptr::null_mut(),
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Free a string returned by [`tts_get_last_error_detail_json`],
/// [`tts_get_engine_setups_json`], or [`tts_get_sherpa_models_json`].
///
/// # Safety
///
/// `s` must be null or a pointer from those functions, freed once.
#[no_mangle]
pub extern "C" fn tts_free_string(s: *mut c_char) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !s.is_null() {
            drop(unsafe { CString::from_raw(s) });
        }
    }));
}

/// The typed engine setup schema for every engine compiled into this
/// build, as a JSON array (GH #68). See `src/engine_schema.rs` for the
/// shape: per-engine `fields` (canonical key, label, kind, required,
/// default, choices) and `capabilities` (rate/pitch/volume/timing/
/// ssml/streaming/internet/static-catalog + notes).
///
/// Caller must free with [`tts_free_string`]. Never returns null on
/// success; returns `"[]"` when no engines are compiled in.
#[no_mangle]
pub extern "C" fn tts_get_engine_setups_json() -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let json = crate::engine_schema::engine_setups_json();
        CString::new(json).map_or(ptr::null_mut(), CString::into_raw)
    }))
    .unwrap_or(ptr::null_mut())
}

/// Convert a typed registry entry into the public model shape (the
/// enrichment and provisioning ABI paths need the language fields for
/// the allowlist gate).
#[cfg(feature = "sherpaonnx")]
pub(crate) fn sherpa_registry_info(
    model: &sherpa_onnx_models::ModelInfo,
) -> types::SherpaModelInfo {
    types::SherpaModelInfo {
        id: model.id.clone(),
        model_type: model.model_type.clone(),
        engines: model.engines.clone(),
        name: model.name.clone(),
        language: model
            .language
            .iter()
            .map(|l| types::SherpaLanguage {
                lang_code: l.lang_code.clone(),
                language_name: l.language_name.clone(),
                country: l.country.clone(),
            })
            .collect(),
        sample_rate: model.sample_rate,
        num_speakers: model.num_speakers,
        quality: model.quality.clone(),
        url: model.url.clone(),
        compression: model.compression,
        filesize_mb: model.filesize_mb,
        license: model.license.clone(),
        license_url: model.license_url.clone(),
        voice_names: model.voice_names.clone().unwrap_or_default(),
        g2p_bundle: model.g2p_bundle.clone(),
    }
}

/// Return the embedded Sherpa-ONNX model registry as a JSON object keyed by model ID.
///
/// **Deprecated (kept as a compatibility shim):** the engine-agnostic
/// [`tts_models_json`] serves the same catalogue for every local
/// engine, with the unified `availability` field subsuming this
/// surface's `readiness` (the legacy string remains derivable
/// byte-for-byte: `needs_assets` + `missing: ["vocoder"]` →
/// `"needs_assets:vocoder"`). Prefer the generic surface in new code;
/// this one is removed at the next major or when both Dashers
/// migrate, whichever is first (#102).
///
/// This uses the build's bundled registry snapshot and requires no engine or network
/// connection. Caller must free the returned string with [`tts_free_string`].
/// Returns null on failure, including builds without the `sherpaonnx` feature.
/// Read the global error with [`tts_get_last_error_detail_json`] and a null context.
#[no_mangle]
pub extern "C" fn tts_get_sherpa_models_json() -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(feature = "sherpaonnx")]
        {
            // The registry snapshot, enriched with two wrapper-computed
            // fields per model (#92): `g2p_enabled` — true when this
            // build can phonemize the model's language from a validated
            // VoiceGarden bundle (#82: the `sherpa-g2p` feature AND a
            // validated allowlist row); `readiness` — the installer's
            // question (ready / needs_bundle / needs_assets:* /
            // unverified / blocked:<reason>, see sherpa_catalog).
            // Download surfaces (Dasher's catalog decodes snake_case →
            // `g2pEnabled`/`readiness`) consult these instead of
            // re-implementing the gates; unknown fields are ignored by
            // older consumers, so the shape is additive.
            let Ok(mut registry) =
                serde_json::from_str::<serde_json::Value>(sherpa_onnx_models::MODELS_JSON)
            else {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::EngineFailure,
                    Some("sherpaonnx"),
                    None,
                    "The embedded Sherpa-ONNX model registry is not valid JSON",
                ));
                return ptr::null_mut();
            };
            for (id, model) in sherpa_onnx_models::models() {
                let info = sherpa_registry_info(model);
                let enabled =
                    cfg!(feature = "sherpa-g2p") && crate::sherpa_lang::g2p_enabled_for(&info);
                let readiness = crate::sherpa_catalog::readiness_for(
                    &info,
                    model.sha256.as_deref().is_some_and(|s| !s.is_empty()),
                    model.deprecated,
                );
                // get_mut: never auto-vivify an entry if the JSON and
                // models() ever diverge (impossible today — same source
                // string — but the defensive form fails loudly instead)
                if let Some(entry) = registry.get_mut(id.as_str()) {
                    entry["g2p_enabled"] = serde_json::Value::Bool(enabled);
                    entry["readiness"] = serde_json::Value::String(readiness.clone());
                }
            }

            let Ok(json) = CString::new(registry.to_string()) else {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::EngineFailure,
                    Some("sherpaonnx"),
                    None,
                    "The enriched Sherpa-ONNX model registry contains an invalid NUL byte",
                ));
                return ptr::null_mut();
            };
            json.into_raw()
        }

        #[cfg(not(feature = "sherpaonnx"))]
        {
            set_error_detail(ErrorDetail::new(
                TtsErrorCode::EngineNotAvailable,
                Some("sherpaonnx"),
                None,
                "The Sherpa-ONNX model registry requires the sherpaonnx feature",
            ));
            ptr::null_mut()
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Provision (fetch when not cached, sha-verify) the VoiceGarden G2P
/// bundle for a Sherpa-ONNX model's language (#82), so installers can
/// make a non-English piper voice speak offline on first use. Returns
/// true when the bundle is present in the cache afterwards.
///
/// Requires the `sherpa-g2p` feature (false with an EngineNotAvailable
/// detail otherwise) and a model whose language has an allowlist row
/// — validated or published-but-unvalidated (false with a
/// ModelNotFound detail, plus a log line, otherwise). Unvalidated
/// rows provision on request (#206): the caller decides how to label
/// the voice; the download-offer gate (`g2pEnabled` in the catalogue)
/// stays validation-based. The cache honors
/// `VOICEGARDEN_LEXICON_DIR`; a cache miss downloads the bundle and
/// verifies the manifest sha256.
#[no_mangle]
pub extern "C" fn tts_provision_sherpa_g2p_bundle(model_id: *const c_char) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // sherpa-g2p does NOT imply sherpaonnx — every referenced item
        // lives under all(sherpaonnx, sherpa-g2p), so the working branch
        // needs the same pair (loop-review: g2p-alone stopped compiling)
        #[cfg(not(all(feature = "sherpaonnx", feature = "sherpa-g2p")))]
        {
            let _ = model_id;
            set_error_detail(ErrorDetail::new(
                TtsErrorCode::EngineNotAvailable,
                Some("sherpa-g2p"),
                None,
                "G2P bundle provisioning requires the sherpaonnx and \
                 sherpa-g2p features",
            ));
            false
        }
        #[cfg(all(feature = "sherpaonnx", feature = "sherpa-g2p"))]
        {
            use std::ffi::CStr;
            if model_id.is_null() {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::InvalidConfiguration,
                    Some("sherpa-g2p"),
                    None,
                    "model_id must be a valid C string",
                ));
                return false;
            }
            // SAFETY: the caller passes a NUL-terminated C string.
            let id = unsafe { CStr::from_ptr(model_id) }
                .to_string_lossy()
                .into_owned();
            let Some((_, model)) = sherpa_onnx_models::models()
                .iter()
                .find(|(mid, _)| **mid == id)
            else {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::ModelNotFound,
                    Some("sherpa-g2p"),
                    None,
                    "model id not found in the Sherpa-ONNX registry",
                ));
                return false;
            };
            let info = sherpa_registry_info(model);
            // Row presence, not validation (#206): published-but-
            // unvalidated bundles (ku/tn) provision on request so
            // external provisioners can offer those voices with an
            // unverified label; the catalogue's g2pEnabled/readiness
            // keep the validated distinction visible, and the model
            // installer applies the same row-presence rule.
            let Some(bundle) = crate::sherpa_lang::provisionable_bundle_for_model(&info) else {
                eprintln!("sherpa-g2p: no G2P bundle row for model '{id}' — cannot provision");
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::ModelNotFound,
                    Some("sherpa-g2p"),
                    None,
                    "no G2P bundle for this model's language",
                ));
                return false;
            };
            match crate::sherpa_g2p::provision_bundle(bundle.archive, bundle.key) {
                Ok(dir) => {
                    // visible confirmation for installer logs
                    eprintln!(
                        "sherpa: G2P bundle '{}' provisioned at {}{}",
                        bundle.key,
                        dir.display(),
                        if bundle.validated {
                            ""
                        } else {
                            " (unvalidated locale)"
                        }
                    );
                    true
                }
                Err(e) => {
                    set_error_detail(ErrorDetail::new(
                        TtsErrorCode::NetworkError,
                        Some("sherpa-g2p"),
                        None,
                        format!("provisioning bundle '{}': {e}", bundle.key).as_str(),
                    ));
                    false
                }
            }
        }
    }))
    .unwrap_or(false)
}

/// Read-only query (#215): can [`tts_provision_sherpa_g2p_bundle`]
/// provision a bundle for this model? True when the model's language
/// has a provisionable allowlist row (validated or
/// published-but-unvalidated). No network, no state change — lets
/// installers tell provisionable locales (ku/tn/vi) from rowless
/// ones (et/ga/…) before offering a download.
///
/// # Safety
///
/// `model_id` must be a valid null-terminated C string or null.
#[no_mangle]
pub extern "C" fn tts_can_provision_sherpa_g2p_bundle(model_id: *const c_char) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(all(feature = "sherpaonnx", feature = "sherpa-g2p")))]
        {
            let _ = model_id;
            false
        }
        #[cfg(all(feature = "sherpaonnx", feature = "sherpa-g2p"))]
        {
            use std::ffi::CStr;
            if model_id.is_null() {
                return false;
            }
            // SAFETY: the caller passes a NUL-terminated C string.
            let id = unsafe { CStr::from_ptr(model_id) }
                .to_string_lossy()
                .into_owned();
            let Some((_, model)) = sherpa_onnx_models::models()
                .iter()
                .find(|(mid, _)| **mid == id)
            else {
                return false;
            };
            let info = sherpa_registry_info(model);
            crate::sherpa_lang::provisionable_bundle_for_model(&info).is_some()
        }
    }))
    .unwrap_or(false)
}

/// Provision the upstream eSpeak NG base data (voice dictionaries
/// and phoneme tables) into the lexicon cache, verified against the
/// release SHA256SUMS. The data is GPL-3.0-or-later and loaded
/// separately — never embedded in the binary. After this returns
/// true, the native `espeak-ng` engine works without a `dataPath`
/// credential. Idempotent: a stamp-verified copy is reused.
///
/// # Safety
/// No pointers; safe to call from any thread (network + disk I/O).
#[no_mangle]
pub extern "C" fn tts_provision_espeak_data() -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(all(
            feature = "espeak-ng",
            any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "ios",
                target_os = "android"
            )
        )))]
        {
            set_error_detail(ErrorDetail::new(
                TtsErrorCode::EngineNotAvailable,
                Some("espeak-ng"),
                None,
                "eSpeak data provisioning requires the espeak-ng feature",
            ));
            false
        }
        #[cfg(all(
            feature = "espeak-ng",
            any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "ios",
                target_os = "android"
            )
        ))]
        {
            match crate::espeak_data::provision_base_data() {
                Ok(dir) => {
                    eprintln!("sherpa: eSpeak NG data provisioned at {}", dir.display());
                    true
                }
                Err(e) => {
                    set_error_detail(ErrorDetail::new(
                        TtsErrorCode::NetworkError,
                        Some("espeak-ng"),
                        None,
                        format!("provisioning eSpeak data: {e}").as_str(),
                    ));
                    false
                }
            }
        }
    }))
    .unwrap_or(false)
}

/// Is eSpeak base data with a provision stamp already present in
/// the lexicon cache? No network, no state change. (Hand-placed
/// data without a stamp is usable by the engine but does not count
/// as provisioned.)
#[no_mangle]
pub extern "C" fn tts_espeak_data_provisioned() -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(all(
            feature = "espeak-ng",
            any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "ios",
                target_os = "android"
            )
        )))]
        {
            false
        }
        #[cfg(all(
            feature = "espeak-ng",
            any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "ios",
                target_os = "android"
            )
        ))]
        {
            crate::espeak_data::base_data_stamp_present()
        }
    }))
    .unwrap_or(false)
}

/// Provision a voicegarden-lexicons bundle by its exact bundle key
/// (`"en"`, `"gu"`, `"eng-US"`, …), trying the base manifest then
/// the expanded one. For consumers (e.g. the native eSpeak engine's
/// lexicon-dict overlay) that need a bundle without a sherpa model
/// to key off. Downloads and sha256-verifies on a cache miss.
///
/// # Safety
///
/// `key` must be a valid null-terminated C string or null.
#[no_mangle]
pub extern "C" fn tts_provision_lexicon_bundle(key: *const c_char) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(not(all(feature = "sherpaonnx", feature = "sherpa-g2p")))]
        {
            let _ = key;
            set_error_detail(ErrorDetail::new(
                TtsErrorCode::EngineNotAvailable,
                Some("sherpa-g2p"),
                None,
                "lexicon bundle provisioning requires the sherpaonnx and \
                 sherpa-g2p features",
            ));
            false
        }
        #[cfg(all(feature = "sherpaonnx", feature = "sherpa-g2p"))]
        {
            use std::ffi::CStr;
            if key.is_null() {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::InvalidConfiguration,
                    Some("sherpa-g2p"),
                    None,
                    "key must be a valid C string",
                ));
                return false;
            }
            // SAFETY: the caller passes a NUL-terminated C string.
            let key = unsafe { CStr::from_ptr(key) }
                .to_string_lossy()
                .into_owned();
            match crate::sherpa_g2p::provision_bundle(crate::sherpa_lang::Archive::Base, &key)
                .or_else(|_| {
                    crate::sherpa_g2p::provision_bundle(crate::sherpa_lang::Archive::Expanded, &key)
                }) {
                Ok(dir) => {
                    eprintln!(
                        "sherpa: lexicon bundle '{key}' provisioned at {}",
                        dir.display()
                    );
                    true
                }
                Err(e) => {
                    set_error_detail(ErrorDetail::new(
                        TtsErrorCode::NetworkError,
                        Some("sherpa-g2p"),
                        None,
                        format!("provisioning lexicon bundle '{key}': {e}").as_str(),
                    ));
                    false
                }
            }
        }
    }))
    .unwrap_or(false)
}

// ════════════════════════════════════════════════════════════════════
// Engine-agnostic local-model management (#102 Phase 1)
//
// One catalogue, one availability vocabulary, one install path for
// every local engine compiled into the build. No engine names in the
// semantics: `engine_id` selects a source (null = every compiled-in
// local engine for catalogues; required for install/uninstall/dir).
// The sherpa-named registry symbols above are the compatibility shim
// — this surface subsumes them (see the deprecation note on
// tts_get_sherpa_models_json).
// ════════════════════════════════════════════════════════════════════

/// Map an install failure onto the error-detail surface.
fn install_error_detail(engine: &str, e: &crate::local_models::InstallError) -> ErrorDetail {
    use crate::local_models::InstallError as IE;
    let code = match &e {
        IE::ModelNotFound => TtsErrorCode::ModelNotFound,
        IE::Network(_)
        | IE::CorruptArchive(_)
        | IE::ChecksumMismatch { .. }
        | IE::PronunciationBundle(_) => {
            // retryable: the verified staging is retained; a retry
            // re-attempts only the failed part (#106)
            TtsErrorCode::NetworkError
        }
        IE::InsufficientDisk(..) | IE::UnsupportedUrl(_) | IE::Gated(_) => {
            TtsErrorCode::InvalidConfiguration
        }
        IE::InstallInProgress | IE::Cancelled | IE::Io(..) | IE::InUse(_) => {
            TtsErrorCode::EngineFailure
        }
    };
    let msg = e.to_string();
    ErrorDetail::new(code, Some(engine), None, &msg)
}

/// The local-model catalogue as a JSON array (entries carry install
/// state + unified `availability`; `engine_id` null = every compiled-in
/// local engine). Caller frees with [`tts_free_string`]. An empty
/// array (no local engines compiled in, or an engine with an empty
/// catalogue) is SUCCESS, not an error.
///
/// # Safety
/// `engine_id` must be a valid null-terminated C string, or NULL.
#[no_mangle]
pub extern "C" fn tts_models_json(engine_id: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let engine = optional_cstr(engine_id);
        let entries: Vec<serde_json::Value> = crate::local_models::sources()
            .iter()
            .filter(|s| engine.as_deref().is_none_or(|e| s.engine_id() == e))
            .flat_map(|s| s.list())
            .map(|e| e.to_json())
            .collect();
        CString::new(serde_json::Value::Array(entries).to_string())
            .unwrap_or_default()
            .into_raw()
    }))
    .unwrap_or(ptr::null_mut())
}

/// One catalogue entry as a JSON object, or NULL (+ error detail) when
/// the id is unknown to the given engine / any compiled-in engine.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings (`engine_id`
/// may be NULL to search every compiled-in engine).
#[no_mangle]
pub extern "C" fn tts_model_info_json(
    engine_id: *const c_char,
    model_id: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(model) = required_cstr(model_id, "model_id") else {
            return ptr::null_mut();
        };
        let source = crate::local_models::find_source(optional_cstr(engine_id).as_deref(), &model)
            .map_err(|e| install_error_detail("local-models", &e));
        match source {
            Ok(source) if source.entry(&model).is_none() => {
                set_error_detail(ErrorDetail::new(
                    TtsErrorCode::ModelNotFound,
                    Some(source.engine_id()),
                    None,
                    "model id not in this engine's catalogue",
                ));
                ptr::null_mut()
            }
            Ok(source) => {
                let e = source.entry(&model).expect("checked above");
                match CString::new(e.to_json().to_string()) {
                    Ok(s) => s.into_raw(),
                    Err(_) => ptr::null_mut(),
                }
            }
            Err(detail) => {
                set_error_detail(detail);
                ptr::null_mut()
            }
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Install progress callback: overall fraction 0.0..=1.0, a stage name
/// (`download`, `verify`, `extract`, `post-install`, `done`), and the
/// caller's userdata pointer. Fires on the installing thread.
///
/// `stage` is a NUL-terminated UTF-8 C string (`download`, `verify`,
/// `extract`, `post-install` or `done`) valid only for the duration of
/// the call — read it with a strlen-based decoder (`strlen`,
/// `Marshal.PtrToStringUTF8`, `String(cString:)`, ctypes `c_char_p`,
/// koffi `const char *`); no length is supplied.
pub type CInstallProgress = Option<unsafe extern "C" fn(f64, *const c_char, *mut std::ffi::c_void)>;
/// Cancellation probe; called between chunks/entries on the
/// installing thread. True aborts the install.
pub type CInstallCancelled = Option<unsafe extern "C" fn(*mut std::ffi::c_void) -> bool>;

/// Hand a progress event to a C callback with the stage as a
/// NUL-terminated C string.
///
/// The pipeline's stage labels are Rust `&str` literals — length-delimited
/// with no terminator. Passing `as_ptr()` straight through made every
/// binding's strlen-based decoder run on into adjacent rodata, so .NET saw
/// labels like `downloadverify` (#158). The `CString` copy is owned here
/// and outlives the callback.
fn invoke_install_progress(
    cb: unsafe extern "C" fn(f64, *const c_char, *mut std::ffi::c_void),
    frac: f64,
    stage: &str,
    userdata: *mut std::ffi::c_void,
) {
    let c_stage = safe_cstring(stage);
    // SAFETY: the caller's callback is sound for the duration of
    // tts_model_install (its documented contract); `c_stage` is alive
    // for this call and NUL-terminated.
    unsafe { cb(frac, c_stage.as_ptr(), userdata) };
}

/// Install a model: verify → fetch (resumable `.part`, sha256, magic
/// bytes, size floor) → extract → engine post-install (e.g. the G2P
/// bundle) → atomic swap → neutral `.installed` manifest.
///
/// Synchronous on the CALLER'S thread; progress/cancel callbacks fire
/// on that same thread; ONE install per process (a concurrent call
/// fails fast). `TTS_MODELS_DIR` relocates the models directory.
///
/// # Safety
/// All pointers must be valid null-terminated C strings; the callbacks
/// (optional) must be sound for the duration of the call; `userdata`
/// is passed through untouched. The progress callback's stage pointer
/// is a NUL-terminated string valid only for the duration of that
/// callback invocation.
#[no_mangle]
pub extern "C" fn tts_model_install(
    engine_id: *const c_char,
    model_id: *const c_char,
    progress: CInstallProgress,
    cancelled: CInstallCancelled,
    userdata: *mut std::ffi::c_void,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = required_cstr(engine_id, "engine_id") else {
            return false;
        };
        let Some(model) = required_cstr(model_id, "model_id") else {
            return false;
        };
        let source = match crate::local_models::find_source(Some(&engine), &model) {
            Ok(s) => s,
            Err(e) => {
                set_error_detail(install_error_detail(&engine, &e));
                return false;
            }
        };
        if source.entry(&model).is_none() {
            set_error_detail(ErrorDetail::new(
                TtsErrorCode::ModelNotFound,
                Some(&engine),
                None,
                "model id not in this engine's catalogue",
            ));
            return false;
        }
        let prog = |frac: f64, stage: &str| {
            if let Some(cb) = progress {
                invoke_install_progress(cb, frac, stage, userdata);
            }
        };
        let cancel = || {
            cancelled.is_some_and(|cb| {
                // SAFETY: same contract as the progress callback
                unsafe { cb(userdata) }
            })
        };
        match source.install(&model, &prog, &cancel) {
            Ok(()) => true,
            Err(e) => {
                set_error_detail(install_error_detail(&engine, &e));
                false
            }
        }
    }))
    .unwrap_or(false)
}

/// Adopt an EXISTING model directory at the engine's
/// `models_dir/<model_id>` as an installed model (#106): the engine
/// validates the files it needs to load the model and writes the
/// neutral `.installed` manifest from the registry digest. For apps
/// migrating their own model layouts (the app moves its verified
/// files into place first; its own verification markers stay the
/// app's). Model ids are preserved, so saved voice selections keep
/// resolving.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub extern "C" fn tts_model_adopt(engine_id: *const c_char, model_id: *const c_char) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = required_cstr(engine_id, "engine_id") else {
            return false;
        };
        let Some(model) = required_cstr(model_id, "model_id") else {
            return false;
        };
        match crate::local_models::find_source(Some(&engine), &model) {
            Ok(source) => match source.adopt(&model) {
                Ok(()) => true,
                Err(e) => {
                    set_error_detail(install_error_detail(&engine, &e));
                    false
                }
            },
            Err(e) => {
                set_error_detail(install_error_detail(&engine, &e));
                false
            }
        }
    }))
    .unwrap_or(false)
}

/// Remove an installed model (files + neutral `.installed` manifest).
/// On Windows a live engine holding the files fails with an `InUse`
/// detail rather than corrupting anything.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub extern "C" fn tts_model_uninstall(engine_id: *const c_char, model_id: *const c_char) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = required_cstr(engine_id, "engine_id") else {
            return false;
        };
        let Some(model) = required_cstr(model_id, "model_id") else {
            return false;
        };
        match crate::local_models::find_source(Some(&engine), &model) {
            Ok(source) => match source.uninstall(&model) {
                Ok(()) => true,
                Err(e) => {
                    set_error_detail(install_error_detail(&engine, &e));
                    false
                }
            },
            Err(e) => {
                set_error_detail(install_error_detail(&engine, &e));
                false
            }
        }
    }))
    .unwrap_or(false)
}

/// The engine's models directory as a filesystem path string (UTF-8;
/// `TTS_MODELS_DIR` override honored). NULL + error detail when the
/// engine is not compiled in.
///
/// # Safety
/// `engine_id` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_models_dir(engine_id: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = required_cstr(engine_id, "engine_id") else {
            return ptr::null_mut();
        };
        if let Ok(source) = crate::local_models::find_source(Some(&engine), "") {
            if let Ok(s) = CString::new(source.models_dir().to_string_lossy().into_owned()) {
                return s.into_raw();
            }
            return ptr::null_mut();
        }
        set_error_detail(ErrorDetail::new(
            TtsErrorCode::EngineNotAvailable,
            Some(&engine),
            None,
            "no local-model source for this engine id in this build",
        ));
        ptr::null_mut()
    }))
    .unwrap_or(ptr::null_mut())
}

/// Case-insensitive substring search over every compiled-in catalogue
/// (id, name, language codes and names). `limit` <= 0 means 50.
///
/// # Safety
/// `query` must be a valid null-terminated C string.
#[no_mangle]
pub extern "C" fn tts_search_models_json(query: *const c_char, limit: i32) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(query) = required_cstr(query, "query") else {
            return ptr::null_mut();
        };
        let needle = query.to_lowercase();
        let limit = if limit <= 0 { 50 } else { limit as usize };
        let hits: Vec<serde_json::Value> = crate::local_models::sources()
            .iter()
            .flat_map(|s| s.list())
            .filter(|e| {
                e.id.to_lowercase().contains(&needle)
                    || e.name.to_lowercase().contains(&needle)
                    || e.languages.iter().any(|(c, n)| {
                        c.to_lowercase().contains(&needle) || n.to_lowercase().contains(&needle)
                    })
            })
            .take(limit)
            .map(|e| e.to_json())
            .collect();
        match CString::new(serde_json::Value::Array(hits).to_string()) {
            Ok(s) => s.into_raw(),
            Err(_) => ptr::null_mut(),
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// The ctx-free installed-voice catalogue: every INSTALLED local
/// model flattened into speakable voices — `engine`, `model`,
/// `voice`, `name`, `languages`. No credentials in the payload; pair
/// with [`tts_create_for_model`]. A UI's whole flow: list → pick →
/// create → set voice → speak.
#[no_mangle]
pub extern "C" fn tts_installed_voice_catalog_json() -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let voices: Vec<serde_json::Value> = crate::local_models::sources()
            .iter()
            .flat_map(|s| s.voices())
            .map(|v| v.to_json())
            .collect();
        match CString::new(serde_json::Value::Array(voices).to_string()) {
            Ok(s) => s.into_raw(),
            Err(_) => ptr::null_mut(),
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Create an engine context for a catalogued model — the credentials
/// format stays private to the wrapper (#102 F5). The model must be
/// installed (or the engine's default lookup applies, same as
/// `tts_create` with `{"modelId": ...}`).
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub extern "C" fn tts_create_for_model(
    engine_id: *const c_char,
    model_id: *const c_char,
) -> *mut tts_ctx {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = required_cstr(engine_id, "engine_id") else {
            return ptr::null_mut();
        };
        let Some(model) = required_cstr(model_id, "model_id") else {
            return ptr::null_mut();
        };
        // reuse the tts_create path wholesale: same ctx, same error
        // details — only the credentials construction differs
        let creds = serde_json::json!({ "modelId": model }).to_string();
        let (Ok(engine_c), Ok(creds_c)) = (CString::new(engine.as_str()), CString::new(creds))
        else {
            set_error("engine/model id contains a NUL byte");
            return ptr::null_mut();
        };
        tts_create_inner(engine_c.as_ptr(), creds_c.as_ptr())
    }))
    .unwrap_or(ptr::null_mut())
}

/// NULL-tolerant C-string reader.
fn optional_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller contract — a valid NUL-terminated C string
    Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// Required C-string reader that records the error detail on NULL.
fn required_cstr(ptr: *const c_char, name: &str) -> Option<String> {
    if ptr.is_null() {
        let msg = format!("{name} must be a valid NUL-terminated C string");
        set_error_detail(ErrorDetail::new(
            TtsErrorCode::InvalidConfiguration,
            None,
            None,
            &msg,
        ));
        return None;
    }
    optional_cstr(ptr)
}

/// Verify the context's credentials with an explicit "unverified"
/// state (GH #69).
///
/// Returns:
/// - `1` — **Verified**: an authenticated check (or validated local
///   setup) succeeded.
/// - `0` — **Rejected**: the provider refused the credentials.
/// - `2` — **Unverified**: no authenticated check is possible (static
///   voice catalog, zero-credential engine, offline engine).
///   Enumerating voices alone never turns this into Verified.
/// - `-1` — the check itself failed (e.g. required field missing,
///   network unreachable); the detail is available from
///   [`tts_get_last_error_detail_json`] with a stable code —
///   `MissingConfiguration` carries the offending `fieldKey`.
///
/// # Safety
///
/// `ctx` must be a valid pointer from [`tts_create`].
#[no_mangle]
pub extern "C" fn tts_check_credentials(ctx: *mut tts_ctx) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tts_check_credentials_inner(ctx)
    }))
    .unwrap_or(-1)
}

fn tts_check_credentials_inner(ctx: *mut tts_ctx) -> i32 {
    use crate::engine::CredentialCheck;
    if ctx.is_null() {
        set_error("tts_check_credentials: ctx is null");
        return -1;
    }
    let ctx_ref = unsafe { &*ctx };
    let engine_id = ctx_ref.engine.engine_id();

    // Malformed credentials JSON is a configuration error, not a
    // missing field (GH #69): a user who pasted broken JSON containing
    // subscriptionKey must not be told to "fill in subscriptionKey".
    let raw = ctx_ref.credentials_json.trim();
    if !raw.is_empty() && serde_json::from_str::<serde_json::Value>(raw).is_err() {
        set_ctx_error(
            ctx_ref,
            ErrorDetail::new(
                TtsErrorCode::InvalidConfiguration,
                Some(engine_id),
                None,
                format!("{engine_id}: credentials are not valid JSON"),
            ),
        );
        return -1;
    }

    // Required-field pre-validation: report the exact missing field
    // before touching the network (GH #69 acceptance: "missing input").
    let creds = factory::parse_credentials(&ctx_ref.credentials_json);
    if let Some(field) = crate::engine_schema::first_missing_required_field(engine_id, &creds) {
        set_ctx_error(
            ctx_ref,
            ErrorDetail::new(
                TtsErrorCode::MissingConfiguration,
                Some(engine_id),
                Some(&field),
                format!("{engine_id}: required setting '{field}' is missing"),
            ),
        );
        return -1;
    }

    match ctx_ref.engine.check_credentials_status() {
        Ok(CredentialCheck::Verified) => 1,
        Ok(CredentialCheck::Rejected) => 0,
        Ok(CredentialCheck::Unverified) => 2,
        Err(e) => {
            set_ctx_error(
                ctx_ref,
                ErrorDetail::from_engine_message(Some(engine_id), &e.to_string()),
            );
            -1
        }
    }
}
/// Pause in-progress speech.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_pause(ctx: *mut tts_ctx) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        let _ = ctx_ref.engine.pause();
    }));
}

/// Resume paused speech.
///
/// # Safety
/// `ctx` must be valid.
#[no_mangle]
pub extern "C" fn tts_resume(ctx: *mut tts_ctx) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let ctx_ref = unsafe { &*ctx };
        let _ = ctx_ref.engine.resume();
    }));
}

/// Synthesize text to audio bytes without playback.
/// Writes a heap-allocated buffer to `*out_bytes` and its length to `*out_len`.
/// Caller must free with [`tts_free_bytes`].
/// Returns 0 on success, -1 on failure.
///
/// # Safety
/// `ctx` must be valid. `out_bytes` and `out_len` must be non-null.
#[no_mangle]
pub extern "C" fn tts_synth_to_bytes(
    ctx: *mut tts_ctx,
    text: *const c_char,
    out_bytes: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    synth_to_buffer(ctx, text, out_bytes, out_len, false)
}

/// Synthesize text to a playable WAV file without starting playback.
/// Supported by cloud and Sherpa-ONNX engines. Writes a heap-allocated
/// buffer to `*out_bytes` and its length to `*out_len`.
/// Caller must free with [`tts_free_bytes`].
/// Returns 0 on success, -1 on failure.
///
/// # Safety
/// `ctx` must be valid. `out_bytes` and `out_len` must be non-null.
#[no_mangle]
pub extern "C" fn tts_synth_to_wav(
    ctx: *mut tts_ctx,
    text: *const c_char,
    out_bytes: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    synth_to_buffer(ctx, text, out_bytes, out_len, true)
}

fn synth_to_buffer(
    ctx: *mut tts_ctx,
    text: *const c_char,
    out_bytes: *mut *mut u8,
    out_len: *mut usize,
    wav: bool,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() || text.is_null() || out_bytes.is_null() || out_len.is_null() {
            return -1;
        }
        let ctx_ref = unsafe { &*ctx };
        let text_str = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        let voice = ctx_ref
            .voice_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let rate = *ctx_ref
            .rate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pitch = *ctx_ref
            .pitch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let volume = *ctx_ref
            .volume
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let engine = &ctx_ref.engine;
        let result = if wav {
            engine.synth_to_wav(&text_str, voice.as_deref(), rate, pitch, volume)
        } else {
            engine.synth_to_bytes(&text_str, voice.as_deref(), rate, pitch, volume)
        };
        match result {
            Ok(data) => {
                if data.is_empty() {
                    unsafe {
                        *out_bytes = ptr::null_mut();
                        *out_len = 0;
                    }
                    return 0;
                }
                let len = data.len();
                let Ok(layout) = std::alloc::Layout::array::<u8>(len) else {
                    set_error(&format!("Audio buffer too large: {len} bytes"));
                    return -1;
                };
                let ptr = unsafe { std::alloc::alloc(layout) };
                unsafe {
                    ptr::copy_nonoverlapping(data.as_ptr(), ptr, len);
                    *out_bytes = ptr;
                    *out_len = len;
                }
                0
            }
            Err(e) => {
                set_ctx_error(
                    ctx_ref,
                    ErrorDetail::from_engine_message(Some(engine.engine_id()), &e.to_string()),
                );
                -1
            }
        }
    }))
    .unwrap_or(-1)
}

/// Free a buffer returned by [`tts_synth_to_bytes`] or [`tts_synth_to_wav`].
///
/// # Safety
/// `bytes` must be from one of these functions with the matching `len`.
#[no_mangle]
pub extern "C" fn tts_free_bytes(bytes: *mut u8, len: usize) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if bytes.is_null() || len == 0 {
            return;
        }
        let Ok(layout) = std::alloc::Layout::array::<u8>(len) else {
            return;
        };
        unsafe {
            std::alloc::dealloc(bytes, layout);
        }
    }));
}

#[cfg(test)]
mod poison_tests {
    use super::*;

    #[test]
    fn poisoned_lock_does_not_break_subsequent_ffi_calls() {
        // The FFI-reachable poison-recovery path: poison LAST_ERROR
        // deliberately, then verify set_error (a write) and
        // tts_get_last_error (an FFI read) both still work instead of
        // panicking across the boundary.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = LAST_ERROR.lock().unwrap();
            panic!("deliberate poison");
        }));
        assert!(LAST_ERROR.is_poisoned());

        set_error("still alive");
        let p = tts_get_last_error(std::ptr::null_mut());
        assert!(
            !p.is_null(),
            "error must be readable through a poisoned lock"
        );
        let msg = unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy();
        assert_eq!(msg, "still alive");

        // Reset for other tests: clear the value AND the poison flag
        // (into_inner recovery alone would leave the flag set).
        *LAST_ERROR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        LAST_ERROR.clear_poison();
    }
}

/// #158 regression: the install-progress stage crosses the C ABI as a
/// NUL-terminated string. Every binding decodes the pointer with a
/// strlen-based reader (`Marshal.PtrToStringUTF8`, `String(cString:)`,
/// ctypes `c_char_p`, koffi `const char *`), so the callback below
/// does the same — `CStr::from_ptr` with no length.
#[cfg(test)]
mod install_progress_tests {
    use super::*;
    use std::sync::Mutex;

    /// The sink the callback writes into, reached through `userdata`
    /// exactly as a C consumer would.
    type Sink = Mutex<Vec<(f64, String)>>;

    /// `userdata` pointing at a sink (the `*const` → `*mut` cast is the
    /// usual C idiom for an opaque context the callee only reads through).
    fn userdata(sink: &Sink) -> *mut std::ffi::c_void {
        std::ptr::from_ref(sink).cast_mut().cast()
    }

    unsafe extern "C" fn record(frac: f64, stage: *const c_char, ud: *mut std::ffi::c_void) {
        assert!(!stage.is_null(), "stage pointer must never be null");
        // strlen-based decode — reads until the terminator, nothing else
        let label = unsafe { CStr::from_ptr(stage) }
            .to_string_lossy()
            .into_owned();
        let sink = unsafe { &*(ud as *const Sink) };
        sink.lock().unwrap().push((frac, label));
    }

    /// The documented stage set, in pipeline order with a sample fraction
    /// each. `CInstallProgress`'s doc comment is the contract; this is
    /// the same list.
    const DOCUMENTED_STAGES: [(f64, &str); 5] = [
        (0.0, "download"),
        (0.25, "verify"),
        (0.5, "extract"),
        (0.75, "post-install"),
        (1.0, "done"),
    ];

    fn expected_labels() -> Vec<(f64, String)> {
        DOCUMENTED_STAGES
            .iter()
            .map(|(f, s)| (*f, (*s).to_string()))
            .collect()
    }

    #[test]
    fn stage_labels_arrive_as_exact_nul_terminated_c_strings() {
        let sink = Sink::new(Vec::new());
        let ud = userdata(&sink);
        for (frac, stage) in DOCUMENTED_STAGES {
            invoke_install_progress(record, frac, stage, ud);
        }
        // label AND fraction arrive untouched — no trailing rodata
        assert_eq!(sink.into_inner().unwrap(), expected_labels());
    }

    /// The deterministic reproduction of the reported symptom: the
    /// `&str` handed to the trampoline is a sub-slice of a longer
    /// buffer whose next bytes are NOT a NUL. A bare `as_ptr()` makes
    /// the callback read past the label ("downloadGARBAGE…"); the
    /// `CString` copy stops the read at the slice's end.
    #[test]
    fn stage_slice_followed_by_non_nul_bytes_still_terminates_at_its_end() {
        let sink = Sink::new(Vec::new());
        let ud = userdata(&sink);
        for (frac, stage) in DOCUMENTED_STAGES {
            // the label, then bytes a strlen-based reader would happily
            // keep reading if the terminator were missing
            let buffer = format!("{stage}NEXT-LABEL-RODATA");
            let stage: &str = &buffer[..stage.len()];
            assert!(
                buffer.as_bytes()[stage.len()] != 0,
                "fixture: the byte after the slice must not be NUL"
            );
            invoke_install_progress(record, frac, stage, ud);
        }
        assert_eq!(
            sink.into_inner().unwrap(),
            expected_labels(),
            "a length-delimited slice must not leak the bytes after it"
        );
    }

    /// Interior NULs never occur in the pipeline's labels, but the
    /// trampoline must not panic across the ABI if one ever did —
    /// `safe_cstring` drops the NUL rather than truncating silently.
    #[test]
    fn stage_with_interior_nul_neither_panics_nor_truncates() {
        let sink = Sink::new(Vec::new());
        invoke_install_progress(record, 0.0, "down\0load", userdata(&sink));
        assert_eq!(sink.into_inner().unwrap()[0].1, "download");
    }

    /// Non-ASCII survives the round trip as UTF-8 (the contract says
    /// UTF-8, the decoders all assume it).
    #[test]
    fn stage_is_utf_8() {
        let sink = Sink::new(Vec::new());
        invoke_install_progress(record, 0.0, "téléchargement ✓", userdata(&sink));
        assert_eq!(sink.into_inner().unwrap()[0].1, "téléchargement ✓");
    }

    /// The trampoline is wired to the public ABI: `tts_model_install`'s
    /// callback type is the one the trampoline invokes.
    #[test]
    fn trampoline_matches_the_abi_callback_type() {
        let cb: unsafe extern "C" fn(f64, *const c_char, *mut std::ffi::c_void) = record;
        let progress: CInstallProgress = Some(cb);
        let sink = Sink::new(Vec::new());
        if let Some(cb) = progress {
            invoke_install_progress(cb, 1.0, "done", userdata(&sink));
        }
        assert_eq!(sink.into_inner().unwrap()[0], (1.0, "done".to_string()));
    }
}
