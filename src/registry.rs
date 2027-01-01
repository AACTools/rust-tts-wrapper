//! Registration seam for engines defined outside this crate.
//!
//! The built-in engines are wired into [`crate::factory`],
//! [`crate::engine_schema`], and [`crate::local_models`] by hand. An
//! external crate that implements [`TtsEngine`] and/or [`ModelSource`]
//! registers through one [`EngineRegistration`] value with the
//! re-exported `rust_tts_wrapper::inventory::submit!`, and every surface
//! picks it up:
//!
//! * [`crate::factory::engine_list`] derives the
//!   [`types::EngineDescriptor`](crate::types::EngineDescriptor) from it.
//! * [`crate::factory::create_engine`] calls
//!   [`EngineRegistration::create`] for its id.
//! * [`crate::engine_schema::engine_setup_schemas`] builds the
//!   [`EngineSetup`](crate::engine_schema::EngineSetup) from
//!   [`EngineRegistration::schema`].
//! * [`crate::local_models::sources`] includes
//!   [`EngineRegistration::model_source`] when present.
//!
//! Because all four read the same value, they stay consistent for a
//! registered engine. The wrapper's own test binaries do not link
//! downstream crates, though, so an external engine's schema and
//! reachability are covered by its own tests; `tests/registry_seam.rs`
//! exercises the seam end-to-end with a fake engine and source.
//!
//! # Linking and reserved ids
//!
//! The registering crate must actually be linked into the final binary.
//! Cargo does not link a dependency that is never referenced, so add
//! `use my_engine as _;` (or call into it) in the crate whose binary
//! should include the engine. A separate `inventory` dependency is not
//! needed: use the re-export `rust_tts_wrapper::inventory::submit!`.
//!
//! Ids owned by the wrapper — built-in engines and cloud providers —
//! are reserved (see [`is_reserved_id`]). Registrations using a reserved
//! id are ignored by every surface, so they cannot shadow a built-in or
//! duplicate its descriptor. External registrations must use unique
//! ids; if two external registrations share an id, [`all`] keeps one.
//!
//! Registration values are `static` (submitted through `inventory`),
//! so their schema is described with `&'static` data in
//! [`EngineSchema`]. The helpers [`EngineSchema::to_fields`],
//! [`EngineSchema::to_capabilities`], and
//! [`EngineSchema::to_required_any`] convert it to the owned schema
//! types the rest of the crate serializes.
//!
//! # Example
//!
//! ```
//! use std::sync::Arc;
//! use rust_tts_wrapper::engine::TtsEngine;
//! use rust_tts_wrapper::factory::EngineSetupError;
//! use rust_tts_wrapper::local_models::ModelSource;
//! use rust_tts_wrapper::registry::{EngineRegistration, EngineSchema, SchemaField};
//!
//! # fn make_engine(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
//! #     Err(EngineSetupError::not_available("example", "not built"))
//! # }
//! # #[derive(Debug)]
//! # struct MySource;
//! # impl ModelSource for MySource {
//! #     fn engine_id(&self) -> &'static str { "example" }
//! #     fn list(&self) -> Vec<rust_tts_wrapper::local_models::ModelEntry> { Vec::new() }
//! #     fn entry(&self, _id: &str) -> Option<rust_tts_wrapper::local_models::ModelEntry> { None }
//! #     fn install(&self, _id: &str, _p: rust_tts_wrapper::local_models::ProgressFn<'_>, _c: rust_tts_wrapper::local_models::CancelFn<'_>) -> Result<(), rust_tts_wrapper::local_models::InstallError> { Ok(()) }
//! #     fn uninstall(&self, _id: &str) -> Result<(), rust_tts_wrapper::local_models::InstallError> { Ok(()) }
//! #     fn adopt(&self, _id: &str) -> Result<(), rust_tts_wrapper::local_models::InstallError> { Ok(()) }
//! #     fn models_dir(&self) -> std::path::PathBuf { std::path::PathBuf::new() }
//! #     fn voices(&self) -> Vec<rust_tts_wrapper::local_models::CatalogueVoice> { Vec::new() }
//! # }
//! const FIELDS: &[SchemaField] = &[SchemaField::directory("modelPath", "Model folder").required()];
//! const SCHEMA: EngineSchema = EngineSchema::new(true, false, true, true, false, true, false, true)
//!     .fields(FIELDS)
//!     .required_any(&[&["modelPath"]])
//!     .note("example engine");
//! static MY_SOURCE: MySource = MySource;
//!
//! rust_tts_wrapper::inventory::submit! {
//!     EngineRegistration {
//!         id: "example",
//!         name: "Example engine",
//!         needs_credentials: true,
//!         credential_keys_json: r#"["modelPath"]"#,
//!         schema: SCHEMA,
//!         model_source: Some(&MY_SOURCE),
//!         create: make_engine,
//!     }
//! }
//!
//! assert!(rust_tts_wrapper::registry::find("example").is_some());
//! assert!(rust_tts_wrapper::factory::engine_list()
//!     .iter()
//!     .any(|descriptor| descriptor.id == "example"));
//! assert!(rust_tts_wrapper::engine_schema::engine_setup_schemas()
//!     .iter()
//!     .any(|setup| setup.id == "example" && setup.fields.len() == 1));
//! assert!(rust_tts_wrapper::local_models::sources()
//!     .iter()
//!     .any(|source| source.engine_id() == "example"));
//! ```

