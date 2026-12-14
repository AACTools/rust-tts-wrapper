//! The qwen3-local `ModelSource` implementation (#180): the Qwen3-TTS
//! checkpoints as catalogue rows, adopt-based installation into
//! `models_dir/<id>/`, and the language-preset voices.
//!
//! # The download source
//! qwen3-tts.cpp loads GGUFs converted from the Hugging Face source
//! checkpoints (`Qwen/Qwen3-TTS-12Hz-*`). The converted files are
//! published at [willwade/qwen3-tts-gguf](https://huggingface.co/willwade/qwen3-tts-gguf)
//! with per-file sha256 digests (the third-party Qwen3-TTS GGUFs were
//! tested: the talker files load, but their tokenizer is incompatible
//! with this runtime). Every row installs its weights under the
//! runtime's FIXED filename slot (`qwen3-tts-0.6b-f16.gguf`) plus the
//! shared tokenizer, so the installed layout is exactly what
//! qwen3-tts.cpp expects. `adopt` still accepts a manually converted
//! folder.
//!
//! The upstream Qwen3-TTS checkpoints are Apache-2.0; the runtime is MIT.

use crate::local_models::install::{with_install_lock, InstallManifest, MANIFEST_NAME};
use crate::local_models::{
    Availability, CancelFn, CatalogueVoice, InstallError, ModelEntry, ModelSource, ProgressFn,
};
use crate::qwen3_local_support::supported_languages;
use std::path::PathBuf;

/// The singleton source.
pub(crate) static QWEN3_SOURCE: Qwen3ModelSource = Qwen3ModelSource;

pub(crate) struct Qwen3ModelSource;

/// One checkpoint row: the weights file in the HF repo (installed under the
/// runtime's fixed slot name) and its digest.
struct Row {
    id: &'static str,
    name: &'static str,
    /// The weights file in `willwade/qwen3-tts-gguf`.
    weights: &'static str,
    sha256: &'static str,
    size_mb: f64,
}

/// The HF repo holding the converted checkpoints.
const REPO: &str = "willwade/qwen3-tts-gguf";

/// The shared 12 Hz tokenizer/vocoder file.
const TOKENIZER: &str = "qwen3-tts-tokenizer-f16.gguf";
const TOKENIZER_SHA256: &str = "d7bbed1209b7fed22f8374af92631dab67ff6fe7cb931f23c0a318b75fbf1723";
const TOKENIZER_MB: f64 = 325.4;

/// The runtime's FIXED weights filename slot (qwen3_tts.cpp always opens
/// `qwen3-tts-0.6b-f16.gguf` or `qwen3-tts-0.6b-q8_0.gguf`, whichever
/// checkpoint it really is).
const WEIGHTS_SLOT: &str = "qwen3-tts-0.6b-f16.gguf";

/// The checkpoint families: base 0.6B, base 1.7B and the 1.7B
/// voice-design model.
const ROWS: &[Row] = &[
    Row {
        id: "qwen3-tts-0.6b",
        name: "Qwen3-TTS 0.6B (base)",
        weights: "qwen3-tts-0.6b-f16.gguf",
        sha256: "0b89770118463af8f2467d824a8de57d96df6a09f927a9769a3f7b7fffa7087d",
        size_mb: 3_600.0,
    },
    Row {
        id: "qwen3-tts-1.7b",
        name: "Qwen3-TTS 1.7B (base)",
        weights: "qwen3-tts-1.7b-f16.gguf",
        sha256: "830a4aae711464c76e51cd1526a4ec00d67dd6df2e6c7b94c0c9c28c9e1fb2a9",
        size_mb: 3_684.6,
    },
    Row {
        id: "qwen3-tts-1.7b-voicedesign",
        name: "Qwen3-TTS 1.7B (voice design)",
        weights: "qwen3-tts-1.7b-voicedesign-f16.gguf",
        sha256: "39c2b7510121c4c264af4a2cd54b44f2a82b51e836090b7e5da559bd1cfe6eac",
        size_mb: 3_661.7,
    },
];

/// The HF URL of one repo file.
fn file_url(name: &str) -> String {
    format!("https://huggingface.co/{REPO}/resolve/main/{name}")
}

