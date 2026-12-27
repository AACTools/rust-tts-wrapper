#![cfg(feature = "phonon")]
//! Live Phonon tests — no network in the test itself, but need the
//! checkpoint on disk (the engine downloads nothing). `#[ignore]`-d so
//! feature builds without a model still test-compile. Run with:
//!
//! ```text
//! PHONON_MODEL=~/.cache/rust-tts-wrapper/phonon-31m-en \
//!     cargo test --features phonon --test phonon_live -- --ignored --nocapture
//! ```

use rust_tts_wrapper::factory::create_engine;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn creds() -> Option<String> {
    let model = std::env::var("PHONON_MODEL").ok()?;
    Some(serde_json::json!({ "modelPath": model, "language": "en" }).to_string())
}

/// Plain synthesis through the factory: non-empty 24 kHz PCM16 audio.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_synthesizes() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let engine = create_engine("phonon", &creds).expect("engine");
    let audio: Arc<std::sync::Mutex<Vec<u8>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let a = Arc::clone(&audio);
    engine
        .speak(
            "Hello from the Phonon engine.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                a.lock().map(|mut b| b.extend_from_slice(pcm)).ok();
            }),
            None,
            None,
        )
        .expect("synthesis");
    let bytes = audio.lock().map_or(0, |b| b.len());
    #[allow(clippy::cast_precision_loss)]
    let secs = bytes as f32 / 48_000.0;
    eprintln!("delivered {bytes} bytes ({secs:.2}s at 24 kHz)");
    assert!(
        bytes > 9_600,
        "expected > 0.2 s of audio, got {bytes} bytes"
    );
}

/// Native streaming: chunks arrive incrementally (more than one callback
/// for a sentence), unlike batch engines that deliver once at the end.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_streams_incrementally() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let engine = create_engine("phonon", &creds).expect("engine");
    let calls = Arc::new(AtomicUsize::new(0));
    let bytes = Arc::new(AtomicUsize::new(0));
    let (c, b) = (Arc::clone(&calls), Arc::clone(&bytes));
    engine
        .speak(
            "Streaming means the first chunk arrives before the last one is made.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                c.fetch_add(1, Ordering::Relaxed);
                b.fetch_add(pcm.len(), Ordering::Relaxed);
            }),
            None,
            None,
        )
        .expect("synthesis");
    eprintln!(
        "{} chunks, {} bytes",
        calls.load(Ordering::Relaxed),
        bytes.load(Ordering::Relaxed)
    );
    assert!(
        calls.load(Ordering::Relaxed) > 1,
        "expected incremental chunks, got {} callback(s)",
        calls.load(Ordering::Relaxed)
    );
}

