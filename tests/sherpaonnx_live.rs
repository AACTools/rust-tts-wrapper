#![cfg(feature = "sherpaonnx")]

//! Live SherpaOnnx synthesis tests across multiple model types.
//!
//! These tests exercise actual model inference — they need real model files
//! downloaded to `~/.rust-tts-wrapper/sherpaonnx/`. They are `#[ignore]`-d
//! by default so the normal CI test job (which doesn't pre-download models)
//! skips them. A separate workflow (`.github/workflows/sherpaonnx-live.yml`)
//! downloads small models for 3 different `model_type` values and runs
//! these tests with `-- --ignored`.
//!
//! Run locally with:
//!   cargo test --test sherpaonnx_live --features sherpaonnx -- --ignored
//!
//! Models used (smallest available per family at the time of writing):
//!   vits       — piper-en_US-amy-low          (~25 MB)  Dutch Piper voice
//!                                          (int8/fp16-free: the fp16
//!                                          variants abort in the CPU-only
//!                                          ONNX runtime with an uncatchable
//!                                          Ort::Exception)
//!   matcha     — icefall-en-ljspeech      (~73 MB)  Matcha-TTS English (LJSpeech)
//!   kokoro     — kokoro-zh_en-int8  (~140 MB) Kokoro multilingual (Linux CI only)
//!   supertonic — supertonic-3-multilingual (~123 MB) Supertonic 3 (31 langs, Linux CI only)
//!   zipvoice   — zipvoice-zh_en-emilia-distill-int8 (~104 MB) zero-shot cloning
//!                (zh+en, Linux CI only; needs vocos_24khz.onnx in the base dir)
//!   pocket     — kyutai-en-pocket-tts-int8 (~94 MB) zero-shot cloning (en,
//!                Linux CI only)
//!
//! Matcha models need a separate vocoder (`hifigan_v2.onnx`) in the base
//! model dir; the workflow downloads it. See `build_matcha_config` for the
//! fallback search. Zipvoice likewise needs `vocos_24khz.onnx`.
//!
//! Override with `SHERPA_VITS_MODEL`, `SHERPA_MATCHA_MODEL`, `SHERPA_KOKORO_MODEL`,
//! `SHERPA_SUPERTONIC_MODEL`, `SHERPA_ZIPVOICE_MODEL`, `SHERPA_POCKET_MODEL`.

#![allow(clippy::all, clippy::pedantic, clippy::float_cmp)]

use rust_tts_wrapper::engine::TtsEngine;
use rust_tts_wrapper::factory::create_engine;
use std::sync::{Arc, Mutex};

/// Helper to fetch a model id from env or fall back to the default.
fn model_id(env_var: &str, default: &str) -> String {
    std::env::var(env_var).unwrap_or_else(|_| default.to_string())
}

/// Return true when a model is downloaded locally. Kokoro and Supertonic
/// are only downloaded on the Linux CI matrix (to keep macOS/Windows
/// minutes down), so their tests skip cleanly elsewhere.
fn model_present(id: &str) -> bool {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home)
        .join(".rust-tts-wrapper")
        .join("sherpaonnx")
        .join(id)
        .exists()
}

// ===== VITS family — non-English Piper via the G2P front-end (#82) =====
//
// Feature `sherpa-g2p`: wrapper-side phonemization handed to sherpa as
// `phoneme_codepoints` — OOV words are SPOKEN through the bundle's
// Phonetisaurus model instead of dropped. Needs the thorsten model and
// the de bundle on disk:
//
//   SHERPA_DE_MODEL_DIR=/path/to/vits-piper-de_DE-thorsten-medium \
//   SHERPA_DE_BUNDLE_DIR=/path/to/voicegarden-lexicons/de \
//   SHERPA_DE_MANIFEST=/path/to/voicegarden-lexicons/expanded.json \
//   cargo test --features sherpaonnx,sherpa-g2p --test sherpaonnx_live -- \
//   --ignored german --test-threads=1
// (--test-threads=1: the g2p tests swap VOICEGARDEN_LEXICON_DIR
// process-wide; parallel runs race and silently downgrade to the
// text path)

/// Stage a provisioned cache for a DEFAULT allowlist row: manifest
/// staged under its cache name, bundle copied under the row's key,
/// stamp = the REAL manifest sha (provisioning verifies stamp == sha,
/// so a placeholder would trigger a network fetch). Returns the cache
/// dir and the model parent staged under the registry id name.
#[cfg(feature = "sherpa-g2p")]
fn stage_g2p_cache(
    bundle_dir: &std::path::Path,
    manifest: &std::path::Path,
    model_dir: &std::path::Path,
    model_id: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    let bundle_key = bundle_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("deu")
        .to_string();
    let sha: String = {
        let m: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(manifest).unwrap()).unwrap();
        m["languages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["lang"] == bundle_key)
            .and_then(|l| l["sha256"].as_str())
            .unwrap_or_else(|| panic!("{bundle_key} entry in the manifest"))
            .to_string()
    };
    let cache = tempfile::tempdir().unwrap();
    std::fs::copy(manifest, cache.path().join(manifest.file_name().unwrap())).unwrap();
    // COPY (not symlink) the bundle and model into the temp cache —
    // symlinks staged zero tests on Windows (Mac-team review), and a
    // copy exercises the same provisioning path everywhere
    fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap().filter_map(Result::ok) {
            let to = dst.join(entry.file_name());
            if entry.path().is_dir() {
                copy_dir(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), &to).unwrap();
            }
        }
    }
    let bundle_cache = cache.path().join(&bundle_key);
    copy_dir(bundle_dir, &bundle_cache);
    std::fs::write(bundle_cache.join(".sha256"), sha.as_bytes()).unwrap();
    let parent = cache.path().join("models");
    std::fs::create_dir_all(&parent).unwrap();
    copy_dir(model_dir, &parent.join(model_id));
    (cache, parent)
}

