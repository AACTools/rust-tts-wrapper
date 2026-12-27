#![cfg(all(feature = "qwen3-local", feature = "omnivoice-local"))]
//! Issue #181: Qwen3-TTS local and `OmniVoice` local in ONE process.
//!
//! Both engines link their own GGML builds, and the two `libggml-base`
//! libraries share the SONAME `libggml-base.so.0` while being
//! incompatible versions (0.15.1 vs 0.27.0/1.0.0) with different
//! struct layouts and `GGML_MAX_NAME`. The dynamic linker keeps one per
//! SONAME, so whichever loads first serves both.
//!
//! Run with both native libraries at build time:
//!
//! ```text
//! QWEN3_TTS_LIB=/path/qwen3-tts.cpp OMNIVOICE_LIB=/path/omnivoice.cpp \
//! QWEN3_TTS_MODELS=/path/qwen3 models \
//! OMNIVOICE_MODEL=/path/omnivoice-base.gguf OMNIVOICE_CODEC=/path/tokenizer.gguf \
//!     cargo test --no-default-features --features qwen3-local,omnivoice-local \
//!         --test dual_offline_engines -- --ignored --nocapture
//! ```

use rust_tts_wrapper::factory::create_engine;
use rust_tts_wrapper::TtsEngine;
use std::sync::{Arc, Mutex};

fn synthesize(engine: &Arc<dyn TtsEngine>, text: &str) -> usize {
    let audio: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let a = Arc::clone(&audio);
    engine
        .speak(
            text,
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
    audio.lock().map_or(0, |b| b.len())
}

#[test]
#[ignore = "needs both native libraries (QWEN3_TTS_LIB + OMNIVOICE_LIB) and model files"]
fn qwen3_and_omnivoice_load_and_speak_in_one_process() {
    let Ok(qwen_models) = std::env::var("QWEN3_TTS_MODELS") else {
        eprintln!("QWEN3_TTS_MODELS not set; skipping");
        return;
    };
    let (Ok(model), Ok(codec)) = (
        std::env::var("OMNIVOICE_MODEL"),
        std::env::var("OMNIVOICE_CODEC"),
    ) else {
        eprintln!("OMNIVOICE_MODEL/CODEC not set; skipping");
        return;
    };

    // Load BOTH engines into one process, Qwen3 first (the reported order).
    let qwen = create_engine(
        "qwen3-local",
        &serde_json::json!({ "modelsDir": qwen_models }).to_string(),
    )
    .expect("qwen3-local engine");
    eprintln!("qwen3 engine loaded");

    let omni = create_engine(
        "omnivoice-local",
        &serde_json::json!({ "modelPath": model, "codecPath": codec, "numSteps": 16 }).to_string(),
    )
    .expect("omnivoice engine (the codec load is the reported failure point)");
    eprintln!("omnivoice engine loaded");

    let qwen_bytes = synthesize(&qwen, "Hello from Qwen three.");
    eprintln!("qwen3 delivered {qwen_bytes} bytes");
    assert!(qwen_bytes > 0);

    let omni_bytes = synthesize(&omni, "Hello from OmniVoice.");
    eprintln!("omnivoice delivered {omni_bytes} bytes");
    assert!(omni_bytes > 0);
}
