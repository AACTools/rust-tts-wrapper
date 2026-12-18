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
    atomic_swap, fetch_or_reuse, preflight_disk, with_install_lock, InstallManifest, UreqFetcher,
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
#[derive(Clone)]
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
///
/// Gated: each row needs the Hugging Face terms accepted and a token. The
/// digests are pinned from the upstream files (verified with approved
/// access: the first 13 on 2026-12-13, `en`/`pl` on 2026-12-18, #199).
/// One gated checkpoint: id, locale, display name, and
/// `[file, sha256, bytes; 4]` for the four files.
type Phonon40mRow = (
    &'static str,
    &'static str,
    &'static str,
    [(&'static str, &'static str, u64); 4],
);

const PHONON_40M: &[Phonon40mRow] = &[
    // All 15 checkpoints (digests pinned from the upstream files):
    (
        "phonon-40m-ar",
        "ar",
        "Arabic",
        [
            (
                "config.json",
                "45fde111d1b399b00ff73436b11b00cf0f7a9ee72d3ed5964ee5968eb16ec22c",
                4_241,
            ),
            (
                "tokenizer.json",
                "971bee545fecee3bdd96d542117c1bccab7bb2951684763d40b5beb450732845",
                285_221,
            ),
            (
                "model.q8.gguf",
                "116cf5247d91a9183950552a6f82ecfcbbec6ee1d2b10c4afce3bc9cfaa91385",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "5e7ab363c3cc115106192eaa89e54e4f4be3a9d2e3f74036d8e7edf8cf50e452",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-de",
        "de",
        "German",
        [
            (
                "config.json",
                "5457abb7d5987381d1ddf839dfacdac7f3b66f03703e425b69fc0e5cf18730f9",
                4_241,
            ),
            (
                "tokenizer.json",
                "cfb2f0f21ec5a7e43549a73545af2c9a383fa931a24bad9f476aa10f4af9475f",
                278_111,
            ),
            (
                "model.q8.gguf",
                "9539ea17382814d94894b419a13a4329b0a3af38f217e98c406161f9ae542bb0",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "28af62a4ed8af73b560dd5f78f48045969a74306f2d85aedcb4c820025f74870",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-es",
        "es",
        "Spanish",
        [
            (
                "config.json",
                "353a6153d9bfacdfe9bd2426e4ae1d1c055c86a17cdb172ca3eacd1dfb454a22",
                4_634,
            ),
            (
                "tokenizer.json",
                "e6a00cd1a15986fa1e79ba338fa8174a2dd8c6c4630a66bf9c36237b2ebc4a15",
                278_837,
            ),
            (
                "model.q8.gguf",
                "b90d5897e5e663c56a8975a8b2d6f7db557b9bad59ad82a82361ac56614c2a5c",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "be8c5f329070f40c39007bea13cee9503fe71599704cfe55c67d6eb51f5e6eb2",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-fi",
        "fi",
        "Finnish",
        [
            (
                "config.json",
                "d9d3aa9b565f624a2afcae8d5f93a282675c88cca6f1af7abfdb82b0d5f7f4d1",
                4_241,
            ),
            (
                "tokenizer.json",
                "b9febedf1f18a9235022c91c088feceff98aaae37b886f86055ddbe0cfbaeed3",
                278_854,
            ),
            (
                "model.q8.gguf",
                "e1741457d1f6173e252e1791c7bab97031d72801e4805cf499faea1c1a7f898a",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "614ce7d89f700ac80e0f218f99d02ddaf4adc88781e5783f5ee038b61d169e6c",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-fr",
        "fr",
        "French",
        [
            (
                "config.json",
                "5915619c48c42faac1c5cb3d1526d1d90a18d21422addfd10db1c811a1466bb5",
                4_241,
            ),
            (
                "tokenizer.json",
                "a5e8c6060bf927ed367314f21355148fdf4acff6fadb94e49c86bc7182449433",
                277_749,
            ),
            (
                "model.q8.gguf",
                "5582f05aae9bd8fffcdf19782e5ca4c14a9c15c2233d9be6bd98e656762f5c97",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "a8c97074fdb4044fc8da2873bdccd8b2a64beeedab859d241d5fc11c0c400aad",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-hi",
        "hi",
        "Hindi",
        [
            (
                "config.json",
                "af04904d98dc68b36d1239f941f4fddad25b6cacd36c67d8eb5cfcc0304940f0",
                4_241,
            ),
            (
                "tokenizer.json",
                "170b9dc2fcf92087bf56ee11d7a0e44bb33e7df6cce9ba3b0c37befe086dff40",
                295_103,
            ),
            (
                "model.q8.gguf",
                "8c4f4ebd57b30003033bfb8734de8fbdb293594440148d8e5136a20e8ffb2baa",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "af8452079ab3e69f60509e8d7467129c7a883abff54fdea822f1811880e07b80",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-it",
        "it",
        "Italian",
        [
            (
                "config.json",
                "5cb3833b32139c902815ae3673afdba2f5c5a5d4b2ce79a9240275664bab3c39",
                4_241,
            ),
            (
                "tokenizer.json",
                "91d9ff6dbd9fcf95edac08103b705daed91c63f7b274e9d92efbf8bbf96fd707",
                278_330,
            ),
            (
                "model.q8.gguf",
                "1d20a3c3d5443f2aa8f0cd60a1f02d9ed8f52f37ee09d0d0e969139718937dcb",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "008eb371f8ffba5d539f86bc8d802f0edc285f8b61be6d8d7cb0a585346bb107",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-ja",
        "ja",
        "Japanese",
        [
            (
                "config.json",
                "2db046c0a9a3b26d2ae5af9617e320de81c36830b7425a87c41740cf469e1f5b",
                4_241,
            ),
            (
                "tokenizer.json",
                "18334bd0b8ab349a903ceb3159e647eb65b4aa25fa5e6d6fb26764d8ffab8d77",
                274_199,
            ),
            (
                "model.q8.gguf",
                "c791ed85beb759c55c408d9669c0539a2db44ba8238edbbe1c2d5ecc5dee9a6a",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "d78325a8091467452e3fa10c0e645e4aa555ebbb524c5a0932fb466a9358e977",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-ko",
        "ko",
        "Korean",
        [
            (
                "config.json",
                "1828163e7db99f6f3ad287aa3c56296e6abcfe521a1031cd4bf974505c19163e",
                4_241,
            ),
            (
                "tokenizer.json",
                "d3fe07052b5b7c798011e086a3e39a964689782adef4198aad783e30ef383ac8",
                276_637,
            ),
            (
                "model.q8.gguf",
                "d873673cb6e17503d4f64e4ce42454075b8ff661954233c397894f0e976d6151",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "4a76e3455ff366269fa6f9ea7ba0863f1da29bee12cfc2db7b639d3ebeef6736",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-nl",
        "nl",
        "Dutch",
        [
            (
                "config.json",
                "0383c82aa3a78fdef52139dae55ea63150da3f09fc52f0fa52cb3b66de740026",
                4_241,
            ),
            (
                "tokenizer.json",
                "8a2c0be76c0f651bdb25f82ecd2c1c6f3fdc5d529fcd724dab1c87967f628ea6",
                277_918,
            ),
            (
                "model.q8.gguf",
                "3174501e34eaf3445b1faa953c65b93deb5b9d00c9939ac01c59c87efca21d3a",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "5ee0a158f794a2046a64d40e32ba8cbc43f28f18a8407583f4905d2564599c30",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-no",
        "no",
        "Norwegian",
        [
            (
                "config.json",
                "73b6f4a51d46255f1a1fe19e6ddc06c958a7e72259b0866d34c95ca74a85ff78",
                4_240,
            ),
            (
                "tokenizer.json",
                "ec3fbaba82f9267043547e8a4cb7cd93492897f01e571f7e2f5ffe1fef577ca7",
                278_225,
            ),
            (
                "model.q8.gguf",
                "ad52a1c6327d5d4e35e26f0c583360877a973b9521ccdea5eb10871fb23e2282",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "6251b70a74add25e6259b39d6976696df5665f29428f01c2363f120e01be6fcd",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-pt",
        "pt",
        "Portuguese",
        [
            (
                "config.json",
                "010ea22cfd3857492587e8e73d4f94d01b410b6d3ce4b3245751086d527bb287",
                4_634,
            ),
            (
                "tokenizer.json",
                "3621ef39ec37357fbcf6b90cc138332917a05680c51a464a59e17570618cb306",
                279_034,
            ),
            (
                "model.q8.gguf",
                "e1ab3d6a1a6835ab73ac1fc1b326c9a8238292c101d2050296413ab30dba7681",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "842930df459e1d636cdd3414cd60ab2631ebfdff29460a922415e506b1cc5ed1",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-sv",
        "sv",
        "Swedish",
        [
            (
                "config.json",
                "d339433a2bc290fa04b5fe9aab234a212bb4d1f73716e633f501315262d170de",
                4_241,
            ),
            (
                "tokenizer.json",
                "745289630cf815bf934e4fc714223521fc1e3ac24fa5a65eb0f27fc1c6679785",
                278_374,
            ),
            (
                "model.q8.gguf",
                "f984704038ee06eed82f028cc831d92ce17b2fa5e87ae5efa48e3414e5839ab3",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "6953a55b8c8572aa157cd15e53b08c0617c2ba41e1c07001f271f7f13e42e846",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-en",
        "en",
        "English",
        [
            (
                "config.json",
                "3e89e90b9e7ae5a74c6b4e694960c37fd2ec85906d84adfcc1440c64307aa4f1",
                4_634,
            ),
            (
                "tokenizer.json",
                "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
                277_967,
            ),
            (
                "model.q8.gguf",
                "f6acc8f43cb296be31341b4428a6f01b6402659cd0039b624c4aea224936cf95",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "0de1098d1051686a138d068e83ff09deb5053328bc74ec9541a1fdb90bfc24da",
                256_136,
            ),
        ],
    ),
    (
        "phonon-40m-pl",
        "pl",
        "Polish",
        [
            (
                "config.json",
                "d8c948528579632a10f8906bd44d5c9db3394d52a574ef2e32f7cbdc920659e6",
                4_241,
            ),
            (
                "tokenizer.json",
                "0def7218c0ff5cfeacacb756007e321221147fc07a984cb3b83e5607d6f8bff8",
                278_753,
            ),
            (
                "model.q8.gguf",
                "6a074e442fd108a0c2bcb02d3b4aab6c7f7dd18bba2efa7f537a6c3d21de6e1d",
                74_553_568,
            ),
            (
                "default-voice.safetensors",
                "a9e4d879b4b0c603526e1ab1cf7505203bf686622e63f84db2584c8ad5bab1d2",
                256_136,
            ),
        ],
    ),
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
        Err(ureq::Error::Status(401 | 403, _)) => Err(InstallError::Gated(
            "this token is not approved for the model (accept its terms on the \
             Hugging Face page) or the token is invalid"
                .into(),
        )),
        Err(ureq::Error::Status(404, _)) => Err(InstallError::Gated(
            "the checkpoint files were not found at the expected Hugging Face path".into(),
        )),
        Err(e) => Err(InstallError::Gated(format!(
            "the access probe failed ({e})"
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
    files: Vec<FileSpec>,
}

fn rows() -> Vec<Row> {
    let mut rows = vec![Row {
        id: "phonon-31m-en",
        repo: "phonon-31m-en",
        locale: "en",
        name: "Phonon 31m (English)".to_string(),
        licence: "Apache-2.0",
        gated: false,
        files: PHONON_31M_EN_FILES.to_vec(),
    }];
    for (id, locale, display, files) in PHONON_40M {
        rows.push(Row {
            id,
            repo: id,
            locale,
            name: format!("Phonon 40m ({display})"),
            licence: "CC-BY-NC-4.0",
            gated: true,
            files: files
                .iter()
                .filter(|(name, sha, _)| !name.is_empty() && !sha.is_empty())
                .map(|(name, sha, bytes)| FileSpec {
                    name,
                    sha256: sha,
                    bytes: *bytes,
                })
                .collect(),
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

/// The checkpoint language for a model id (`phonon-40m-es` → `es`), for
/// callers that select a checkpoint by id alone (the generic
/// create-for-model path passes no language). Callers with an explicit
/// language keep theirs — this is only the default.
pub(crate) fn locale_for_id(id: &str) -> Option<&'static str> {
    rows().into_iter().find(|r| r.id == id).map(|r| r.locale)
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
        // (approval?) is resolved at install time. A row without pinned
        // digests cannot install for anyone, token or not, so it says
        // so up front (#199) instead of offering a doomed download.
        Availability::Blocked {
            reason: if !has_sha {
                "gated:no-digest".into()
            } else if gated_token().is_some() {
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
        // Serialize with installs: a concurrent install would otherwise
        // recreate files under us.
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
            if let Some(row) = row_for(id) {
                for f in row.files {
                    std::fs::remove_file(root.join(format!(".{id}-{}.part", f.name))).ok();
                }
            }
            Ok(())
        })
        .and_then(std::convert::identity)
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
    install_locked_with(&UreqFetcher, id, progress, cancel)
}

/// Stage `specs` into `.staging-<id>` (preserving verified files from a
/// previous attempt, pruning stale entries) and return the staged file
/// names. The gated rows pass a token so each request carries the bearer
/// header; the plain rows pass none. Shared by the installer and the
/// hermetic retry test.
#[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
fn stage_files(
    fetcher: &dyn crate::local_models::install::HttpFetch,
    dir: &std::path::Path,
    id: &str,
    specs: &[FileSpec],
    repo: &str,
    token: Option<&str>,
    progress: ProgressFn<'_>,
    cancel: CancelFn<'_>,
) -> Result<Vec<String>, InstallError> {
    let staging = dir.join(format!(".staging-{id}"));
    // Keep the staging dir: a retry reuses the files that completed
    // (#194) and fetch_or_reuse re-verifies each against its digest.
    // Stale entries (not part of this checkpoint) are pruned.
    std::fs::create_dir_all(&staging).map_err(|e| InstallError::Io("staging mkdir".into(), e))?;
    if let Ok(rd) = std::fs::read_dir(&staging) {
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name();
            if !specs.iter().any(|f| f.name == name) {
                let path = e.path();
                if path.is_dir() {
                    std::fs::remove_dir_all(&path).ok();
                } else {
                    std::fs::remove_file(&path).ok();
                }
            }
        }
    }

    let total_bytes: u64 = specs.iter().map(|f| f.bytes).sum();
    let mut files: Vec<String> = Vec::new();
    let mut done = 0u64;
    for spec in specs {
        let band_start = 0.02 + 0.93 * done as f64 / total_bytes as f64;
        let band_end = 0.02 + 0.93 * (done + spec.bytes) as f64 / total_bytes as f64;
        let banded =
            |f: f64, stage: &str| progress(band_start + (band_end - band_start) * f, stage);
        let part = dir.join(format!(".{id}-{}.part", spec.name));
        let url = file_url(repo, spec.name);
        let staging_file = staging.join(spec.name);
        // A retry reuses files that completed in the previous attempt
        // (#192) instead of re-downloading them.
        match token {
            Some(token) => fetch_or_reuse(
                &crate::local_models::install::BearerFetcher { token },
                &url,
                spec.sha256,
                &part,
                &staging_file,
                spec.bytes,
                &banded,
                cancel,
            )?,
            None => fetch_or_reuse(
                fetcher,
                &url,
                spec.sha256,
                &part,
                &staging_file,
                spec.bytes,
                &banded,
                cancel,
            )?,
        }
        files.push(spec.name.to_string());
        done += spec.bytes;
    }
    Ok(files)
}

/// The injectable-fetcher core (the gated rows still use the bearer
/// agent inside `fetch_or_reuse` through the real path; tests drive the
/// plain rows with a fake).
#[allow(clippy::cast_precision_loss)] // progress fractions
fn install_locked_with(
    fetcher: &dyn crate::local_models::install::HttpFetch,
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
            return Err(InstallError::Gated(
                "accept the model's terms on Hugging Face, then set HF_TOKEN".into(),
            ));
        };
        probe_gated(row.repo, &token)?;
        Some(token)
    } else {
        None
    };
    if row.files.is_empty() || row.files.iter().any(|f| f.sha256.is_empty()) {
        return Err(if token.is_some() {
            InstallError::Gated(
                "access looks approved, but no sha256 digest is pinned for \
                 these files yet (a maintainer with access must pin them)"
                    .into(),
            )
        } else {
            InstallError::UnsupportedUrl("no verified file list for this checkpoint".into())
        });
    }

    let total_bytes: u64 = row.files.iter().map(|f| f.bytes).sum();
    let dir = models_dir();
    preflight_disk(&dir, total_bytes * 2)?;

    let token_ref = token.as_deref();
    let files = stage_files(
        fetcher, &dir, id, &row.files, row.repo, token_ref, progress, cancel,
    )?;
    let staging = dir.join(format!(".staging-{id}"));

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

    /// Restores an environment variable on drop (panic-safe).
    struct EnvRestore(&'static str, Option<std::ffi::OsString>);

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
    }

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
            // Every 40m row carries its pinned quartet (#199: en/pl
            // joined the other 13 once access allowed verifying them).
            assert_eq!(r.files.len(), 4, "{}: the verified quartet", r.id);
            assert!(r.files.iter().all(|f| f.sha256.len() == 64));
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
    fn locale_for_id_matches_checkpoint_languages() {
        assert_eq!(locale_for_id("phonon-40m-es"), Some("es"));
        assert_eq!(locale_for_id("phonon-40m-pl"), Some("pl"));
        assert_eq!(locale_for_id("phonon-40m-en"), Some("en"));
        assert_eq!(locale_for_id("phonon-31m-en"), Some("en"));
        assert_eq!(locale_for_id("phonon-40m-xx"), None);
    }

    /// Approved access, end to end: install a gated checkpoint with the
    /// token, then load it by modelId and speak. Opt-in (network,
    /// ~75 MB): `PHONON_GATED_INSTALL=es cargo test --features phonon
    /// --lib gated_install -- --nocapture` (the token comes from
    /// HF_TOKEN or the local `hf auth` file).
    #[test]
    fn gated_install_and_speak_with_approved_access() {
        let Ok(lang) = std::env::var("PHONON_GATED_INSTALL") else {
            eprintln!("PHONON_GATED_INSTALL not set; skipping");
            return;
        };
        let _env = gated_env();
        if std::env::var_os("HF_TOKEN").is_none() {
            let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
            let Ok(token) = std::fs::read_to_string(home.join(".cache/huggingface/token")) else {
                eprintln!("no HF token; skipping");
                return;
            };
            std::env::set_var("HF_TOKEN", token.trim());
        }
        let tmp = tempfile::Builder::new()
            .prefix("phonon-gated-")
            .tempdir_in(std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from))
            .expect("tempdir");
        std::env::set_var("TTS_MODELS_DIR", tmp.path());
        let id = format!("phonon-40m-{lang}");
        install_locked(&id, &|_, _| {}, &|| false).expect("gated install with approved access");
        assert!(resolve_installed_files(&id).is_some(), "the id resolves");

        // Load by modelId and speak.
        let creds = serde_json::json!({ "modelId": id, "language": lang }).to_string();
        let engine = crate::factory::create_engine("phonon", &creds).expect("engine");
        let mut bytes = 0usize;
        engine
            .speak(
                "Hello from the forty million model.",
                Some("default"),
                1.0,
                1.0,
                1.0,
                Some(&mut |pcm: &[u8]| bytes += pcm.len()),
                None,
                None,
            )
            .expect("speak with the gated checkpoint");
        eprintln!("{id}: installed and delivered {bytes} bytes");
        assert!(bytes > 0, "audio from the gated checkpoint");
    }

    /// #194, hermetic: the staging loop keeps verified files across a
    /// failed attempt and the retry fetches only what is missing. Tiny
    /// inline specs (no model cache needed), so CI enforces it.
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
                url: &str,
                _from: u64,
                sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
            ) -> Result<Option<u64>, String> {
                let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                if self.fail_on == Some(n) {
                    return Err("simulated interruption".into());
                }
                // the last URL segment names the file; body = name padded
                let name = url.rsplit('/').next().unwrap_or_default();
                let mut body = name.as_bytes().to_vec();
                body.resize(2048, b'.');
                sink(&body)?;
                Ok(Some(2048))
            }
        }
        let body = |name: &str| {
            let mut b = name.as_bytes().to_vec();
            b.resize(2048, b'.');
            b
        };
        let spec = |name: &'static str| {
            let digest = sha2::Sha256::digest(body(name));
            let mut hex = String::new();
            for b in &digest {
                use std::fmt::Write as _;
                let _ = write!(hex, "{b:02x}");
            }
            FileSpec {
                name,
                sha256: Box::leak(hex.into_boxed_str()),
                bytes: 2048,
            }
        };
        let specs = [spec("a.bin"), spec("b.bin")];
        let tmp = tempfile::tempdir().expect("tempdir");

        // Attempt 1 fails on the second file, after the first staged.
        let first = Fake {
            calls: AtomicUsize::new(0),
            fail_on: Some(2),
        };
        let r1 = stage_files(
            &first,
            tmp.path(),
            "t",
            &specs,
            "repo",
            None,
            &|_, _| {},
            &|| false,
        );
        assert!(r1.is_err(), "interrupted");
        assert!(
            tmp.path().join(".staging-t/a.bin").is_file(),
            "the completed file stays staged"
        );

        // Attempt 2: only the missing file is fetched.
        let second = Fake {
            calls: AtomicUsize::new(0),
            fail_on: None,
        };
        let r2 = stage_files(
            &second,
            tmp.path(),
            "t",
            &specs,
            "repo",
            None,
            &|_, _| {},
            &|| false,
        );
        assert!(r2.is_ok(), "retry completes: {r2:?}");
        assert_eq!(
            second.calls.load(Ordering::Relaxed),
            1,
            "the verified file must not be fetched again"
        );
        assert!(tmp.path().join(".staging-t/b.bin").is_file());
    }

    /// #194: a retry must not re-fetch files that completed before the
    /// interruption. A fake fetcher serves the REAL cached bytes (so the
    /// digests match), fails on the second file of the first attempt,
    /// then the retry's fetch count is asserted to cover only the
    /// remaining files.
    #[test]
    fn retry_reuses_completed_staging_files() {
        use crate::local_models::install::HttpFetch;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Fake {
            calls: AtomicUsize,
            fail_on: Option<usize>,
            files: Vec<(String, Vec<u8>)>,
        }
        impl HttpFetch for Fake {
            fn get_range(
                &self,
                url: &str,
                _from: u64,
                sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
            ) -> Result<Option<u64>, String> {
                let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
                if self.fail_on == Some(n) {
                    return Err("simulated interruption".into());
                }
                let name = url.rsplit('/').next().unwrap_or_default();
                let (_, body) = self
                    .files
                    .iter()
                    .find(|(f, _)| f == name)
                    .ok_or_else(|| format!("fake has no {name}"))?;
                sink(body)?;
                Ok(Some(body.len() as u64))
            }
        }

        // Real bytes from the local cache (skip without it).
        let cache = std::env::var_os("HOME")
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
            .join(".cache/rust-tts-wrapper/phonon-31m-en");
        let row = row_for("phonon-31m-en").expect("row");
        let mut files = Vec::new();
        for f in &row.files {
            let Ok(body) = std::fs::read(cache.join(f.name)) else {
                eprintln!("no cached {}; skipping", f.name);
                return;
            };
            files.push((f.name.to_string(), body));
        }

        let _lock = crate::local_models::test_util::env_lock();
        let saved = std::env::var_os("TTS_MODELS_DIR");
        let guard = EnvRestore("TTS_MODELS_DIR", saved);
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::set_var("TTS_MODELS_DIR", tmp.path());

        // Attempt 1: file 1 completes, file 2 is interrupted.
        let first = Fake {
            calls: AtomicUsize::new(0),
            fail_on: Some(2),
            files: files.clone(),
        };
        let r1 = install_locked_with(&first, "phonon-31m-en", &|_, _| {}, &|| false);
        // Attempt 2: everything left is fetched.
        let second = Fake {
            calls: AtomicUsize::new(0),
            fail_on: None,
            files: files.clone(),
        };
        let r2 = install_locked_with(&second, "phonon-31m-en", &|_, _| {}, &|| false);
        drop(guard);

        assert!(r1.is_err(), "the first attempt was interrupted");
        assert!(r2.is_ok(), "the retry completes: {r2:?}");
        // 4 files: the first is reused, so the retry fetches 3.
        assert_eq!(first.calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            second.calls.load(Ordering::Relaxed),
            files.len() - 1,
            "the completed file must not be fetched again"
        );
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

    /// No token: the actionable "accept the terms, then set HF_TOKEN",
    /// carried by the dedicated Gated variant so it reaches the caller
    /// verbatim, without an "unsupported url layout" prefix (#200).
    #[test]
    fn gated_install_without_a_token_is_actionable() {
        let _env = gated_env();
        let err = install_locked("phonon-40m-fr", &|_, _| {}, &|| false).unwrap_err();
        assert!(matches!(err, InstallError::Gated(_)), "{err:?}");
        let msg = format!("{err}");
        assert!(msg.contains("HF_TOKEN"), "{msg}");
        assert!(!msg.contains("unsupported url layout"), "{msg}");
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

    /// A gated row with no pinned digests reports `gated:no-digest`
    /// whether or not a token is present (#199): it cannot install
    /// for anyone, so clients must not offer it as a download.
    #[test]
    fn gated_availability_reports_missing_digests() {
        let _env = gated_env();
        let mut row = row_for("phonon-40m-fr").unwrap();
        row.files.clear();
        let without = entry_for(&row).availability;
        std::env::set_var("HF_TOKEN", "hf_test_token");
        let with = entry_for(&row).availability;
        for avail in [&without, &with] {
            assert!(
                matches!(avail, Availability::Blocked { reason } if reason == "gated:no-digest"),
                "{avail:?}"
            );
        }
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
