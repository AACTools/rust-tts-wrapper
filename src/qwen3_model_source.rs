//! The qwen3-local `ModelSource` implementation (#180): the Qwen3-TTS
//! checkpoints as catalogue rows, adopt-based installation into
//! `models_dir/<id>/`, and the language-preset voices.
//!
//! # Why there is no download URL
//! qwen3-tts.cpp consumes GGUFs it converts itself from the Hugging Face
//! source checkpoints (`Qwen/Qwen3-TTS-12Hz-*` via
//! `scripts/setup_pipeline_models.py` in the qwen3-tts.cpp checkout).
//! No published GGUF is known to match its expected layout, so the rows
//! are honestly `Blocked` with a manual-provisioning reason instead of
//! pointing at an unverified archive. A user converts once, places the
//! files in `models_dir/<id>/`, and calls `adopt`; the rest of the
//! lifecycle (list / create-for-model / installed voices) then works
//! like any other installed model.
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

/// One checkpoint row.
struct Row {
    id: &'static str,
    name: &'static str,
}

/// The checkpoint families qwen3-tts.cpp ships (the weight sets users
/// convert): base 0.6B, base 1.7B and the 1.7B voice-design model.
const ROWS: &[Row] = &[
    Row {
        id: "qwen3-tts-0.6b",
        name: "Qwen3-TTS 0.6B (base)",
    },
    Row {
        id: "qwen3-tts-1.7b",
        name: "Qwen3-TTS 1.7B (base)",
    },
    Row {
        id: "qwen3-tts-1.7b-voicedesign",
        name: "Qwen3-TTS 1.7B (voice design)",
    },
];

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
    dir.join(MANIFEST_NAME).is_file() || (has_weights(&dir) && has_tokenizer(&dir))
}

fn has_weights(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.filter_map(Result::ok).any(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.ends_with(".gguf") && !n.contains("tokenizer")
        })
    })
}

fn has_tokenizer(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.filter_map(Result::ok).any(|e| {
            let n = e.file_name();
            n.to_string_lossy().contains("tokenizer")
        })
    })
}

fn entry_for(row: &Row) -> ModelEntry {
    let is_installed = installed(row.id);
    let availability = if is_installed {
        Availability::Ready
    } else {
        // No verified download exists (see the module docs): an
        // actionable manual-provisioning state, never a fake URL.
        Availability::Blocked {
            reason: "manual-provision".into(),
        }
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
        filesize_mb: 0.0,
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
        _progress: ProgressFn<'_>,
        _cancel: CancelFn<'_>,
    ) -> Result<(), InstallError> {
        with_install_lock(|| {
            if row_for(id).is_none() {
                return Err(InstallError::ModelNotFound);
            }
            // Honest refusal: no verified download source exists.
            Err(InstallError::UnsupportedUrl(
                "no verified download for Qwen3-TTS GGUFs: convert them with \
                 scripts/setup_pipeline_models.py, place them under the model dir, \
                 then adopt"
                    .into(),
            ))
        })
        .and_then(std::convert::identity)
    }

    fn uninstall(&self, id: &str) -> Result<(), InstallError> {
        let dir = models_dir().join(id);
        if !dir.exists() {
            return Err(InstallError::ModelNotFound);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| InstallError::InUse(format!("cannot remove {}: {e}", dir.display())))
    }

    /// Adopt a user-provisioned checkpoint folder: the weights and the
    /// tokenizer GGUF must be present, then the neutral manifest.
    fn adopt(&self, id: &str) -> Result<(), InstallError> {
        if row_for(id).is_none() {
            return Err(InstallError::ModelNotFound);
        }
        let dir = models_dir().join(id);
        if !has_weights(&dir) || !has_tokenizer(&dir) {
            return Err(InstallError::UnsupportedUrl(format!(
                "the weights and tokenizer GGUFs must be present under {}",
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
    fn unprovisioned_rows_are_blocked_never_fake_installable() {
        for e in Qwen3ModelSource.list() {
            if !e.installed {
                assert!(
                    matches!(&e.availability, Availability::Blocked { reason } if reason == "manual-provision"),
                    "{}: {:?}",
                    e.id,
                    e.availability
                );
            }
        }
    }

    #[test]
    fn install_without_a_verified_source_is_refused() {
        let err = Qwen3ModelSource
            .install("qwen3-tts-0.6b", &|_, _| {}, &|| false)
            .unwrap_err();
        assert!(format!("{err:?}").contains("no verified download"));
    }

    #[test]
    fn unknown_ids_are_not_found() {
        assert!(row_for("nope").is_none());
        assert!(resolve_installed_files("nope").is_none());
        assert!(Qwen3ModelSource.entry("nope").is_none());
    }
}
