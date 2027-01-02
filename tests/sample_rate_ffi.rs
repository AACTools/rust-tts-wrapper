//! `tts_get_sample_rate`: the rate a host sizes its output from (#244).
//! Pure FFI — no synthesis, no network, no model files needed for the
//! non-live tests.

#![allow(clippy::all, clippy::pedantic)]
// Feature-skewed builds compile out the engine tests below; keep the
// shared helper and imports quiet when they are unused.
#![allow(dead_code, unused_imports)]

use rust_tts_wrapper::{tts_create, tts_destroy, tts_get_last_error, tts_get_sample_rate};
use std::ffi::{CStr, CString};

fn ctx_for(engine: &str, creds: &str) -> *mut rust_tts_wrapper::tts_ctx {
    let id = CString::new(engine).unwrap();
    let c = CString::new(creds).unwrap();
    let ctx = tts_create(id.as_ptr(), c.as_ptr());
    assert!(!ctx.is_null(), "tts_create({engine}) must succeed");
    ctx
}

#[test]
fn null_ctx_returns_zero_and_sets_the_global_error() {
    assert_eq!(tts_get_sample_rate(std::ptr::null_mut()), 0);
    let err = tts_get_last_error(std::ptr::null_mut());
    assert!(!err.is_null());
    let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy();
    assert!(msg.contains("tts_get_sample_rate"), "global error: {msg}");
}

/// The catalogue value before anything is loaded — a host can size its
/// converter from it with no model on disk (#244: these two voices were
/// listed at 16 kHz until sherpa-onnx-models 1.5.10).
#[cfg(feature = "sherpaonnx")]
#[test]
fn sherpa_reports_the_catalogue_rate_before_loading() {
    let ctx = ctx_for("sherpaonnx", r#"{"modelId":"icefall-en-ljspeech"}"#);
    assert_eq!(
        tts_get_sample_rate(ctx),
        22_050,
        "Matcha LJSpeech is 22.05 kHz"
    );
    tts_destroy(ctx);
    let ctx = ctx_for("sherpaonnx", r#"{"modelId":"piper-en_US-amy-low"}"#);
    assert_eq!(
        tts_get_sample_rate(ctx),
        16_000,
        "a voice that really is 16 kHz"
    );
    tts_destroy(ctx);
    let ctx = ctx_for("sherpaonnx", "{}");
    assert_eq!(tts_get_sample_rate(ctx), 0, "no model selected");
    tts_destroy(ctx);
}

/// Once loaded, the model's own rate — the same number the WAV header
/// carries. Needs the Matcha model on disk: `--ignored`.
#[cfg(feature = "sherpaonnx")]
#[test]
#[ignore = "live: needs icefall-en-ljspeech (and hifigan_v2.onnx) on disk"]
fn sherpa_reports_the_loaded_model_rate() {
    use rust_tts_wrapper::{tts_free_bytes, tts_synth_to_wav};
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    if !std::path::Path::new(&home)
        .join(".rust-tts-wrapper/sherpaonnx/icefall-en-ljspeech")
        .exists()
    {
        eprintln!("skipping: icefall-en-ljspeech is not installed");
        return;
    }
    let ctx = ctx_for("sherpaonnx", r#"{"modelId":"icefall-en-ljspeech"}"#);
    assert_eq!(
        tts_get_sample_rate(ctx),
        22_050,
        "before loading: the catalogue value"
    );
    let text = CString::new("Sample rate check.").unwrap();
    let mut buf: *mut u8 = std::ptr::null_mut();
    let mut len: usize = 0;
    let rc = tts_synth_to_wav(ctx, text.as_ptr(), &mut buf, &mut len);
    let err = tts_get_last_error(ctx);
    let detail = if err.is_null() {
        String::new()
    } else {
        // SAFETY: the runtime's own NUL-terminated string.
        unsafe { CStr::from_ptr(err) }
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(rc, 0, "synth_to_wav failed: {detail}");
    assert!(len > 44, "audio in the WAV");
    // SAFETY: `tts_synth_to_wav` returned `len` readable bytes at `buf`
    // (checked above to exceed the 44-byte header).
    let header = u32::from_le_bytes(
        unsafe { std::slice::from_raw_parts(buf.add(24), 4) }
            .try_into()
            .unwrap(),
    );
    tts_free_bytes(buf, len);
    assert_eq!(header, 22_050, "the WAV header carries the model's rate");
    assert_eq!(
        u32::try_from(tts_get_sample_rate(ctx)).unwrap(),
        header,
        "the accessor agrees with the header"
    );
    tts_destroy(ctx);
}

/// Cloud engines deliver whatever the provider returns: 0 in advance.
#[cfg(feature = "cloud")]
#[test]
fn cloud_cannot_say_in_advance() {
    let ctx = ctx_for("openai", r#"{"apiKey":"k"}"#);
    assert_eq!(tts_get_sample_rate(ctx), 0);
    tts_destroy(ctx);
}