/// The engine's models dir: `TTS_MODELS_DIR` override then
/// `~/.rust-tts-wrapper/qwen3-local`.
fn models_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("TTS_MODELS_DIR") {
        return PathBuf::from(base).join("qwen3-local");
    }
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var_os(k).map(|h| (!h.is_empty()).then(|| PathBuf::from(h))))
        .flatten()
        .map_or_else(
            || PathBuf::from(".qwen3-local"),
            |h| h.join(".rust-tts-wrapper").join("qwen3-local"),
        )
}

fn row_for(id: &str) -> Option<&'static Row> {
    ROWS.iter().find(|r| r.id == id)
}

/// A checkpoint is installed when its folder holds a manifest (adopted or
/// installed) or the weights + tokenizer pair.
fn installed(id: &str) -> bool {
    let dir = models_dir().join(id);
    dir.join(MANIFEST_NAME).is_file()
        || (dir.join(WEIGHTS_SLOT).is_file() && dir.join(TOKENIZER).is_file())
}

fn entry_for(row: &Row) -> ModelEntry {
    let is_installed = installed(row.id);
    let availability = if is_installed {
        Availability::Ready
    } else {
        crate::local_models::simple_availability(crate::local_models::ModelFacts {
            installed: false,
            deprecated: false,
            has_url: true,
            has_sha256: true,
        })
    };
    ModelEntry {
        engine: "qwen3-local",
        id: row.id.to_string(),
        name: row.name.to_string(),
        model_type: "qwen3-tts".to_string(),
        quality: String::new(),
        languages: supported_languages()
            .iter()
            .map(|(_, bcp47, display, _)| ((*bcp47).to_string(), (*display).to_string()))
            .collect(),
        num_speakers: 1,
        sample_rate: 24_000,
        filesize_mb: row.size_mb + TOKENIZER_MB,
        license: "Apache-2.0".to_string(),
        installed: is_installed,
        update_available: false,
        experimental: false,
        availability,
    }
}

impl ModelSource for Qwen3ModelSource {
    fn engine_id(&self) -> &'static str {
        "qwen3-local"
    }

    fn list(&self) -> Vec<ModelEntry> {
        ROWS.iter().map(entry_for).collect()
    }

    fn entry(&self, id: &str) -> Option<ModelEntry> {
        row_for(id).map(entry_for)
    }

    fn install(
        &self,
        id: &str,
        progress: ProgressFn<'_>,
        cancel: CancelFn<'_>,
    ) -> Result<(), InstallError> {
        with_install_lock(|| install_locked(id, progress, cancel)).and_then(std::convert::identity)
    }

    fn uninstall(&self, id: &str) -> Result<(), InstallError> {
        // Serialize with installs: a concurrent install would otherwise
        // recreate files under us (and a failed install leaves staging +
        // parts that uninstall must reclaim).
        with_install_lock(|| {
            let dir = models_dir().join(id);
            if !dir.exists() {
                return Err(InstallError::ModelNotFound);
            }
            std::fs::remove_dir_all(&dir).map_err(|e| {
                InstallError::InUse(format!("cannot remove {}: {e}", dir.display()))
            })?;
            let root = models_dir();
            std::fs::remove_dir_all(root.join(format!(".staging-{id}"))).ok();
            for local in [WEIGHTS_SLOT, TOKENIZER] {
                std::fs::remove_file(root.join(format!(".{id}-{local}.part"))).ok();
            }
            Ok(())
        })
        .and_then(std::convert::identity)
    }

    /// Adopt a user-provisioned checkpoint folder: the weights and the
    /// tokenizer GGUF must be present, then the neutral manifest.
    fn adopt(&self, id: &str) -> Result<(), InstallError> {
        if row_for(id).is_none() {
            return Err(InstallError::ModelNotFound);
        }
        let dir = models_dir().join(id);
        if !dir.join(WEIGHTS_SLOT).is_file() || !dir.join(TOKENIZER).is_file() {
            return Err(InstallError::UnsupportedUrl(format!(
                "{WEIGHTS_SLOT} and {TOKENIZER} must be present under {} \
                 (the runtime's fixed filenames)",
                dir.display()
            )));
        }
        InstallManifest {
            id: id.to_string(),
            engine: "qwen3-local".to_string(),
            sha256: String::new(),
            files: Vec::new(),
            installed_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        }
        .write_to(&dir)?;
        Ok(())
    }

    fn models_dir(&self) -> PathBuf {
        models_dir()
    }

    fn voices(&self) -> Vec<CatalogueVoice> {
        ROWS.iter()
            .filter(|r| installed(r.id))
            .map(|r| CatalogueVoice {
                engine: "qwen3-local",
                voice: "default".to_string(),
                model: r.id.to_string(),
                name: r.name.to_string(),
                language_codes: supported_languages()
                    .iter()
                    .map(|(_, bcp47, _, _)| {
                        (
                            (*bcp47).to_string(),
                            crate::types::locale_display_name(bcp47),
                        )
                    })
                    .collect(),
            })
            .collect()
    }
}