use crate::engine::TtsEngine;
use crate::engine_schema::{EngineCapabilityInfo, SetupField, SetupFieldKind};
use crate::factory::EngineSetupError;
use crate::local_models::ModelSource;
use crate::types::EngineDescriptor;
use std::sync::Arc;

/// One declared schema field for a registered engine.
///
/// Mirrors [`SetupField`] with `&'static` data so a whole registration
/// can live in a `static`. [`EngineSchema::to_fields`] converts a
/// slice of these into the owned [`SetupField`] list.
#[derive(Debug, Clone, Copy)]
pub struct SchemaField {
    /// Canonical credential key understood by `create_engine`.
    pub key: &'static str,
    /// Human label for the settings row.
    pub label: &'static str,
    /// Control kind.
    pub kind: SetupFieldKind,
    /// Whether the engine fails without this field.
    pub required: bool,
    /// Suggested default value.
    pub default_value: Option<&'static str>,
    /// Suggested values for [`SetupFieldKind::Choice`] fields.
    pub choices: &'static [&'static str],
    /// Placeholder text for empty inputs.
    pub placeholder: Option<&'static str>,
    /// One-line help text.
    pub help_text: Option<&'static str>,
}

impl SchemaField {
    const fn empty(key: &'static str, label: &'static str, kind: SetupFieldKind) -> Self {
        Self {
            key,
            label,
            kind,
            required: false,
            default_value: None,
            choices: &[],
            placeholder: None,
            help_text: None,
        }
    }

