//! The phonon `ModelSource` implementation (#180): the Phonon checkpoints
//! as catalogue rows, per-file checksum-gated installs into
//! `models_dir/<id>/`, and voices for the installed set.
//!
//! # Licence split (documented, never hidden)
//! - `phonon-31m-en` (English): the model is **Apache-2.0** and ungated.
//! - `phonon-40m-<lang>` (15 languages): the models are **CC-BY-NC 4.0
//!   (non-commercial)** and **gated** on Hugging Face (accept the terms
//!   on the model page; set `HF_TOKEN` to download). Rows for them are
//!   reported as gated with the licence carried verbatim, never silently
//!   replaced by the English checkpoint.
//!
//! The wrapper code around them is MIT OR Apache-2.0.

use crate::local_models::install::{
    atomic_swap, fetch_verified, preflight_disk, with_install_lock, InstallManifest, UreqFetcher,
    MANIFEST_NAME,
};
use crate::local_models::Availability;
use crate::local_models::{
    CancelFn, CatalogueVoice, InstallError, ModelEntry, ModelSource, ProgressFn,
};
use std::path::PathBuf;

/// The singleton source.
pub(crate) static PHONON_SOURCE: PhononModelSource = PhononModelSource;

pub(crate) struct PhononModelSource;

/// One downloadable file of a checkpoint.
struct FileSpec {
    name: &'static str,
    sha256: &'static str,
    bytes: u64,
}

/// One Phonon checkpoint.
struct CheckpointSpec {
    id: &'static str,
    /// The HF repo (`gradium/<repo>`).
    repo: &'static str,
    /// BCP-47 locale of the checkpoint's language.
    locale: &'static str,
    licence: &'static str,
    /// Needs Hugging Face terms acceptance + a token.
    gated: bool,
    /// Verified file list (empty for gated checkpoints we cannot fetch
    /// to verify).
    files: &'static [FileSpec],
}

/// The file set of an ungated checkpoint (from the C guide's download
/// line). Digests computed from the downloaded v1 files.
const PHONON_31M_EN_FILES: &[FileSpec] = &[
    FileSpec {
        name: "config.json",
        sha256: "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
        bytes: 4_634,
    },
    FileSpec {
        name: "tokenizer.json",
        sha256: "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
        bytes: 277_967,
    },
    FileSpec {
        name: "model.q8.gguf",
        sha256: "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae",
        bytes: 64_512_352,
    },
    FileSpec {
        name: "default-voice.safetensors",
        sha256: "dc537478eaadc1a5257fcda2e3501ab81e14c111a5d95a5838f350db2afd0f1a",
        bytes: 256_136,
    },
];

/// The 15 language checkpoints of Phonon 40m (CC-BY-NC 4.0, gated).
/// The locale is the checkpoint's language; the ids are stable.
const PHONON_40M: &[(&str, &str, &str)] = &[
    ("phonon-40m-en", "en", "English"),
    ("phonon-40m-fr", "fr", "French"),
    ("phonon-40m-de", "de", "German"),
    ("phonon-40m-es", "es", "Spanish"),
    ("phonon-40m-pt", "pt", "Portuguese"),
    ("phonon-40m-ar", "ar", "Arabic"),
    ("phonon-40m-nl", "nl", "Dutch"),
    ("phonon-40m-fi", "fi", "Finnish"),
    ("phonon-40m-hi", "hi", "Hindi"),
    ("phonon-40m-it", "it", "Italian"),
    ("phonon-40m-ja", "ja", "Japanese"),
    ("phonon-40m-ko", "ko", "Korean"),
    ("phonon-40m-no", "no", "Norwegian"),
    ("phonon-40m-pl", "pl", "Polish"),
    ("phonon-40m-sv", "sv", "Swedish"),
];

/// The Hugging Face token for gated downloads: `HF_TOKEN` (the
/// standard) or `HUGGING_FACE_HUB_TOKEN`. It never bypasses the gate:
/// Hugging Face still refuses until the account has accepted the
/// model's terms (GH #186).
fn gated_token() -> Option<String> {
    ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|t| !t.is_empty())
}

