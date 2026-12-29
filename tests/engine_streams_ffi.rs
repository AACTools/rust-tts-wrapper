//! #237: `tts_engine_streams` — whether an engine hands audio to
//! `on_audio` during a request at a given rate/pitch (the answer a
//! no-audio watchdog needs). Pure FFI; no synthesis, no network.

#![allow(clippy::all, clippy::pedantic)]
// Feature-skewed builds compile out the engine tests below; keep the
// shared helpers quiet when they are unused.
#![allow(dead_code, unused_imports)]

use rust_tts_wrapper::{
    tts_create, tts_destroy, tts_engine_streams, tts_get_last_error, tts_set_on_audio,
    tts_set_on_boundary,
};
use std::ffi::{c_char, c_int, c_void, CStr, CString};

extern "C" fn audio_cb(_data: *const u8, _size: usize, _userdata: *mut c_void) {}
extern "C" fn boundary_cb(
    _word: *const c_char,
    _char_offset: c_int,
    _char_len: c_int,
    _start: f32,
    _end: f32,
    _estimated: c_int,
    _userdata: *mut c_void,
) {
}

fn ctx_for(engine: &str, creds: &str) -> *mut rust_tts_wrapper::tts_ctx {
    let id = CString::new(engine).unwrap();
    let c = CString::new(creds).unwrap();
    let ctx = tts_create(id.as_ptr(), c.as_ptr());
    assert!(!ctx.is_null(), "tts_create({engine}) must succeed");
    ctx
}

fn with_audio(ctx: *mut rust_tts_wrapper::tts_ctx) {
    tts_set_on_audio(ctx, Some(audio_cb), std::ptr::null_mut());
}

fn with_boundaries(ctx: *mut rust_tts_wrapper::tts_ctx) {
    tts_set_on_boundary(ctx, Some(boundary_cb), std::ptr::null_mut());
}

#[test]
fn null_ctx_returns_zero_and_sets_the_global_error() {
    assert_eq!(tts_engine_streams(std::ptr::null_mut(), 1.0, 1.0), 0);
    let err = tts_get_last_error(std::ptr::null_mut());
    assert!(!err.is_null());
    let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy();
    assert!(msg.contains("tts_engine_streams"), "global error: {msg}");
}

#[test]
#[cfg(feature = "sherpaonnx")]
fn sherpa_streams_at_every_rate_and_pitch_when_audio_is_registered() {
    let ctx = ctx_for("sherpaonnx", "{}");
    // Nothing is handed over without an audio callback (sherpa buffers
    // for playback instead).
    assert_eq!(tts_engine_streams(ctx, 1.0, 1.0), 0);
    with_audio(ctx);
    // sherpa applies rate in the model and pitch per sentence batch,
    // so audio is delivered before the whole utterance is done.
    for (rate, pitch) in [(1.0, 1.0), (1.8, 1.0), (1.0, 0.7), (0.5, 1.6)] {
        assert_eq!(
            tts_engine_streams(ctx, rate, pitch),
            1,
            "sherpa streams at rate {rate} pitch {pitch}"
        );
    }
    with_boundaries(ctx);
    assert_eq!(tts_engine_streams(ctx, 2.0, 0.8), 1);
    tts_destroy(ctx);
}

#[test]
#[cfg(feature = "cloud")]
fn cloud_answers_follow_the_provider_and_registration() {
    let answers = |engine: &str, creds: &str, audio: bool, boundaries: bool| -> u32 {
        let ctx = ctx_for(engine, creds);
        if audio {
            with_audio(ctx);
        }
        if boundaries {
            with_boundaries(ctx);
        }
        let a = u32::try_from(tts_engine_streams(ctx, 1.0, 1.0)).expect("0 or 1");
        tts_destroy(ctx);
        a
    };
    // Body-streaming providers: live with an audio callback.
    assert_eq!(answers("openai", r#"{"apiKey":"k"}"#, true, false), 1);
    assert_eq!(answers("openai", r#"{"apiKey":"k"}"#, false, false), 0);
    // WebSocket providers: live with an audio callback.
    assert_eq!(answers("edge", "{}", true, false), 1);
    assert_eq!(
        answers(
            "azure",
            r#"{"subscriptionKey":"k","region":"w"}"#,
            true,
            true
        ),
        1
    );
    // JSON-document providers: never during the request.
    assert_eq!(answers("gemini", r#"{"apiKey":"k"}"#, true, false), 0);
    assert_eq!(answers("google", r#"{"apiKey":"k"}"#, true, false), 0);
    // ElevenLabs: the timestamps variant only when boundaries are asked for.
    assert_eq!(answers("elevenlabs", r#"{"apiKey":"k"}"#, true, false), 1);
    assert_eq!(answers("elevenlabs", r#"{"apiKey":"k"}"#, true, true), 0);
}