    /// Plain text field.
    #[must_use]
    pub const fn text(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::Text)
    }

    /// Secret field (password box).
    #[must_use]
    pub const fn secret(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::Secret)
    }

    /// File-path field (file picker).
    #[must_use]
    pub const fn file(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::FilePath)
    }

    /// Directory-path field (folder picker).
    #[must_use]
    pub const fn directory(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::DirectoryPath)
    }

    /// Numeric field (spinner/slider).
    #[must_use]
    pub const fn number(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::Number)
    }

    /// Choice field (combo box).
    #[must_use]
    pub const fn choice(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::Choice)
    }

    /// URL field.
    #[must_use]
    pub const fn url(key: &'static str, label: &'static str) -> Self {
        Self::empty(key, label, SetupFieldKind::Url)
    }

    /// Mark the field required.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Attach a default value.
    #[must_use]
    pub const fn default(mut self, value: &'static str) -> Self {
        self.default_value = Some(value);
        self
    }

    /// Attach suggested choices.
    #[must_use]
    pub const fn choices(mut self, choices: &'static [&'static str]) -> Self {
        self.choices = choices;
        self
    }

    /// Attach placeholder text.
    #[must_use]
    pub const fn placeholder(mut self, placeholder: &'static str) -> Self {
        self.placeholder = Some(placeholder);
        self
    }

    /// Attach help text.
    #[must_use]
    pub const fn help(mut self, help: &'static str) -> Self {
        self.help_text = Some(help);
        self
    }

    fn to_setup_field(self) -> SetupField {
        SetupField {
            key: self.key.to_string(),
            label: self.label.to_string(),
            kind: self.kind,
            required: self.required,
            default_value: self.default_value.map(str::to_string),
            choices: self.choices.iter().map(|s| (*s).to_string()).collect(),
            placeholder: self.placeholder.map(str::to_string),
            help_text: self.help_text.map(str::to_string),
        }
    }
}

/// Const-friendly schema for a registered engine.
///
/// A registered engine's capabilities and setup fields travel together
/// so [`crate::engine_schema`] can build an
/// [`EngineSetup`](crate::engine_schema::EngineSetup) without a
/// separate match arm.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub struct EngineSchema {
    /// Setup/credential fields.
    pub fields: &'static [SchemaField],
    /// Rate multiplier honoured.
    pub supports_rate: bool,
    /// Pitch multiplier honoured.
    pub supports_pitch: bool,
    /// Volume honoured.
    pub supports_volume: bool,
    /// Word-boundary/timing events fire.
    pub supports_word_timing: bool,
    /// Engine parses SSML input.
    pub supports_ssml: bool,
    /// True incremental streaming audio.
    pub supports_streaming: bool,
    /// Needs an internet connection.
    pub requires_internet: bool,
    /// Voice enumeration works without authentication.
    pub static_voice_catalog: bool,
    /// Backend limitations worth showing next to the controls.
    pub notes: Option<&'static str>,
    /// Either/or requirement groups (field-key names).
    ///
    /// Each group must be non-empty; empty groups are ignored by
    /// [`Self::to_required_any`] and by required-field validation.
    pub required_any: &'static [&'static [&'static str]],
}

impl EngineSchema {
    /// Schema with the given capability flags (same order as
    /// [`EngineCapabilityInfo::new`]) and no fields, group
    /// requirements, or notes.
    #[allow(clippy::fn_params_excessive_bools, clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        rate: bool,
        pitch: bool,
        volume: bool,
        timing: bool,
        ssml: bool,
        streaming: bool,
        internet: bool,
        static_catalog: bool,
    ) -> Self {
        Self {
            fields: &[],
            supports_rate: rate,
            supports_pitch: pitch,
            supports_volume: volume,
            supports_word_timing: timing,
            supports_ssml: ssml,
            supports_streaming: streaming,
            requires_internet: internet,
            static_voice_catalog: static_catalog,
            notes: None,
            required_any: &[],
        }
    }

    /// Attach setup fields.
    #[must_use]
    pub const fn fields(mut self, fields: &'static [SchemaField]) -> Self {
        self.fields = fields;
        self
    }

    /// Attach a limitation note.
    #[must_use]
    pub const fn note(mut self, note: &'static str) -> Self {
        self.notes = Some(note);
        self
    }

    /// Attach either/or requirement groups.
    #[must_use]
    pub const fn required_any(mut self, groups: &'static [&'static [&'static str]]) -> Self {
        self.required_any = groups;
        self
    }

    /// Convert the declared fields into owned [`SetupField`] values.
    #[must_use]
    pub fn to_fields(&self) -> Vec<SetupField> {
        self.fields
            .iter()
            .map(|field| field.to_setup_field())
            .collect()
    }

    /// Convert the capability flags into [`EngineCapabilityInfo`].
    #[must_use]
    pub fn to_capabilities(&self) -> EngineCapabilityInfo {
        let mut info = EngineCapabilityInfo::new(
            self.supports_rate,
            self.supports_pitch,
            self.supports_volume,
            self.supports_word_timing,
            self.supports_ssml,
            self.supports_streaming,
            self.requires_internet,
            self.static_voice_catalog,
        );
        if let Some(notes) = self.notes {
            info = info.note(notes);
        }
        info
    }

    /// Convert the either/or requirement groups into owned key lists.
    ///
    /// Empty groups are dropped: they would make no sense as a
    /// requirement and would otherwise panic required-field validation.
    #[must_use]
    pub fn to_required_any(&self) -> Vec<Vec<String>> {
        self.required_any
            .iter()
            .filter(|group| !group.is_empty())
            .map(|group| group.iter().map(|key| (*key).to_string()).collect())
            .collect()
    }
}

