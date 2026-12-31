//! Registration seam for engines defined outside this crate.
//!
//! The built-in engines are wired into [`crate::factory`],
//! [`crate::engine_schema`], and [`crate::local_models`] by hand. An
//! external crate that implements [`TtsEngine`] and/or [`ModelSource`]
//! registers through one [`EngineRegistration`] value with
//! [`inventory::submit!`], and every surface picks it up:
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
//! Because all four read the same value, the engine-schema guards and
//! the factory reachability test apply to registered engines without
//! any further wiring.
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
//! # static MY_SOURCE: MySource = MySource;
//! const SCHEMA: EngineSchema = EngineSchema::new(true, false, true, true, false, true, false, true)
//!     .note("example engine");
//! const FIELDS: &[SchemaField] = &[SchemaField::text("modelPath", "Model path")];
//! // (Use a const-held schema with fields when registering.)
//! # let _ = (SCHEMA, FIELDS, &MY_SOURCE as &'static dyn ModelSource);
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
    #[must_use]
    pub fn to_required_any(&self) -> Vec<Vec<String>> {
        self.required_any
            .iter()
            .map(|group| group.iter().map(|key| (*key).to_string()).collect())
            .collect()
    }
}

/// One engine contributed by a downstream crate.
///
/// Submit a `static` value with [`inventory::submit!`] (the expression
/// must be const-evaluable, hence the `&'static` schema):
///
/// ```ignore
/// inventory::submit! {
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

/// Every registered external engine, sorted by id for a stable order.
#[must_use]
pub fn all() -> Vec<&'static EngineRegistration> {
    let mut registrations: Vec<&'static EngineRegistration> =
        inventory::iter::<EngineRegistration>.into_iter().collect();
    registrations.sort_by_key(|registration| registration.id);
    registrations
}

/// Look up a registered engine by id.
#[must_use]
pub fn find(id: &str) -> Option<&'static EngineRegistration> {
    inventory::iter::<EngineRegistration>
        .into_iter()
        .find(|registration| registration.id == id)
}

/// Descriptors for every registered engine, sorted by id.
#[must_use]
pub fn descriptors() -> Vec<EngineDescriptor> {
    all()
        .into_iter()
        .map(EngineRegistration::descriptor)
        .collect()
}

/// Model sources declared by registered engines, sorted by engine id.
#[must_use]
pub fn model_sources() -> Vec<&'static dyn ModelSource> {
    all()
        .into_iter()
        .filter_map(|registration| registration.model_source)
        .collect()
}