/// Rate (#213 follow-up): a rate other than 1.0 is a pitch-preserving
/// stretch of the whole utterance — duration scales with ~1/rate — and
/// it switches live delivery to buffered: even with the `streaming`
/// credential the audio arrives at completion, not frame by frame.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_rate_stretches_and_forces_buffered_delivery() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let text = "Rate is a stretch of the whole utterance.";
    // (chunks, bytes, fraction of the call that remained when the
    // first chunk arrived)
    let measure = |creds: &str, rate: f32| -> (usize, usize, f64) {
        let engine = create_engine("phonon", creds).expect("engine");
        let calls = Arc::new(AtomicUsize::new(0));
        let bytes = Arc::new(AtomicUsize::new(0));
        let first = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
        let (c, b, f) = (Arc::clone(&calls), Arc::clone(&bytes), Arc::clone(&first));
        let start = std::time::Instant::now();
        engine
            .speak(
                text,
                None,
                rate,
                1.0,
                1.0,
                Some(&mut move |pcm: &[u8]| {
                    c.fetch_add(1, Ordering::Relaxed);
                    b.fetch_add(pcm.len(), Ordering::Relaxed);
                    f.lock()
                        .unwrap()
                        .get_or_insert_with(std::time::Instant::now);
                }),
                None,
                None,
            )
            .expect("synthesis");
        let end = std::time::Instant::now();
        let elapsed = end.duration_since(start).as_secs_f64();
        let remaining = end
            .duration_since(first.lock().unwrap().unwrap_or(end))
            .as_secs_f64();
        (
            calls.load(Ordering::Relaxed),
            bytes.load(Ordering::Relaxed),
            remaining / elapsed,
        )
    };
    let (_, base, _) = measure(&creds, 1.0);
    assert!(base > 24_000, "a second of audio at least: {base} bytes");
    let (_, fast, _) = measure(&creds, 1.5);
    #[allow(clippy::cast_precision_loss)]
    let ratio = fast as f64 / base as f64;
    assert!(
        (ratio - 1.0 / 1.5).abs() < 0.08,
        "rate 1.5 shortens to ~2/3: ratio {ratio:.3}"
    );
    // With `streaming` on, rate 1.0 delivers live: the first chunk
    // arrives while most of the generation is still to come. Rate 1.5
    // buffers the utterance (the stretch needs it whole), so nothing
    // arrives until generation is over — only the stretch and the
    // hand-over remain after the first chunk.
    let streaming = serde_json::json!({
        "modelPath": std::env::var("PHONON_MODEL").unwrap(),
        "language": "en",
        "streaming": "true"
    })
    .to_string();
    let (live_calls, _, live_remaining) = measure(&streaming, 1.0);
    let (_, buffered_bytes, buffered_remaining) = measure(&streaming, 1.5);
    assert!(live_calls > 1, "rate 1.0 streams: {live_calls} chunks");
    assert!(
        buffered_remaining < 0.2,
        "buffered: the first chunk lands at the end ({buffered_remaining:.2})"
    );
    // Relative, so a faster machine (shorter generation, same TTFB)
    // cannot flip it: live delivery starts well before buffered would.
    assert!(
        live_remaining > buffered_remaining + 0.1,
        "live starts earlier than buffered ({live_remaining:.2} vs {buffered_remaining:.2})"
    );
    #[allow(clippy::cast_precision_loss)]
    let buffered_ratio = buffered_bytes as f64 / base as f64;
    assert!(
        (buffered_ratio - 1.0 / 1.5).abs() < 0.08,
        "the buffered stretch keeps the duration: {buffered_bytes} bytes vs {base}"
    );
}

/// WAV output (#177): a RIFF header at the model's 24 kHz wrapping the
/// same PCM the streaming path delivers.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_wav_output() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let engine = create_engine("phonon", &creds).expect("engine");
    let wav = engine
        .synth_to_wav("Hello from the WAV path.", None, 1.0, 1.0, 1.0)
        .expect("wav synthesis");
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    // 24 kHz mono PCM16 in the fmt chunk
    let rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    assert_eq!(rate, 24_000, "the checkpoint's sample rate");
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    assert_eq!(channels, 1);
    assert!(wav.len() > 44 + 9_600, "audio after the header");
}

/// `get_voices`: every registered voice comes through with a well-formed
/// BCP-47 tag, a display name and the phonon provider.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_voices_carry_bcp47() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let engine = create_engine("phonon", &creds).expect("engine");
    let voices = engine.get_voices().expect("voices");
    eprintln!("{} voices", voices.len());
    assert!(!voices.is_empty(), "the checkpoint registers voices");
    let mut ids: Vec<&str> = voices.iter().map(|v| v.id.as_str()).collect();
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "voice ids unique");
    for v in &voices {
        assert_eq!(v.provider, "phonon");
        let lc = v.language_codes.first().expect("one language code");
        assert_eq!(lc.bcp47, "en", "configured language verbatim: {}", lc.bcp47);
        assert!(!lc.display.is_empty(), "display name for {}", lc.bcp47);
        assert_eq!(lc.iso639_3, "eng");
    }
}