/// One engine contributed by a downstream crate.
///
/// Submit a `static` value with the re-exported
/// `rust_tts_wrapper::inventory::submit!` (the expression must be
/// const-evaluable, hence the `&'static` schema). The registering crate
/// must be linked into the final binary; Cargo skips unreferenced
/// dependencies, so add `use my_engine as _;` or call into it. The `id`
/// must not be a reserved wrapper id (see [`is_reserved_id`]).
///
/// ```ignore
/// rust_tts_wrapper::inventory::submit! {
///     EngineRegistration {
///         id: "my-engine",
///         name: "My engine",
///         needs_credentials: false,
///         credential_keys_json: r#"["modelPath"]"#,
///         schema: MY_SCHEMA,
///         model_source: Some(&MY_SOURCE),
///         create: my_create,
///     }
/// }
/// ```
pub struct EngineRegistration {
    /// Engine id (matches `create_engine` and `EngineRegistration::descriptor`).
    ///
    /// Must be unique and not a wrapper-reserved id; see
    /// [`is_reserved_id`].
    pub id: &'static str,
    /// Human-readable engine name.
    pub name: &'static str,
    /// Whether the engine requires setup/credential fields.
    pub needs_credentials: bool,
    /// JSON array of credential key names (legacy descriptor field).
    pub credential_keys_json: &'static str,
    /// Setup fields, capability flags, and requirement groups.
    pub schema: EngineSchema,
    /// Optional local-model source exposed through `local_models::sources()`.
    pub model_source: Option<&'static dyn ModelSource>,
    /// Factory for this engine's id.
    pub create: fn(&str) -> Result<Arc<dyn TtsEngine>, EngineSetupError>,
}

impl EngineRegistration {
    /// Build the [`EngineDescriptor`] for this engine.
    #[must_use]
    pub fn descriptor(&self) -> EngineDescriptor {
        EngineDescriptor {
            id: self.id.to_string(),
            name: self.name.to_string(),
            needs_credentials: self.needs_credentials,
            credential_keys_json: self.credential_keys_json.to_string(),
        }
    }
}

inventory::collect!(EngineRegistration);

/// Engine ids owned by this crate: built-in engines and cloud providers.
///
/// A downstream registration using one of these ids is ignored so it
/// cannot shadow a built-in engine or duplicate its descriptor.
const RESERVED_IDS: &[&str] = &[
    // Built-in system / local engines.
    "system",
    "sapi",
    "avsynth",
    "googletrans",
    "espeak-ng",
    "sherpaonnx",
    "qwen3-local",
    "omnivoice-local",
    "phonon",
    "floravox",
    "pocket",
    // Cloud providers.
    "openai",
    "elevenlabs",
    "azure",
    "edge",
    "google",
    "gemini",
    "qwen",
    "polly",
    "cartesia",
    "deepgram",
    "playht",
    "fishaudio",
    "hume",
    "mistral",
    "murf",
    "resemble",
    "unrealspeech",
    "upliftai",
    "watson",
    "witai",
    "xai",
    "modelslab",
];