/// speak() with VOICEGARDEN_LEXICON_DIR pointed at the staged cache,
/// restoring any prior value afterwards (tests share one process env).
#[cfg(feature = "sherpa-g2p")]
fn speak_with_cache(
    engine: &dyn rust_tts_wrapper::engine::TtsEngine,
    cache: &std::path::Path,
    text: &str,
) -> usize {
    let sink = std::sync::Arc::new(std::sync::Mutex::new(AudioSink::new()));
    let sink_for_cb = sink.clone();
    let mut cb = move |chunk: &[u8]| {
        sink_for_cb.lock().unwrap().total_bytes += chunk.len();
    };
    let previous_cache = std::env::var_os("VOICEGARDEN_LEXICON_DIR");
    std::env::set_var("VOICEGARDEN_LEXICON_DIR", cache);
    let result = engine.speak(text, None, 1.0, 1.0, 1.0, Some(&mut cb), None, None);
    if let Some(path) = previous_cache {
        std::env::set_var("VOICEGARDEN_LEXICON_DIR", path);
    } else {
        std::env::remove_var("VOICEGARDEN_LEXICON_DIR");
    }
    result.expect("speak");
    let sink = sink.lock().unwrap();
    sink.total_bytes
}

#[cfg(feature = "sherpa-g2p")]
#[test]
#[ignore = "live: needs thorsten model + deu bundle + manifest (SHERPA_DE_MODEL_DIR, SHERPA_DE_BUNDLE_DIR, SHERPA_DE_MANIFEST)"]
fn vits_piper_german_g2p_synthesizes() {
    use std::path::PathBuf;
    let (Some(model_dir), Some(bundle_dir), Some(manifest)) = (
        std::env::var_os("SHERPA_DE_MODEL_DIR").map(PathBuf::from),
        std::env::var_os("SHERPA_DE_BUNDLE_DIR").map(PathBuf::from),
        std::env::var_os("SHERPA_DE_MANIFEST").map(PathBuf::from),
    ) else {
        eprintln!(
            "skipping: SHERPA_DE_MODEL_DIR / SHERPA_DE_BUNDLE_DIR / SHERPA_DE_MANIFEST not set"
        );
        return;
    };
    assert!(model_dir.join("tokens.txt").is_file(), "model dir");
    let key = bundle_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("deu");
    assert!(
        bundle_dir.join(format!("{key}.fst")).is_file(),
        "bundle dir"
    );

    let (cache, parent) = stage_g2p_cache(
        &bundle_dir,
        &manifest,
        &model_dir,
        "piper-de_DE-thorsten-medium",
    );

    // serialize with serde_json: a raw format! interpolates the path
    // into JSON, and Windows backslashes (C:\Users\…) become invalid
    // escapes — the engine then fails to parse the credentials and
    // loses BOTH fields (Mac-team review: "No SherpaOnnx modelId
    // configured" on the Windows runner)
    let credentials = serde_json::json!({
        "modelId": "piper-de_DE-thorsten-medium",
        "modelPath": parent.display().to_string(),
    })
    .to_string();
    let engine = create_engine("sherpaonnx", &credentials).expect("sherpaonnx engine");

    // dictionary words, digits, a nonce OOV word (must be SPOKEN via
    // the WFST, not dropped), a capitalized noun
    let bytes = speak_with_cache(
        engine.as_ref(),
        cache.path(),
        "Guten Morgen! Ich habe 42 Häuser. Das Blorpinxel ist neu.",
    );
    assert!(bytes > 0, "expected non-empty audio");
}

/// The #92 English migration: English piper through the codepoints
/// path with the eng-US bundle — digits must be SPOKEN (the #66/#67
/// auto-lexicon path drops them), OOV through the WFST.
///
///   SHERPA_EN_MODEL_DIR=/path/to/vits-piper-en_US-amy-low \
///   SHERPA_EN_BUNDLE_DIR=/path/to/voicegarden-lexicons/eng-US \
///   SHERPA_EN_MANIFEST=/path/to/voicegarden-lexicons/expanded.json \
///   cargo test --features sherpaonnx,sherpa-g2p --test sherpaonnx_live -- \
///   --ignored english --test-threads=1  (see the German note above)
#[cfg(feature = "sherpa-g2p")]
#[test]
#[ignore = "live: needs amy model + eng-US bundle + manifest (SHERPA_EN_MODEL_DIR, SHERPA_EN_BUNDLE_DIR, SHERPA_EN_MANIFEST)"]
fn vits_piper_english_g2p_synthesizes() {
    use std::path::PathBuf;
    let (Some(model_dir), Some(bundle_dir), Some(manifest)) = (
        std::env::var_os("SHERPA_EN_MODEL_DIR").map(PathBuf::from),
        std::env::var_os("SHERPA_EN_BUNDLE_DIR").map(PathBuf::from),
        std::env::var_os("SHERPA_EN_MANIFEST").map(PathBuf::from),
    ) else {
        eprintln!(
            "skipping: SHERPA_EN_MODEL_DIR / SHERPA_EN_BUNDLE_DIR / SHERPA_EN_MANIFEST not set"
        );
        return;
    };
    assert!(model_dir.join("tokens.txt").is_file(), "model dir");
    let key = bundle_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("eng-US");
    assert!(
        bundle_dir.join(format!("{key}.fst")).is_file(),
        "bundle dir"
    );

    let (cache, parent) =
        stage_g2p_cache(&bundle_dir, &manifest, &model_dir, "piper-en_US-amy-low");

    let credentials = serde_json::json!({
        "modelId": "piper-en_US-amy-low",
        "modelPath": parent.display().to_string(),
    })
    .to_string();
    let engine = create_engine("sherpaonnx", &credentials).expect("sherpaonnx engine");

    // dictionary words, digits (dropped by the auto-lexicon path — the
    // migration's core fix), a hyphenated compound, a nonce OOV word
    let bytes = speak_with_cache(
        engine.as_ref(),
        cache.path(),
        "Hello world! I have 42 houses. The well-known Blorpinxel is new.",
    );
    assert!(bytes > 0, "expected non-empty audio");
}

