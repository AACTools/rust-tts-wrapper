#![cfg(all(
    feature = "espeak-ng",
    any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "ios",
        target_os = "android"
    )
))]

//! End-to-end lexicon-dict overlay (voicegarden-lexicons#19
//! consumer side): a provisioned bundle carrying `<key>_list` is
//! compiled against the base data's phoneme table and overlaid on
//! the bundled dictionary via the engine VFS. One sequential test
//! by design: the overlay registry is process-global and the cache
//! dir is env-resolved per call, so phases must not run in parallel.

use rust_tts_wrapper::{factory::create_engine, TtsEngine};
use std::path::PathBuf;

fn engine() -> std::sync::Arc<dyn TtsEngine> {
    let data = std::env::var("ESPEAK_TEST_DATA").expect("set ESPEAK_TEST_DATA");
    create_engine(
        "espeak-ng",
        &serde_json::json!({"dataPath": data}).to_string(),
    )
    .expect("eSpeak engine")
}

fn set_cache_dir(dir: Option<&std::path::Path>) {
    // SAFETY: this test binary has exactly one test; no other thread
    // reads VOICEGARDEN_LEXICON_DIR while it runs.
    unsafe {
        match dir {
            Some(d) => std::env::set_var("VOICEGARDEN_LEXICON_DIR", d),
            None => std::env::remove_var("VOICEGARDEN_LEXICON_DIR"),
        }
    }
}

#[test]
#[ignore = "requires ESPEAK_TEST_DATA"]
fn lexicon_list_overlays_the_bundled_dictionary() {
    let engine = engine();

    // Phase 0: no bundle — rules-based pronunciation of a nonsense word.
    set_cache_dir(None);
    let baseline = engine.synth_to_wav("blorple", None, 1.0, 1.0, 1.0).unwrap();
    let speak = engine.synth_to_wav("speak", None, 1.0, 1.0, 1.0).unwrap();
    let elephant = engine
        .synth_to_wav("elephant", None, 1.0, 1.0, 1.0)
        .unwrap();
    assert_ne!(baseline, speak);

    // Phase 1: bundle with an <key>_list dictsource mapping blorple
    // onto speak's phonemes (sp'i:k) — compiled and overlaid.
    let cache = tempfile::tempdir().unwrap();
    let bundle: PathBuf = cache.path().join("en");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("en_list"), "blorple sp'i:k\n").unwrap();
    set_cache_dir(Some(cache.path()));
    let overlaid = engine.synth_to_wav("blorple", None, 1.0, 1.0, 1.0).unwrap();
    assert_eq!(
        overlaid, speak,
        "lexicon dict should be compiled + overlaid"
    );
    // Q1 regression guard (voicegarden-lexicons#19): with rules
    // staged, out-of-list words keep upstream pronunciation exactly —
    // a list-only dict would letter-spell them into repeated
    // fallback phonemes (~3x duration).
    let elephant_overlaid = engine
        .synth_to_wav("elephant", None, 1.0, 1.0, 1.0)
        .unwrap();
    assert_eq!(
        elephant_overlaid, elephant,
        "OOV words must keep upstream pronunciation under the overlay"
    );
    assert!(
        bundle.join("en_dict").is_file(),
        "compiled dict should be cached in the bundle dir"
    );

    // Phase 2: with no bundle provisioned the overlay lookup is a
    // no-op — the already-registered dictionary stays in effect for
    // this process (VFS registrations are append-only), so synthesis
    // is unchanged.
    let empty = tempfile::tempdir().unwrap();
    set_cache_dir(Some(empty.path()));
    let after_removal = engine.synth_to_wav("blorple", None, 1.0, 1.0, 1.0).unwrap();
    assert_eq!(after_removal, overlaid);

    set_cache_dir(None);
}