/// Whether `id` is reserved by a built-in or cloud engine of this crate.
///
/// Registrations using a reserved id are skipped by [`all`] and [`find`].
#[must_use]
pub fn is_reserved_id(id: &str) -> bool {
    RESERVED_IDS.contains(&id)
}

/// Every registered external engine, sorted by id for a stable order.
///
/// Registrations using a wrapper-reserved id are skipped (see
/// [`is_reserved_id`]), and if two external registrations share an id
/// only one is kept.
#[must_use]
pub fn all() -> Vec<&'static EngineRegistration> {
    let mut registrations: Vec<&'static EngineRegistration> = inventory::iter::<EngineRegistration>
        .into_iter()
        .filter(|registration| !is_reserved_id(registration.id))
        .collect();
    registrations.sort_by_key(|registration| registration.id);
    registrations.dedup_by_key(|registration| registration.id);
    registrations
}

/// Look up a registered engine by id.
///
/// Returns `None` for wrapper-reserved ids (see [`is_reserved_id`]).
#[must_use]
pub fn find(id: &str) -> Option<&'static EngineRegistration> {
    if is_reserved_id(id) {
        return None;
    }
    inventory::iter::<EngineRegistration>
        .into_iter()
        .find(|registration| registration.id == id)
}

/// Descriptors for every registered engine, sorted by id.
///
/// Wrapper-reserved ids are excluded.
#[must_use]
pub fn descriptors() -> Vec<EngineDescriptor> {
    all()
        .into_iter()
        .map(EngineRegistration::descriptor)
        .collect()
}

/// Model sources declared by registered engines, sorted by engine id.
///
/// Wrapper-reserved ids are excluded.
#[must_use]
pub fn model_sources() -> Vec<&'static dyn ModelSource> {
    all()
        .into_iter()
        .filter_map(|registration| registration.model_source)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every engine this crate lists must be reserved so an external
    /// registration cannot collide with it. Guards the reserved list
    /// against new built-in/cloud engines.
    #[test]
    fn every_wrapper_engine_id_is_reserved() {
        for descriptor in crate::factory::engine_list() {
            assert!(
                is_reserved_id(&descriptor.id),
                "engine '{}' is listed by the wrapper but missing from RESERVED_IDS",
                descriptor.id
            );
        }
    }

    /// Pin the documented reserved ids independent of which features
    /// are enabled in this build (the list above only sees engines
    /// compiled into the current feature set).
    #[test]
    fn reserved_ids_cover_all_builtin_and_cloud_engines() {
        for id in [
            // Built-in system / local engines.
            "system",
            "sapi",
            "avsynth",
            "googletrans",
            "espeak-ng",
            "sherpaonnx",
            "qwen3-local",
            "omnivoice-local",
            "phonon",
            "floravox",
            "pocket",
            // Cloud providers.
            "openai",
            "elevenlabs",
            "azure",
            "edge",
            "google",
            "gemini",
            "qwen",
            "polly",
            "cartesia",
            "deepgram",
            "playht",
            "fishaudio",
            "hume",
            "mistral",
            "murf",
            "resemble",
            "unrealspeech",
            "upliftai",
            "watson",
            "witai",
            "xai",
            "modelslab",
        ] {
            assert!(
                is_reserved_id(id),
                "wrapper engine id '{id}' is missing from RESERVED_IDS"
            );
        }
        assert!(!is_reserved_id("my-engine"));
    }

    #[test]
    fn to_required_any_drops_empty_groups() {
        const SCHEMA: EngineSchema =
            EngineSchema::new(true, false, true, true, false, true, false, true)
                .required_any(&[&[], &["keyA", "keyB"]]);
        assert_eq!(
            SCHEMA.to_required_any(),
            vec![vec!["keyA".to_string(), "keyB".to_string()]]
        );
    }
}