macro_rules! skip_if_missing {
    ($id:expr) => {
        if !model_present(&$id) {
            eprintln!("skipping: model {} not downloaded", $id);
            return;
        }
    };
}

/// Build an engine for the given model id. Panics with a clear message if
/// the model isn't downloaded so the test failure surfaces the reason.
fn engine_for(model_id: &str) -> Arc<dyn TtsEngine> {
    let creds = format!(r#"{{"modelId":"{model_id}"}}"#);
    let engine = create_engine("sherpaonnx", &creds).expect("sherpaonnx engine");
    // Verify the model is actually present on disk so a missing download
    // surfaces as a clear panic rather than a generic synth failure.
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    let model_dir = std::path::PathBuf::from(home)
        .join(".rust-tts-wrapper")
        .join("sherpaonnx")
        .join(model_id);
    assert!(
        model_dir.exists(),
        "Model '{model_id}' is not downloaded at {}. \
         Pre-download with scripts/download-sherpa-models.sh or pick a model id \
         that's already present.",
        model_dir.display()
    );
    engine
}

/// Capture every audio chunk delivered via the on_audio callback so we can
/// assert on total byte count and chunk sizing.
struct AudioSink {
    chunks: Vec<usize>,
    total_bytes: usize,
}

impl AudioSink {
    fn new() -> Self {
        Self {
            chunks: Vec::new(),
            total_bytes: 0,
        }
    }
}

/// Same idea, but for word boundaries.
struct BoundarySink {
    words: Vec<(String, f32, f32)>,
}

impl BoundarySink {
    fn new() -> Self {
        Self { words: Vec::new() }
    }
}

// ===== VITS family — Piper =====
//
// Piper models are the smallest in the registry and exercise the
// `build_vits_config(... is_piper=true ...)` branch.
//
// SHERPA-ONNX 2.x: espeak-ng left the runtime (upstream #4055).
// English piper/matcha voices speak via the auto-generated lexicon
// (sherpa_lexicon::ensure_generated_lexicon) from the voicegarden
// eng-US bundle (gruut lexicon + P2P pairs) — the CI downloads it
// beside the models. See #66/#67.

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_synthesises_nonempty_audio() {
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let sink = Arc::new(Mutex::new(AudioSink::new()));
    let sink_for_cb = sink.clone();
    let mut cb = move |chunk: &[u8]| {
        let mut sink = sink_for_cb.lock().unwrap();
        sink.chunks.push(chunk.len());
        sink.total_bytes += chunk.len();
    };
    engine
        .speak(
            "Hello, this is a test of the Piper VITS model.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("speak");

    let sink = sink.lock().unwrap();
    assert!(sink.total_bytes > 0, "expected non-empty audio");
    assert!(!sink.chunks.is_empty(), "expected at least one chunk");
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_rate_changes_audio_size() {
    // Faster speech → fewer samples; slower speech → more samples.
    // SherpaOnnx applies rate via GenerationConfig.speed.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);

    let text = "The quick brown fox jumps over the lazy dog.";

    let fast_bytes = Arc::new(Mutex::new(0usize));
    let fb = fast_bytes.clone();
    let mut cb_fast = |c: &[u8]| {
        *fb.lock().unwrap() += c.len();
    };
    engine
        .speak(text, None, 2.0, 1.0, 1.0, Some(&mut cb_fast), None, None)
        .unwrap();

    let slow_bytes = Arc::new(Mutex::new(0usize));
    let sb = slow_bytes.clone();
    let mut cb_slow = |c: &[u8]| {
        *sb.lock().unwrap() += c.len();
    };
    engine
        .speak(text, None, 0.5, 1.0, 1.0, Some(&mut cb_slow), None, None)
        .unwrap();

    let fast = *fast_bytes.lock().unwrap();
    let slow = *slow_bytes.lock().unwrap();
    assert!(
        fast < slow,
        "rate=2.0 ({fast} bytes) must produce fewer bytes than rate=0.5 ({slow} bytes)"
    );
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_volume_changes_amplitude() {
    // Volume is applied by apply_volume_and_pitch — verify by checking that
    // the peak sample amplitude scales. We compute peak on the f32 samples
    // reconstructed from the delivered PCM16 bytes.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);

    fn synth_and_peak(engine: &Arc<dyn TtsEngine>, volume: f32) -> f32 {
        let peak = Arc::new(Mutex::new(0.0f32));
        let peak_clone = peak.clone();
        let mut cb = move |chunk: &[u8]| {
            for pair in chunk.chunks_exact(2) {
                let s = i16::from_le_bytes([pair[0], pair[1]]);
                // PCM i16 normalisation uses 32768 (i16::MAX + 1) so the
                // full negative range [-32768, 0] maps cleanly to [-1.0, 0].
                // Using 32767 leaves -32768 at -1.00003, slightly out of
                // range, which would skew the peak comparison below.
                #[allow(clippy::cast_precision_loss)]
                let abs = (s as f32 / 32768.0).abs();
                let mut p = peak_clone.lock().unwrap();
                if abs > *p {
                    *p = abs;
                }
            }
        };
        engine
            .speak(
                "Loudness check.",
                None,
                1.0,
                1.0,
                volume,
                Some(&mut cb),
                None,
                None,
            )
            .unwrap();
        let peak_value = *peak.lock().unwrap();
        peak_value
    }

    let quiet = synth_and_peak(&engine, 0.25);
    let loud = synth_and_peak(&engine, 1.0);
    assert!(
        loud > quiet,
        "volume=1.0 peak ({loud}) must exceed volume=0.25 peak ({quiet})"
    );
}

#[test]
#[ignore]
fn sherpa_streams_audio_per_sentence_batch() {
    // The generate progress callback delivers each sentence batch as it is
    // synthesised (max_num_sentences=1). With on_audio + on_boundary set,
    // the first audio chunk must arrive before synthesis completes.
    //
    // And word events go out in step with the audio. A batch is a whole
    // sentence, so its words are laid over it and handed over alternately
    // with the audio: a caller that plays inside on_audio, returning only
    // once that audio has been heard (the SAPI adapter), gets one word at
    // a time, at the word's position. Before this the events of a batch
    // were handed over together — after its audio up to 1.18.0, all ahead
    // of it in 1.18.1 — which such a caller saw as every word of the
    // sentence at one moment, with the last ones after the audio.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let sample_rate = catalog_sample_rate(&id);
    let text = "First sentence arrives early. Second sentence synthesises later. Third one closes the stream.";
    let sentences = rust_tts_wrapper::engine::sentence_spans(text).len();

    #[derive(PartialEq, Debug, Clone, Copy)]
    enum Ev {
        Audio,
        Boundary,
    }
    use Ev::{Audio as A, Boundary as B};

    let seq = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Ev>::new()));
    let t_start = std::time::Instant::now();
    let first_audio_at = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Duration>));
    let last_audio_at = std::sync::Arc::new(std::sync::Mutex::new(t_start.elapsed()));
    // (boundary start time, audio bytes handed over before it)
    let leads = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(f32, usize)>::new()));
    let audio_bytes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let seq_a = seq.clone();
    let first_a = first_audio_at.clone();
    let last_a = last_audio_at.clone();
    let seq_b = seq.clone();
    let bytes_b = Arc::clone(&audio_bytes);
    let leads_b = Arc::clone(&leads);
    let bytes_a = Arc::clone(&audio_bytes);
    engine
        .speak(
            text,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut move |chunk: &[u8]| {
                let mut f = first_a.lock().unwrap();
                if f.is_none() {
                    *f = Some(t_start.elapsed());
                }
                *last_a.lock().unwrap() = t_start.elapsed();
                bytes_a.fetch_add(chunk.len(), std::sync::atomic::Ordering::SeqCst);
                seq_a.lock().unwrap().push(A);
            }),
            Some(&mut move |_w, start, _e, _o, _l, _est| {
                leads_b
                    .lock()
                    .unwrap()
                    .push((start, bytes_b.load(std::sync::atomic::Ordering::SeqCst)));
                seq_b.lock().unwrap().push(B);
            }),
            None,
        )
        .expect("speak");

    let seq = seq.lock().unwrap().clone();
    let leads = leads.lock().unwrap().clone();
    let total_bytes = audio_bytes.load(std::sync::atomic::Ordering::SeqCst);
    let words: Vec<&str> = text.split_whitespace().collect();
    assert!(seq.contains(&A), "no audio delivered");
    assert!(seq.contains(&B), "no boundaries delivered");
    assert_eq!(leads.len(), words.len(), "one boundary per word");

    // Each boundary leads the audio it belongs to: it arrives before the
    // audio covering its start time has been handed over.
    for (start_s, before) in &leads {
        // PCM16 mono: two bytes per sample; times are on the rate-1.0
        // baseline. A position is rounded to the nearest sample.
        #[allow(clippy::cast_precision_loss)]
        let worth_bytes = start_s * sample_rate as f32 * 2.0;
        assert!(
            *before as f32 <= worth_bytes + 2.0,
            "boundary at {start_s:.3}s arrived after {before} bytes had been handed over; its start time is {worth_bytes:.0} bytes"
        );
    }

    // One word at a time for a caller that plays inside on_audio: the
    // first word before any audio, audio between one word and the next,
    // and the last word before the final audio. (Estimates that ran past
    // the audio may share a position, at most once per sentence.)
    let before_each: Vec<usize> = leads.iter().map(|(_, before)| *before).collect();
    assert_eq!(
        leads[0].1, 0,
        "audio went out before the first word; seq = {seq:?}"
    );
    assert_eq!(
        seq[seq.len() - 1],
        A,
        "a boundary arrived after the last audio; seq = {seq:?}"
    );
    let separated = leads
        .windows(2)
        .filter(|pair| pair[1].1 > pair[0].1)
        .count();
    assert!(
        separated >= leads.len() - 1 - sentences,
        "{separated} of {} boundaries have audio before the next one; seq = {seq:?}, bytes before each: {before_each:?}",
        leads.len() - 1
    );
    // ... and spread over the utterance, not bunched at its start: the
    // last word's event arrives after at least half of the audio.
    let (last_start, last_before) = leads[leads.len() - 1];
    assert!(
        last_before * 2 >= total_bytes,
        "the last boundary (at {last_start:.3}s) arrived after only {last_before} of {total_bytes} bytes; seq = {seq:?}, bytes before each: {before_each:?}"
    );

    let first = first_audio_at.lock().unwrap().expect("audio delivered");
    let last = *last_audio_at.lock().unwrap();
    assert!(
        first < last,
        "all audio arrived in one batch (first {first:?} == last {last:?})"
    );
}