/// Probe a gated checkpoint with the token: a 401/403 means the terms
/// were not accepted (or the token is bad), which is reported as such
/// rather than as a generic download failure.
fn probe_gated(repo: &str, token: &str) -> Result<(), InstallError> {
    let url = format!("https://huggingface.co/gradium/{repo}/resolve/main/config.json");
    match crate::local_models::install::hf_agent()
        .head(&url)
        .set("User-Agent", "rust-tts-wrapper")
        .set("Authorization", &format!("Bearer {token}"))
        .call()
    {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(401 | 403, _)) => Err(InstallError::UnsupportedUrl(
            "gated: this token is not approved for the model (accept its terms on the \
             Hugging Face page) or the token is invalid"
                .into(),
        )),
        Err(ureq::Error::Status(404, _)) => Err(InstallError::UnsupportedUrl(
            "gated: the checkpoint files were not found at the expected Hugging Face path".into(),
        )),
        Err(e) => Err(InstallError::UnsupportedUrl(format!(
            "gated: the access probe failed ({e})"
        ))),
    }
}

/// The engine's models dir: `TTS_MODELS_DIR` override then
/// `~/.rust-tts-wrapper/phonon`.
fn models_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("TTS_MODELS_DIR") {
        return PathBuf::from(base).join("phonon");
    }
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var_os(k).map(|h| (!h.is_empty()).then(|| PathBuf::from(h))))
        .flatten()
        .map_or_else(
            || PathBuf::from(".phonon"),
            |h| h.join(".rust-tts-wrapper").join("phonon"),
        )
}

/// A checkpoint's row, resolved by id.
struct Row {
    id: &'static str,
    repo: &'static str,
    locale: &'static str,
    name: String,
    licence: &'static str,
    gated: bool,
    files: &'static [FileSpec],
}

fn rows() -> Vec<Row> {
    let mut rows = vec![Row {
        id: "phonon-31m-en",
        repo: "phonon-31m-en",
        locale: "en",
        name: "Phonon 31m (English)".to_string(),
        licence: "Apache-2.0",
        gated: false,
        files: PHONON_31M_EN_FILES,
    }];
    for (id, locale, display) in PHONON_40M {
        rows.push(Row {
            id,
            repo: id,
            locale,
            name: format!("Phonon 40m ({display})"),
            licence: "CC-BY-NC-4.0",
            gated: true,
            files: &[],
        });
    }
    rows
}

/// The files that make a checkpoint installed (the required quartet).
fn installed(id: &str) -> bool {
    let dir = models_dir().join(id);
    dir.join(MANIFEST_NAME).is_file() || dir.join("model.q8.gguf").is_file()
}

fn row_for(id: &str) -> Option<Row> {
    rows().into_iter().find(|r| r.id == id)
}

fn entry_for(row: &Row) -> ModelEntry {
    let is_installed = installed(row.id);
    let has_sha = row.files.iter().all(|f| !f.sha256.is_empty()) && !row.files.is_empty();
    let availability = if is_installed {
        Availability::Ready
    } else if row.gated {
        // Actionable state: the user must accept the model's terms on
        // Hugging Face and provide HF_TOKEN. Never silently swap in the
        // English checkpoint. With a token present the remaining unknown
        // (approval? pinned digests?) is resolved at install time.
        Availability::Blocked {
            reason: if gated_token().is_some() {
                "gated".into()
            } else {
                "gated:no-token".into()
            },
        }
    } else {
        crate::local_models::simple_availability(crate::local_models::ModelFacts {
            installed: false,
            deprecated: false,
            has_url: true,
            has_sha256: has_sha,
        })
    };
    #[allow(clippy::cast_precision_loss)]
    let filesize_mb = row.files.iter().map(|f| f.bytes as f64).sum::<f64>() / 1_000_000.0;
    ModelEntry {
        engine: "phonon",
        id: row.id.to_string(),
        name: row.name.clone(),
        model_type: "phonon".to_string(),
        quality: String::new(),
        languages: vec![(
            row.locale.to_string(),
            crate::types::locale_display_name(row.locale),
        )],
        num_speakers: 1,
        sample_rate: crate::phonon_engine::PHONON_SAMPLE_RATE,
        filesize_mb,
        license: row.licence.to_string(),
        installed: is_installed,
        update_available: false,
        experimental: row.gated,
        availability,
    }
}

/// The HF URL of one checkpoint file.
fn file_url(repo: &str, name: &str) -> String {
    format!("https://huggingface.co/gradium/{repo}/resolve/main/{name}")
}