/// Resolve an installed checkpoint id to its models directory (the
/// factory's `modelId` fallback). `None` when the row or files are
/// absent.
#[must_use]
pub(crate) fn resolve_installed_files(id: &str) -> Option<String> {
    row_for(id)?;
    installed(id).then(|| models_dir().join(id).to_string_lossy().into_owned())
}

/// Stage the checkpoint's files into `.staging-<id>`, preserving verified
/// files from a previous attempt (#194) and pruning stale entries. The
/// fetcher is injectable so a hermetic test can drive the real loop.
#[allow(clippy::cast_precision_loss)]
fn stage_files(
    fetcher: &dyn crate::local_models::install::HttpFetch,
    dir: &std::path::Path,
    id: &str,
    specs: &[(&str, &str, &str, f64)],
    progress: ProgressFn<'_>,
    cancel: CancelFn<'_>,
) -> Result<Vec<String>, InstallError> {
    use crate::local_models::install::fetch_or_reuse;
    let staging = dir.join(format!(".staging-{id}"));
    // Keep staging across attempts: fetch_or_reuse re-verifies completed
    // files against their digests (#194) instead of re-downloading them.
    // Stale entries from an older checkpoint layout are pruned.
    std::fs::create_dir_all(&staging).map_err(|e| InstallError::Io("staging mkdir".into(), e))?;
    if let Ok(rd) = std::fs::read_dir(&staging) {
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name();
            if !specs.iter().any(|s| std::ffi::OsStr::new(s.1) == name) {
                let path = e.path();
                if path.is_dir() {
                    std::fs::remove_dir_all(&path).ok();
                } else {
                    std::fs::remove_file(&path).ok();
                }
            }
        }
    }
    let total: f64 = specs.iter().map(|s| s.3).sum::<f64>().max(1.0);
    let mut done = 0.0f64;
    let mut files: Vec<String> = Vec::new();
    for (remote, local, sha, mb) in specs {
        let band_start = 0.02 + 0.93 * done / total;
        let band_end = 0.02 + 0.93 * (done + mb) / total;
        let banded =
            |f: f64, stage: &str| progress(band_start + (band_end - band_start) * f, stage);
        let part = dir.join(format!(".{id}-{local}.part"));
        fetch_or_reuse(
            fetcher,
            &file_url(remote),
            sha,
            &part,
            &staging.join(local),
            (mb * 1_000_000.0).round() as u64,
            &banded,
            cancel,
        )?;
        files.push((*local).to_string());
        done += mb;
    }
    Ok(files)
}