/// The model's sample rate, as the runtime's catalogue states it.
fn catalog_sample_rate(model_id: &str) -> u32 {
    use std::ffi::{c_char, CStr, CString};
    extern "C" {
        fn tts_model_info_json(engine_id: *const c_char, model_id: *const c_char) -> *mut c_char;
        fn tts_free_string(s: *mut c_char);
    }
    let engine = CString::new("sherpaonnx").unwrap();
    let id = CString::new(model_id).unwrap();
    // SAFETY: both are valid NUL-terminated C strings.
    let entry = unsafe { tts_model_info_json(engine.as_ptr(), id.as_ptr()) };
    assert!(!entry.is_null(), "no catalogue entry for {model_id}");
    // SAFETY: the runtime hands back a NUL-terminated string owned by the caller.
    let json = unsafe { CStr::from_ptr(entry).to_string_lossy() }.into_owned();
    // SAFETY: `entry` is the runtime's own pointer, freed once here.
    unsafe { tts_free_string(entry) };
    let key = "\"sample_rate\":";
    let after = json
        .split_once(key)
        .unwrap_or_else(|| panic!("no sample_rate in the catalogue entry for {model_id}"))
        .1;
    let digits: String = after
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or_else(|e| {
        panic!("sample_rate {digits:?} in the catalogue entry for {model_id}: {e}")
    })
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_word_boundaries_fire_per_word() {
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let sink = Arc::new(Mutex::new(BoundarySink::new()));
    let sink_cb = sink.clone();
    let mut bound_cb = move |word: &str, start: f32, end: f32, _: i32, _: i32, _: bool| {
        sink_cb
            .lock()
            .unwrap()
            .words
            .push((word.to_string(), start, end));
    };
    let text = "one two three four five";
    engine
        .speak(text, None, 1.0, 1.0, 1.0, None, Some(&mut bound_cb), None)
        .expect("speak with boundaries");

    let words = sink.lock().unwrap().words.clone();
    let expected: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(
        words.len(),
        expected.len(),
        "expected one boundary per word"
    );
    // Offsets must be monotonic non-decreasing.
    for w in words.windows(2) {
        assert!(
            w[0].1 <= w[1].1,
            "boundary offsets must be monotonic: {:?}",
            w
        );
    }
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_streaming_vs_buffered_match() {
    // synth_to_bytes() and speak() with on_audio must deliver the same
    // audio within VITS's stochastic variation: two inferences of the
    // same text legitimately differ by a few percent of samples (the
    // generator noise makes exact byte equality unattainable), so assert
    // a tolerance instead of equality.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let text = "Same input both ways.";

    let buffered = engine
        .synth_to_bytes(text, None, 1.0, 1.0, 1.0)
        .expect("synth_to_bytes");

    let streamed = Arc::new(Mutex::new(0usize));
    let s = streamed.clone();
    let mut cb = move |c: &[u8]| {
        *s.lock().unwrap() += c.len();
    };
    engine
        .speak(text, None, 1.0, 1.0, 1.0, Some(&mut cb), None, None)
        .expect("speak");

    let streamed = *streamed.lock().unwrap();
    assert!(buffered.len() > 0, "buffered synthesis produced no audio");
    assert!(streamed > 0, "streamed synthesis produced no audio");
    let diff = streamed.abs_diff(buffered.len());
    let tolerance = buffered.len() / 5; // 20%
    assert!(
        diff <= tolerance,
        "streamed ({streamed}) and buffered ({}) byte counts differ by {diff}, \
         more than the 20% VITS nondeterminism tolerance ({tolerance})",
        buffered.len()
    );
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn vits_piper_multi_speaker_voice_id_selectable() {
    // Multi-speaker VITS models accept a numeric speaker id via the `voice`
    // parameter. Synthesise twice with two different ids and confirm both
    // produce audio (we can't easily assert they differ without a model
    // diff, but a crash or empty result would surface here).
    let id = model_id("SHERPA_VITS_MULTI_MODEL", "coqui-en-vctk");
    // Skip cleanly if the multi-speaker model isn't downloaded.
    skip_if_missing!(id);
    let engine = engine_for(&id);

    for speaker in ["0", "10"] {
        let bytes = Arc::new(Mutex::new(0usize));
        let b = bytes.clone();
        let mut cb = move |c: &[u8]| {
            *b.lock().unwrap() += c.len();
        };
        engine
            .speak(
                "Speaker check.",
                Some(speaker),
                1.0,
                1.0,
                1.0,
                Some(&mut cb),
                None,
                None,
            )
            .expect("speak with speaker id");
        assert!(
            *bytes.lock().unwrap() > 0,
            "speaker {speaker} produced no audio"
        );
    }
}

// ===== Matcha family =====

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn matcha_synthesises_nonempty_audio() {
    let id = model_id("SHERPA_MATCHA_MODEL", "icefall-en-ljspeech");
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Matcha model synthesis check.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("matcha speak");
    assert!(*total.lock().unwrap() > 0, "matcha produced no audio");
}

#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn matcha_word_boundaries_fire() {
    let id = model_id("SHERPA_MATCHA_MODEL", "icefall-en-ljspeech");
    let engine = engine_for(&id);
    let sink = Arc::new(Mutex::new(BoundarySink::new()));
    let s = sink.clone();
    let mut cb = move |w: &str, st: f32, e: f32, _: i32, _: i32, _: bool| {
        s.lock().unwrap().words.push((w.into(), st, e));
    };
    engine
        .speak(
            "one two three",
            None,
            1.0,
            1.0,
            1.0,
            None,
            Some(&mut cb),
            None,
        )
        .expect("matcha speak");
    assert_eq!(sink.lock().unwrap().words.len(), 3);
}

/// Sample rate from a RIFF/WAVE header: the `fmt ` chunk's rate field.
fn wav_sample_rate(wav: &[u8]) -> u32 {
    assert!(wav.len() >= 44, "WAV too short: {} bytes", wav.len());
    assert_eq!(&wav[0..4], b"RIFF", "not a RIFF file");
    assert_eq!(&wav[8..12], b"WAVE", "not a WAVE file");
    let mut pos = 12;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let len = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if id == b"fmt " {
            assert!(
                len >= 16 && pos + 24 <= wav.len(),
                "truncated fmt chunk ({len} bytes at offset {pos})"
            );
            return u32::from_le_bytes(wav[pos + 12..pos + 16].try_into().unwrap());
        }
        pos += 8 + len + (len & 1);
    }
    panic!("no fmt chunk in the WAV");
}

/// #244: every surface that reports a rate must agree on the model's real
/// one. The iOS host sizes its output converter from the catalogue's
/// `sample_rate`; when the registry listed this 22.05 kHz voice at
/// 16 kHz, it converted 16 → 22.05 kHz and played Matcha (and Coqui)
/// slow and pitch-dropped.
#[test]
#[ignore] // live test: needs downloaded models (run with --ignored)
fn reported_sample_rates_agree_across_every_surface() {
    // (id, real output rate). CI installs the Matcha and piper ones;
    // Coqui runs where it is installed. amy-low is the control that
    // genuinely is 16 kHz.
    let cases = [
        ("icefall-en-ljspeech", 22_050u32),
        ("coqui-en-ljspeech", 22_050),
        ("piper-en_US-amy-low", 16_000),
    ];
    let mut checked = 0;
    for (id, real_rate) in cases {
        if !model_present(id) {
            continue;
        }
        let catalogue = catalog_sample_rate(id);
        assert_eq!(
            catalogue, real_rate,
            "{id}: the catalogue carries the model's real rate"
        );
        let engine = rust_tts_wrapper::SherpaOnnxEngine::new(&format!(r#"{{"modelId":"{id}"}}"#));
        assert_eq!(
            engine.loaded_sample_rate(),
            real_rate as i32,
            "{id}: before loading"
        );
        let wav = TtsEngine::synth_to_wav(&engine, "Sample rate check.", None, 1.0, 1.0, 1.0)
            .expect("synth_to_wav");
        assert!(wav.len() > 44 + 1600, "{id}: audio in the WAV");
        assert_eq!(wav_sample_rate(&wav), real_rate, "{id}: WAV header");
        assert_eq!(
            engine.loaded_sample_rate(),
            real_rate as i32,
            "{id}: once loaded, the instance's own rate"
        );
        let pcm = TtsEngine::synth_to_bytes(&engine, "Sample rate check.", None, 1.0, 1.0, 1.0)
            .expect("synth_to_bytes");
        assert!(pcm.len() > 1600, "{id}: raw bytes");
        checked += 1;
    }
    assert!(checked >= 1, "no model of the #244 set is installed");
}

// ===== Kokoro family =====

#[test]
#[ignore]
fn kokoro_synthesises_nonempty_audio() {
    let id = model_id("SHERPA_KOKORO_MODEL", "kokoro-zh_en-int8");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Kokoro synthesis check.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("kokoro speak");
    assert!(*total.lock().unwrap() > 0, "kokoro produced no audio");
}

#[test]
#[ignore]
fn kokoro_voices_bin_loaded_from_registry() {
    // Kokoro ships voices.bin — get_voices() should still return the
    // registry-based speaker list (the engine doesn't introspect voices.bin
    // directly). Smoke-test that voice enumeration doesn't panic.
    let id = model_id("SHERPA_KOKORO_MODEL", "kokoro-zh_en-int8");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let voices = engine.get_voices().expect("voices");
    assert!(!voices.is_empty());
    assert!(voices.iter().all(|v| v.provider == "sherpaonnx"));
}

// ===== Supertonic family =====
//
// Supertonic 3 is the multilingual flow-matching model (31 languages, 10
// preset speakers). Voices are addressed by "sid:lang" (e.g. "0:ja") and the
// language is routed through GenerationConfig.extra. These tests verify the
// full wiring: registry lookup → config build → lang passing → audio.

#[test]
#[ignore]
fn supertonic_synthesises_nonempty_audio() {
    let id = model_id("SHERPA_SUPERTONIC_MODEL", "supertonic-3-multilingual");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Supertonic synthesis check.",
            Some("0:en"),
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("supertonic speak");
    assert!(*total.lock().unwrap() > 0, "supertonic produced no audio");
}

#[test]
#[ignore]
fn supertonic_voices_cover_speakers_times_languages() {
    // 10 preset speakers × 31 languages = 310 voices, each id "sid:lang".
    let id = model_id("SHERPA_SUPERTONIC_MODEL", "supertonic-3-multilingual");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let voices = engine.get_voices().expect("voices");
    assert_eq!(voices.len(), 310);
    assert!(voices.iter().any(|v| v.id == "0:en"));
    assert!(voices.iter().any(|v| v.id == "6:ja"));
}

#[test]
#[ignore]
fn supertonic_switches_language_via_voice_id() {
    // The "sid:lang" encoding must actually reach the model — synth in two
    // languages and confirm neither errors and both emit audio.
    let id = model_id("SHERPA_SUPERTONIC_MODEL", "supertonic-3-multilingual");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    for (voice, text) in [
        ("0:en", "Switching languages."),
        ("0:ja", "言語を切り替えます。"),
    ] {
        let total = Arc::new(Mutex::new(0usize));
        let t = total.clone();
        let mut cb = move |c: &[u8]| {
            *t.lock().unwrap() += c.len();
        };
        engine
            .speak(text, Some(voice), 1.0, 1.0, 1.0, Some(&mut cb), None, None)
            .unwrap_or_else(|e| panic!("speak {voice} failed: {e}"));
        assert!(
            *total.lock().unwrap() > 0,
            "voice {voice} produced no audio"
        );
    }
}

// ===== Cross-model: speechmarkdown preprocessing feeds through =====

#[test]
#[ignore]
fn speechmarkdown_input_does_not_break_synthesis() {
    // speechmarkdown-rust isn't wired into sherpaonnx (it has no SSML
    // surface), so SpeechMarkdown input must be passed through untouched
    // and synthesis must complete.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Hello (world)[emphasis:\"strong\"]",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("speak with speechmarkdown input");
    assert!(*total.lock().unwrap() > 0);
}

// ===== Cross-model: stop() is safe even when no synthesis is in flight =====

#[test]
#[ignore]
fn stop_without_active_synthesis_is_safe() {
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    engine.stop().expect("stop should not error");
}

// ===== Cross-model: pitch shift preserves duration =====

/// Zero-crossing rate per sample of a PCM16 buffer — a crude pitch
/// proxy that rises with a pitch shift while two generations of the
/// same text at the same pitch agree within a few percent.
fn zero_crossing_rate(pcm: &[u8]) -> f64 {
    let s: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f32::from(i16::from_le_bytes(*c)))
        .collect();
    let n = s
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    n as f64 / (2.0 * s.len() as f64)
}

#[test]
#[ignore]
fn pitch_shift_preserves_duration_and_raises_pitch() {
    // apply_volume_and_pitch uses the shared duration-preserving WSOLA
    // shift (resample + stretch back), so pitch != 1.0 must deliver the
    // SAME number of bytes — word timings stay valid — while the audio
    // itself differs. The old plain resampling changed the count and
    // desynchronised every boundary after the first.
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    let engine = engine_for(&id);
    let text = "Pitch shift measurement.";

    let collect = |pitch: f32| {
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let b = buf.clone();
        let mut cb = move |c: &[u8]| {
            b.lock().unwrap().extend_from_slice(c);
        };
        engine
            .speak(text, None, 1.0, pitch, 1.0, Some(&mut cb), None, None)
            .unwrap();
        let v = buf.lock().unwrap().clone();
        v
    };

    let normal = collect(1.0);
    let shifted = collect(2.0);
    assert!(!normal.is_empty(), "pitch=1.0 produced audio");
    // VITS sampling is stochastic (no seed in the generation config),
    // so two utterances differ a few percent in length run to run; the
    // duration-preserving shift keeps the ratio near 1 where plain
    // resampling gave ~0.5. The exact per-batch invariant (output
    // length == input length) is covered by the engine's unit tests.
    #[allow(clippy::cast_precision_loss)]
    let ratio = shifted.len() as f64 / normal.len() as f64;
    assert!(
        (ratio - 1.0).abs() < 0.2,
        "pitch=2.0 must preserve duration within sampling variance (ratio {ratio:.3}: {} vs {} bytes)",
        shifted.len(),
        normal.len()
    );
    // And the audio really is higher-pitched: the zero-crossing rate
    // rises by at least 10 % (measured 1.20-1.36 at pitch 2 on this
    // model, against 0.91-1.03 between two unshifted generations; it
    // is not ~2 because unvoiced segments do not scale and the
    // anti-alias filter trims the top octave).
    let zcr_ratio = zero_crossing_rate(&shifted) / zero_crossing_rate(&normal);
    assert!(
        zcr_ratio > 1.1,
        "pitch=2.0 must raise the pitch (zero-crossing ratio {zcr_ratio:.3})"
    );
}

// ===== Zero-shot voice cloning — Zipvoice / PocketTTS =====
//
// Both model families clone a voice from a reference clip bundled under
// test_wavs/ (no credentials needed); zipvoice additionally needs the clip's
// exact transcript, which the engine resolves from a known-transcript table.

#[test]
#[ignore]
fn zipvoice_clones_bundled_reference_voice() {
    let id = model_id(
        "SHERPA_ZIPVOICE_MODEL",
        "zipvoice-zh_en-emilia-distill-int8",
    );
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Zipvoice zero-shot cloning check.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("zipvoice speak");
    assert!(*total.lock().unwrap() > 0, "zipvoice produced no audio");
}

#[test]
#[ignore]
fn zipvoice_reference_transcript_override() {
    // An explicit referenceText credential must reach the model: synthesise
    // with the bundled clip + a user transcript and confirm audio still
    // flows (the transcript changes the clone, not the ability to speak).
    let id = model_id(
        "SHERPA_ZIPVOICE_MODEL",
        "zipvoice-zh_en-emilia-distill-int8",
    );
    skip_if_missing!(id);
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let model_dir = std::path::PathBuf::from(&home)
        .join(".rust-tts-wrapper")
        .join("sherpaonnx")
        .join(&id)
        .join("test_wavs")
        .join("leijun-1.wav");
    let creds = format!(
        r#"{{"modelId":"{id}","referenceAudio":"{}","referenceText":"那还是三十六年前, 一九八七年."}}"#,
        model_dir.display()
    );
    let engine = create_engine("sherpaonnx", &creds).expect("engine");
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "Override check.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("zipvoice speak with overridden reference");
    assert!(*total.lock().unwrap() > 0);
}

#[test]
#[ignore]
fn pocket_synthesises_with_bundled_reference() {
    let id = model_id("SHERPA_POCKET_MODEL", "kyutai-en-pocket-tts-int8");
    skip_if_missing!(id);
    let engine = engine_for(&id);
    let total = Arc::new(Mutex::new(0usize));
    let t = total.clone();
    let mut cb = move |c: &[u8]| {
        *t.lock().unwrap() += c.len();
    };
    engine
        .speak(
            "PocketTTS zero-shot cloning check.",
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut cb),
            None,
            None,
        )
        .expect("pocket speak");
    assert!(*total.lock().unwrap() > 0, "pocket produced no audio");
}

/// #235: with `rateMode: proportional` the delivered duration tracks
/// `1/rate`. The model's native speed does not (measured on
/// piper-en_US-amy-low: +15 % at 1.5x, +28 % at 2x, -20 % at 0.5x), so
/// the wrapper calibrates the model's scaling fraction from the
/// a fixed one-sentence phrase (a pair of sub-second syntheses per
/// point) and sends the speed the model needs plus a residual
/// pitch-preserving stretch. Calibration points persist in a sidecar;
/// the first requests after a cold cache take a little longer.
#[test]
#[ignore]
fn sherpa_proportional_rate_tracks_the_request() {
    let id = model_id("SHERPA_VITS_MODEL", "piper-en_US-amy-low");
    skip_if_missing!(id);
    let engine = create_engine(
        "sherpaonnx",
        &format!(r#"{{"modelId":"{id}","rateMode":"proportional"}}"#),
    )
    .expect("sherpaonnx engine");
    let text = "The quick brown fox jumps over the lazy dog.";
    let measure = |rate: f32| -> usize {
        engine
            .synth_to_wav(text, None, rate, 1.0, 1.0)
            .expect("synthesis")
            .len()
    };
    // Seed the calibration (each of these rates leaves a point), then
    // measure with whatever the sidecar learned.
    for _ in 0..2 {
        for rate in [2.0f32, 1.5, 0.5] {
            let _ = measure(rate);
        }
    }
    let base = measure(1.0) as f64;
    for rate in [0.5f32, 1.5, 2.0] {
        #[allow(clippy::cast_precision_loss)]
        let ratio = measure(rate) as f64 / base;
        let want = 1.0 / f64::from(rate);
        assert!(
            (ratio / want - 1.0).abs() < 0.15,
            "rate {rate}: duration ratio {ratio:.3}, want {want:.3}"
        );
    }
}

/// #239: a pocket clone keeps ONE voice across calls. sherpa's pocket
/// implementation seeds its sampling noise from the `seed` generation
/// extra, defaulting to -1 (re-rolled per call), so the same reference
/// used to sound like a different voice every time. The wrapper pins
/// seed 42 by default: identical audio across calls. A different seed
/// is a different but equally stable realisation, and `seed: -1`
/// restores per-call sampling.
#[test]
#[ignore]
fn pocket_clone_is_stable_with_the_default_seed() {
    let id = model_id("SHERPA_POCKET_MODEL", "kyutai-en-pocket-tts-int8");
    skip_if_missing!(id);
    let text = "Pocket clone stability check.";
    let collect = |engine: &Arc<dyn TtsEngine>| -> Vec<u8> {
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let b = buf.clone();
        let mut cb = move |c: &[u8]| {
            b.lock().unwrap().extend_from_slice(c);
        };
        engine
            .speak(text, None, 1.0, 1.0, 1.0, Some(&mut cb), None, None)
            .expect("pocket speak");
        let v = buf.lock().unwrap().clone();
        v
    };
    let seeded = |seed: i32| -> Arc<dyn TtsEngine> {
        create_engine(
            "sherpaonnx",
            &format!(r#"{{"modelId":"{id}","seed":{seed}}}"#),
        )
        .expect("sherpaonnx engine")
    };

    let default = engine_for(&id);
    let (a, b) = (collect(&default), collect(&default));
    assert!(a.len() > 44, "pocket produced audio");
    assert_eq!(a, b, "default seed: identical audio across calls");

    let seven = seeded(7);
    let (c, d) = (collect(&seven), collect(&seven));
    assert_eq!(c, d, "seed 7 is stable across calls");
    assert_ne!(a, c, "a different seed is a different realisation");

    let rack = seeded(-1);
    let (e, f) = (collect(&rack), collect(&rack));
    assert_ne!(e, f, "seed -1 restores per-call sampling");
}

// ===== MMS spot-validation (#92) — native character front-end, no bundle =====
//
// MMS models have their own text front-end; the wrapper's vits-family
// config already handles them. These tests verify offline synthesis
// works on representative languages. The model dirs contain
// model.onnx + tokens.txt downloaded from the HF repo.
//
//   SHERPA_MMS_MODEL_DIR=/path/to/mms/models SHERPA_MMS_LANG=eng \
//   cargo test --features sherpaonnx --test sherpaonnx_live -- --ignored mms

#[cfg(feature = "sherpaonnx")]
#[test]
#[ignore = "live: needs MMS models (SHERPA_MMS_MODEL_DIR, SHERPA_MMS_LANG: eng|spa|deu)"]
fn mms_speaks_offline() {
    use std::path::PathBuf;
    let (Some(model_root), Some(lang)) = (
        std::env::var_os("SHERPA_MMS_MODEL_DIR").map(PathBuf::from),
        std::env::var_os("SHERPA_MMS_LANG").map(|s| s.to_string_lossy().into_owned()),
    ) else {
        eprintln!("skipping: SHERPA_MMS_MODEL_DIR / SHERPA_MMS_LANG not set");
        return;
    };
    // Engine convention: models live at {modelPath}/{modelId}/ — the
    // download layout the provisioner creates
    let model_dir = model_root.join(format!("mms_{lang}"));
    assert!(
        model_dir.join("model.onnx").is_file(),
        "model dir: {}",
        model_dir.display()
    );

    let texts: &[&str] = match lang.as_str() {
        "eng" => &["Hello world, this is a test.", "The number 42 is spoken."],
        "spa" => &["Hola mundo, esto es una prueba."],
        "deu" => &["Hallo Welt, dies ist ein Test."],
        _ => &["Test sentence."],
    };

    for (i, text) in texts.iter().enumerate() {
        let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let sink_for_cb = sink.clone();
        let mut cb = move |chunk: &[u8]| sink_for_cb.lock().unwrap().extend_from_slice(chunk);
        let engine = create_engine(
            "sherpaonnx",
            &format!(
                r#"{{"modelId":"mms_{lang}","modelPath":"{}"}}"#,
                model_root.display()
            ),
        )
        .expect("engine for mms");
        engine
            .speak(text, None, 1.0, 1.0, 1.0, Some(&mut cb), None, None)
            .unwrap_or_else(|e| panic!("mms_{lang} speak: {e}"));
        let pcm = sink.lock().unwrap().clone();
        assert!(!pcm.is_empty(), "mms_{lang}: expected audio for {text:?}");
        // Optional WAV dump for ear-checks / whisper round-trips:
        //   SHERPA_MMS_OUT_DIR=/tmp/x cargo test ... -- --ignored mms
        if let Some(out) = std::env::var_os("SHERPA_MMS_OUT_DIR") {
            let path = std::path::Path::new(&out).join(format!("mms_{lang}_{i}.wav"));
            if let Err(e) = std::fs::create_dir_all(&out) {
                eprintln!("wav dump mkdir failed: {e}");
            }
            write_pcm_wav(path, &pcm, 16_000); // registry MMS: 16 kHz mono i16
        }
    }
}

/// Minimal RIFF writer: 16-bit PCM mono — enough for whisper and
/// ear-checks; no dependencies.
fn write_pcm_wav(path: std::path::PathBuf, pcm: &[u8], sample_rate: u32) {
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * 2;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    if let Err(e) = std::fs::write(&path, wav) {
        eprintln!("wav dump failed ({}): {e}", path.display());
    }
}