/// SSML <phoneme> with IPA works when the P2G model is configured:
/// the IPA is respelled into the engine's orthography (the
/// ssml-phoneme middleware), so Phonon speaks the intended word.
#[test]
#[ignore = "needs PHONON_MODEL + P2G_MODEL (the ByT5 ONNX directory)"]
fn phonon_phoneme_ipa_is_respelled() {
    let Some(model) = std::env::var("PHONON_MODEL").ok() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let Ok(p2g) = std::env::var("P2G_MODEL") else {
        eprintln!("P2G_MODEL not set; skipping");
        return;
    };
    let creds = serde_json::json!({
        "modelPath": model,
        "language": "en",
        "p2gModel": p2g,
        "p2gLang": "en-US",
    })
    .to_string();
    let engine = create_engine("phonon", &creds).expect("engine");
    let audio: Arc<std::sync::Mutex<Vec<u8>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let a = Arc::clone(&audio);
    engine
        .speak(
            r#"Say <phoneme alphabet="ipa" ph="s ɪ k s">six</phoneme> out loud"#,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                a.lock().map(|mut b| b.extend_from_slice(pcm)).ok();
            }),
            None,
            None,
        )
        .expect("synthesis");
    assert!(
        audio.lock().map_or(0, |b| b.len()) > 9_600,
        "audio from respelled input"
    );
}

/// Word events become REAL when the MMS aligner is configured: the
/// word-align middleware aligns the delivered audio and fires
/// estimated=false boundaries.
#[test]
#[ignore = "needs PHONON_MODEL + WORD_ALIGNER_MODEL (the MMS ONNX)"]
fn phonon_real_word_events_via_aligner() {
    let Some(model) = std::env::var("PHONON_MODEL").ok() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let Ok(aligner) = std::env::var("WORD_ALIGNER_MODEL") else {
        eprintln!("WORD_ALIGNER_MODEL not set; skipping");
        return;
    };
    let creds = serde_json::json!({
        "modelPath": model,
        "language": "en",
        "wordAligner": aligner,
    })
    .to_string();
    // The aligner middleware is only compiled with the word-align
    // feature; this test lives under `phonon` so it skips otherwise.
    #[cfg(not(feature = "word-align"))]
    {
        eprintln!("needs --features word-align; skipping");
        let _ = creds;
    }
    #[cfg(feature = "word-align")]
    {
        let engine = create_engine("phonon", &creds).expect("engine");
        let events: Arc<std::sync::Mutex<Vec<(String, bool)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let e = Arc::clone(&events);
        engine
            .speak(
                "The quick brown fox jumps over the lazy dog.",
                None,
                1.0,
                1.0,
                1.0,
                None,
                Some(
                    &mut move |word: &str, _s: f32, _e: f32, _o: i32, _l: i32, est: bool| {
                        e.lock().map(|mut v| v.push((word.to_string(), est))).ok();
                    },
                ),
                None,
            )
            .expect("synthesis");
        let events = events.lock().unwrap().clone();
        eprintln!("{} boundaries: {:?}", events.len(), events);
        assert!(!events.is_empty(), "expected boundaries");
        assert!(
            events.iter().all(|(_, est)| !*est),
            "all boundaries must be real (estimated=false)"
        );
        let want: Vec<&str> = "the quick brown fox jumps over the lazy dog"
            .split(' ')
            .collect();
        assert_eq!(
            events.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(),
            want,
            "boundaries in text order, matching the sentence"
        );
    }
}