/// The locked install: the row's weights into the runtime's fixed slot and
/// the shared tokenizer, each sha256-gated, then the manifest and an
/// atomic swap.
#[allow(clippy::cast_precision_loss)]
fn install_locked(
    id: &str,
    progress: ProgressFn<'_>,
    cancel: CancelFn<'_>,
) -> Result<(), InstallError> {
    use crate::local_models::install::{atomic_swap, preflight_disk, InstallManifest, UreqFetcher};
    let Some(row) = row_for(id) else {
        return Err(InstallError::ModelNotFound);
    };
    let total_mb = row.size_mb + TOKENIZER_MB;
    let dir = models_dir();
    preflight_disk(&dir, (total_mb * 1_000_000.0).round() as u64 * 2)?;

    // (repo file, installed name, sha256, size MB)
    let specs = [
        (row.weights, WEIGHTS_SLOT, row.sha256, row.size_mb),
        (TOKENIZER, TOKENIZER, TOKENIZER_SHA256, TOKENIZER_MB),
    ];
    let files = stage_files(&UreqFetcher, &dir, id, &specs, progress, cancel)?;
    let staging = dir.join(format!(".staging-{id}"));

    InstallManifest {
        id: id.to_string(),
        engine: "qwen3-local".to_string(),
        sha256: row.sha256.to_string(),
        files,
        installed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    }
    .write_to(&staging)?;
    atomic_swap(&staging, &dir.join(id))?;
    progress(1.0, "done");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_distinct_and_carry_the_language_presets() {
        let entries = Qwen3ModelSource.list();
        assert_eq!(entries.len(), 3);
        let mut ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        for e in &entries {
            assert_eq!(e.engine, "qwen3-local");
            assert_eq!(e.license, "Apache-2.0");
            assert_eq!(e.languages.len(), 10, "the 10 supported locales");
            assert_eq!(e.languages[0].0, "en");
        }
    }

    #[test]
    fn rows_are_installable_with_pinned_hashes() {
        for e in Qwen3ModelSource.list() {
            if !e.installed {
                assert!(
                    matches!(e.availability, Availability::NeedsDownload),
                    "{}: {:?}",
                    e.id,
                    e.availability
                );
            }
            assert!(e.filesize_mb > 0.0);
        }
        // every row's weights digest is a real sha256
        for r in ROWS {
            assert_eq!(r.sha256.len(), 64, "{}", r.id);
        }
        assert_eq!(TOKENIZER_SHA256.len(), 64);
    }

    /// Live install from Hugging Face: URL, sha256, manifest and the
    /// modelId resolution, end to end. Opt-in (network, ~3.9 GB):
    /// `QWEN3_INSTALL_TEST=1 QWEN3_TTS_LIB=... cargo test --features
    /// qwen3-local --lib install_from_hf -- --nocapture`
    #[test]
    fn install_from_hf_verifies_and_resolves() {
        if std::env::var_os("QWEN3_INSTALL_TEST").is_none() {
            eprintln!("QWEN3_INSTALL_TEST not set; skipping");
            return;
        }
        // ~4 GB of models + part files: the home filesystem, not /tmp.
        let base = std::env::var_os("HOME")
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
            .join(".cache")
            .join("rust-tts-wrapper")
            .join("qwen3-install-test");
        std::fs::create_dir_all(&base).expect("scratch dir");
        std::env::set_var("TTS_MODELS_DIR", &base);
        let result = install_locked("qwen3-tts-0.6b", &|_, _| {}, &|| false);
        let resolved = resolve_installed_files("qwen3-tts-0.6b");
        std::env::remove_var("TTS_MODELS_DIR");
        std::fs::remove_dir_all(&base).ok();
        result.expect("verified install from Hugging Face");
        assert!(
            resolved.is_some(),
            "the installed checkpoint resolves by id"
        );
    }

    /// #194, hermetic: a failed attempt's verified file is reused by the retry.
    #[test]
    fn stage_files_preserves_verified_files_across_attempts() {
        use crate::local_models::install::HttpFetch;
        use sha2::Digest as _;
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Fake {
            calls: AtomicUsize,
            fail_on: Option<usize>,
        }
        impl HttpFetch for Fake {
            fn get_range(
                &self,
                _url: &str,
                _from: u64,
                sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
            ) -> Result<Option<u64>, String> {
                let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                if self.fail_on == Some(n) {
                    return Err("simulated interruption".into());
                }
                sink(&[b'a'; 2048])?;
                Ok(Some(2048))
            }
        }
        let sha: String =
            sha2::Sha256::digest([b'a'; 2048])
                .iter()
                .fold(String::new(), |mut s, b| {
                    use std::fmt::Write as _;
                    let _ = write!(s, "{b:02x}");
                    s
                });
        let specs = [
            ("w.gguf", "qwen3-tts-0.6b-f16.gguf", sha.as_str(), 0.002),
            (
                "t.gguf",
                "qwen3-tts-tokenizer-f16.gguf",
                sha.as_str(),
                0.002,
            ),
        ];
        let tmp = tempfile::tempdir().expect("tempdir");
        let first = Fake {
            calls: AtomicUsize::new(0),
            fail_on: Some(2),
        };
        assert!(stage_files(&first, tmp.path(), "t", &specs, &|_, _| {}, &|| false).is_err());
        assert!(tmp
            .path()
            .join(".staging-t/qwen3-tts-0.6b-f16.gguf")
            .is_file());
        let second = Fake {
            calls: AtomicUsize::new(0),
            fail_on: None,
        };
        stage_files(&second, tmp.path(), "t", &specs, &|_, _| {}, &|| false).expect("retry");
        assert_eq!(
            second.calls.load(Ordering::Relaxed),
            1,
            "only the missing file"
        );
    }

    #[test]
    fn unknown_ids_are_not_found() {
        assert!(row_for("nope").is_none());
        assert!(resolve_installed_files("nope").is_none());
        assert!(Qwen3ModelSource.entry("nope").is_none());
    }
}