impl ModelSource for PhononModelSource {
    fn engine_id(&self) -> &'static str {
        "phonon"
    }

    fn list(&self) -> Vec<ModelEntry> {
        rows().iter().map(entry_for).collect()
    }

    fn entry(&self, id: &str) -> Option<ModelEntry> {
        row_for(id).map(|r| entry_for(&r))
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
        let dir = models_dir().join(id);
        if !dir.exists() {
            return Err(InstallError::ModelNotFound);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| InstallError::InUse(format!("cannot remove {}: {e}", dir.display())))?;
        let root = models_dir();
        std::fs::remove_dir_all(root.join(format!(".staging-{id}"))).ok();
        if let Some(row) = row_for(id) {
            for f in row.files {
                std::fs::remove_file(root.join(format!(".{id}-{}.part", f.name))).ok();
            }
        }
        Ok(())
    }

    /// Adopt a checkpoint folder a user provisioned themselves (the
    /// manual route for gated models, or a converted/extra checkpoint):
    /// the required files must be present, then the neutral manifest.
    fn adopt(&self, id: &str) -> Result<(), InstallError> {
        let Some(row) = row_for(id) else {
            return Err(InstallError::ModelNotFound);
        };
        let dir = models_dir().join(id);
        let required = ["config.json", "tokenizer.json", "default-voice.safetensors"];
        let has_weights =
            dir.join("model.q8.gguf").is_file() || dir.join("model.safetensors").is_file();
        if !has_weights || !required.iter().all(|f| dir.join(f).is_file()) {
            return Err(InstallError::UnsupportedUrl(format!(
                "the checkpoint files (config.json, tokenizer.json, weights, \
                 default-voice.safetensors) must be present under {}",
                dir.display()
            )));
        }
        InstallManifest {
            id: id.to_string(),
            engine: "phonon".to_string(),
            sha256: row
                .files
                .iter()
                .find(|f| f.name == "model.q8.gguf")
                .map_or_else(String::new, |f| f.sha256.to_string()),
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
        rows()
            .iter()
            .filter(|r| installed(r.id))
            .map(|r| CatalogueVoice {
                engine: "phonon",
                voice: "default".to_string(),
                model: r.id.to_string(),
                name: r.name.clone(),
                language_codes: vec![(
                    r.locale.to_string(),
                    crate::types::locale_display_name(r.locale),
                )],
            })
            .collect()
    }
}