/// An extra voice FILE registers under its stem and speaks
/// (`voiceFile`). NOTE: the released checkpoints have no speaker
/// encoder, so cloning from raw audio is not possible with them.
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint's default-voice.safetensors)"]
fn phonon_voice_file_registers() {
    let Some(model) = std::env::var("PHONON_MODEL").ok() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    let src = std::path::Path::new(&model).join("default-voice.safetensors");
    if !src.is_file() {
        eprintln!("no default-voice.safetensors in {model}; skipping");
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let voice = tmp.path().join("myvoice.safetensors");
    std::fs::copy(&src, &voice).expect("copy voice");
    let creds = serde_json::json!({
        "modelPath": model,
        "language": "en",
        "voiceFile": voice.to_string_lossy(),
    })
    .to_string();
    let engine = create_engine("phonon", &creds).expect("engine with voice file");
    let voices = engine.get_voices().expect("voices");
    eprintln!(
        "voices: {:?}",
        voices.iter().map(|v| &v.id).collect::<Vec<_>>()
    );
    assert!(
        voices.iter().any(|v| v.id == "myvoice"),
        "the voice file is registered under its stem"
    );
    let audio: Arc<std::sync::Mutex<Vec<u8>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let a = Arc::clone(&audio);
    engine
        .speak(
            "This speaks with the extra voice.",
            Some("myvoice"),
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                a.lock().map(|mut b| b.extend_from_slice(pcm)).ok();
            }),
            None,
            None,
        )
        .expect("synthesis with the extra voice");
    assert!(audio.lock().map_or(0, |b| b.len()) > 9_600, "audio");
}

/// `stop()` mid-stream ends generation and a later utterance works
/// again (the flag resets per speak).
#[test]
#[ignore = "needs PHONON_MODEL (the checkpoint folder on disk)"]
fn phonon_stop_mid_stream() {
    let Some(creds) = creds() else {
        eprintln!("PHONON_MODEL not set; skipping");
        return;
    };
    // Long text so there is plenty left after the first chunk.
    let text = "This is a deliberately long passage of text, with several sentences, \
                so that the stop request lands somewhere in the middle of the \
                utterance rather than after it has already finished. The quick \
                brown fox jumps over the lazy dog, again and again, and again.";

    // Run 1: no stop -> the full utterance's byte count.
    let full = {
        let engine = create_engine("phonon", &creds).expect("engine");
        let bytes = Arc::new(AtomicUsize::new(0));
        let b = Arc::clone(&bytes);
        engine
            .speak(
                text,
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut move |pcm: &[u8]| {
                    b.fetch_add(pcm.len(), Ordering::Relaxed);
                }),
                None,
                None,
            )
            .expect("full synthesis");
        bytes.load(Ordering::Relaxed)
    };

    // Run 2: stop() from inside the audio callback after the first
    // chunk -> generation ends early and speak returns Ok.
    let stopped = {
        let engine = Arc::new(create_engine("phonon", &creds).expect("engine"));
        let stopper = Arc::clone(&engine);
        let bytes = Arc::new(AtomicUsize::new(0));
        let b = Arc::clone(&bytes);
        let result = engine.speak(
            text,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                if !pcm.is_empty() {
                    b.fetch_add(pcm.len(), Ordering::Relaxed);
                    stopper.stop().expect("stop");
                }
            }),
            None,
            None,
        );
        assert!(result.is_ok(), "a stopped utterance is Ok: {result:?}");
        bytes.load(Ordering::Relaxed)
    };

    eprintln!("full {full} bytes vs stopped {stopped} bytes");
    assert!(stopped > 0, "some audio was delivered before the stop");
    assert!(
        stopped < full,
        "the stop must truncate: {stopped} vs the full {full}"
    );

    // A subsequent speak must reset the flag and work again.
    let engine = create_engine("phonon", &creds).expect("engine");
    let again: Arc<std::sync::Mutex<Vec<u8>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let a = Arc::clone(&again);
    engine
        .speak(
            "Speaking again after a stop.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |pcm: &[u8]| {
                a.lock().map(|mut v| v.extend_from_slice(pcm)).ok();
            }),
            None,
            None,
        )
        .expect("speak after stop");
    assert!(
        again.lock().map_or(0, |v| v.len()) > 0,
        "a new utterance works after stop"
    );
}