/// Resolve an installed checkpoint id to its folder path — the
/// factory's `modelId` fallback. `None` when the row or the files are
/// absent (the caller falls back to the explicit-path error).
#[must_use]
pub(crate) fn resolve_installed_files(id: &str) -> Option<String> {
    row_for(id)?;
    let dir = models_dir().join(id);
    let has_weights =
        dir.join("model.q8.gguf").is_file() || dir.join("model.safetensors").is_file();
    if has_weights && dir.join("config.json").is_file() && dir.join("tokenizer.json").is_file() {
        Some(dir.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// The locked install: every file of the checkpoint, each sha256-gated
/// (no unverifiable bytes), then the neutral manifest and an atomic swap.
#[allow(clippy::cast_precision_loss)]
fn install_locked(
    id: &str,
    progress: ProgressFn<'_>,
    cancel: CancelFn<'_>,
) -> Result<(), InstallError> {
    let Some(row) = row_for(id) else {
        return Err(InstallError::ModelNotFound);
    };
    // Gated rows (GH #186): a token is required, the account must be
    // approved, and the files must carry pinned digests before anything
    // downloads. Each failure is its own actionable state.
    let token = if row.gated {
        let Some(token) = gated_token() else {
            return Err(InstallError::UnsupportedUrl(
                "gated: accept the model's terms on Hugging Face, then set HF_TOKEN".into(),
            ));
        };
        probe_gated(row.repo, &token)?;
        Some(token)
    } else {
        None
    };
    if row.files.is_empty() || row.files.iter().any(|f| f.sha256.is_empty()) {
        return Err(InstallError::UnsupportedUrl(if token.is_some() {
            "gated: access looks approved, but no sha256 digest is pinned for \
             these files yet (a maintainer with access must pin them)"
                .into()
        } else {
            "no verified file list for this checkpoint".into()
        }));
    }

    let total_bytes: u64 = row.files.iter().map(|f| f.bytes).sum();
    let dir = models_dir();
    preflight_disk(&dir, total_bytes * 2)?;

    let staging = dir.join(format!(".staging-{id}"));
    std::fs::remove_dir_all(&staging).ok();
    std::fs::create_dir_all(&staging).map_err(|e| InstallError::Io("staging mkdir".into(), e))?;

    let mut files: Vec<String> = Vec::new();
    let mut done = 0u64;
    for spec in row.files {
        let band_start = 0.02 + 0.93 * done as f64 / total_bytes as f64;
        let band_end = 0.02 + 0.93 * (done + spec.bytes) as f64 / total_bytes as f64;
        let banded =
            |f: f64, stage: &str| progress(band_start + (band_end - band_start) * f, stage);
        let part = dir.join(format!(".{id}-{}.part", spec.name));
        let url = file_url(row.repo, spec.name);
        let fetched = match &token {
            Some(token) => {
                let fetcher = crate::local_models::install::BearerFetcher { token };
                fetch_verified(
                    &fetcher,
                    &url,
                    spec.sha256,
                    &part,
                    spec.bytes,
                    &banded,
                    cancel,
                )
            }
            None => fetch_verified(
                &UreqFetcher,
                &url,
                spec.sha256,
                &part,
                spec.bytes,
                &banded,
                cancel,
            ),
        };
        fetched?;
        std::fs::rename(&part, staging.join(spec.name))
            .map_err(|e| InstallError::Io("stage rename".into(), e))?;
        files.push(spec.name.to_string());
        done += spec.bytes;
    }

    let manifest = InstallManifest {
        id: id.to_string(),
        engine: "phonon".to_string(),
        sha256: row
            .files
            .iter()
            .find(|f| f.name == "model.q8.gguf")
            .map_or_else(String::new, |f| f.sha256.to_string()),
        files,
        installed_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    };
    manifest.write_to(&staging)?;
    atomic_swap(&staging, &dir.join(id))?;
    progress(1.0, "done");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_shape() {
        let rows = rows();
        assert_eq!(rows.len(), 16, "31m English + the 15 40m checkpoints");
        let en31 = rows.iter().find(|r| r.id == "phonon-31m-en").unwrap();
        assert!(!en31.gated);
        assert_eq!(en31.licence, "Apache-2.0");
        assert_eq!(en31.files.len(), 4, "the verified quartet");
        assert!(en31.files.iter().all(|f| f.sha256.len() == 64));
        // Every 40m checkpoint is gated and non-commercial.
        for r in rows.iter().filter(|r| r.id.starts_with("phonon-40m-")) {
            assert!(r.gated, "{} gated", r.id);
            assert_eq!(r.licence, "CC-BY-NC-4.0");
            assert!(r.files.is_empty(), "no unverifiable file list");
        }
        // Ids are distinct, and every row carries its own locale (English
        // has two checkpoints, 31m and 40m, so locales may repeat — the id
        // always names the checkpoint, never a silent substitution).
        let mut ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), rows.len(), "one id per checkpoint");
        assert!(rows.iter().all(|r| !r.locale.is_empty()));
        assert_eq!(
            rows.iter().filter(|r| r.locale == "en").count(),
            2,
            "the English 31m and 40m checkpoints"
        );
    }

    #[test]
    fn entry_reports_gated_and_installable() {
        let en = row_for("phonon-31m-en").unwrap();
        let e = entry_for(&en);
        assert_eq!(e.engine, "phonon");
        assert_eq!(e.license, "Apache-2.0");
        assert!(matches!(
            e.availability,
            Availability::NeedsDownload | Availability::Ready
        ));
        assert!(!e.experimental);

        let es = row_for("phonon-40m-es").unwrap();
        let e = entry_for(&es);
        assert_eq!(e.license, "CC-BY-NC-4.0");
        assert_eq!(e.languages[0].0, "es", "the Spanish locale, not English");
        assert!(e.experimental, "non-commercial rows are badged");
        if !e.installed {
            assert!(matches!(e.availability, Availability::Blocked { .. }));
        }
    }

    #[test]
    fn unknown_ids_are_not_found() {
        assert!(row_for("phonon-nope").is_none());
        assert!(resolve_installed_files("phonon-nope").is_none());
    }

    /// Live install of the English checkpoint from Hugging Face: the
    /// URL, the sha256 manifest, the manifest write and the modelId
    /// resolution, end to end. Opt-in (network, ~65 MB):
    /// `PHONON_INSTALL_TEST=1 cargo test --features phonon --lib
    /// install_from_hf -- --nocapture`
    #[test]
    fn install_from_hf_verifies_and_resolves() {
        if std::env::var_os("PHONON_INSTALL_TEST").is_none() {
            eprintln!("PHONON_INSTALL_TEST not set; skipping");
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::set_var("TTS_MODELS_DIR", tmp.path());
        let result = install_locked("phonon-31m-en", &|_, _| {}, &|| false);
        let resolved = resolve_installed_files("phonon-31m-en");
        std::env::remove_var("TTS_MODELS_DIR");
        result.expect("verified install from Hugging Face");
        assert!(
            resolved.is_some(),
            "the installed checkpoint resolves by id"
        );
    }

    /// Interrupted install and retry: cancel mid-download (after a few
    /// chunks), then retry to completion (the `.part` files resume).
    /// Opt-in (network): `PHONON_INSTALL_TEST=1 cargo test --features
    /// phonon --lib interrupted_install_retries -- --nocapture`
    #[test]
    fn interrupted_install_retries() {
        if std::env::var_os("PHONON_INSTALL_TEST").is_none() {
            eprintln!("PHONON_INSTALL_TEST not set; skipping");
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::set_var("TTS_MODELS_DIR", tmp.path());
        // Attempt 1: cancel once a few chunks have been written, so the
        // part files exist with partial content.
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let first = install_locked("phonon-31m-en", &|_, _| {}, &|| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 3
        });
        let partial = std::fs::read_dir(models_dir()).is_ok_and(|rd| {
            rd.filter_map(Result::ok)
                .any(|e| e.file_name().to_string_lossy().ends_with(".part"))
        });
        // Attempt 2: retry to completion.
        let second = install_locked("phonon-31m-en", &|_, _| {}, &|| false);
        let resolved = resolve_installed_files("phonon-31m-en");
        std::env::remove_var("TTS_MODELS_DIR");
        assert!(first.is_err(), "the cancelled attempt must fail");
        assert!(partial, "a .part file was left for the retry to resume");
        second.expect("the retry completes");
        assert!(resolved.is_some(), "installed after the retry");
    }

    /// Env lock + a clean token environment for the gated tests. The
    /// saved values restore in `Drop`, so a failing assertion cannot
    /// leave the token environment mutated for later tests (and the
    /// lock is held until after the restore).
    struct GatedEnv {
        saved: Vec<(String, Option<std::ffi::OsString>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for GatedEnv {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    fn gated_env() -> GatedEnv {
        let lock = crate::local_models::test_util::env_lock();
        let saved = ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"]
            .iter()
            .map(|k| ((*k).to_string(), std::env::var_os(k)))
            .collect();
        for k in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
            std::env::remove_var(k);
        }
        GatedEnv { saved, _lock: lock }
    }

    /// No token: the actionable "accept the terms, then set HF_TOKEN".
    #[test]
    fn gated_install_without_a_token_is_actionable() {
        let _env = gated_env();
        let err = install_locked("phonon-40m-fr", &|_, _| {}, &|| false).unwrap_err();
        let msg = format!("{err:?}");
        assert!(msg.contains("gated") && msg.contains("HF_TOKEN"), "{msg}");
    }

    /// The availability reason carries the token state.
    #[test]
    fn gated_availability_distinguishes_the_token_state() {
        let _env = gated_env();
        let row = row_for("phonon-40m-fr").unwrap();
        let without = entry_for(&row).availability;
        std::env::set_var("HF_TOKEN", "hf_test_token");
        let with = entry_for(&row).availability;
        assert!(
            matches!(&without, Availability::Blocked { reason } if reason == "gated:no-token"),
            "{without:?}"
        );
        assert!(
            matches!(&with, Availability::Blocked { reason } if reason == "gated"),
            "{with:?}"
        );
    }

    /// A token that is not approved (a bogus one stands in) is reported as
    /// an approval problem, not a generic download failure. Real network:
    /// `PHONON_GATED_TEST=1 cargo test --features phonon --lib gated_token`.
    #[test]
    fn gated_token_without_approval_is_reported() {
        if std::env::var_os("PHONON_GATED_TEST").is_none() {
            eprintln!("PHONON_GATED_TEST not set; skipping");
            return;
        }
        let _env = gated_env();
        std::env::set_var("HF_TOKEN", "hf_invalid_token_for_test");
        let err = install_locked("phonon-40m-fr", &|_, _| {}, &|| false).unwrap_err();
        let msg = format!("{err:?}");
        assert!(
            msg.contains("not approved") || msg.contains("invalid"),
            "{msg}"
        );
    }
}
