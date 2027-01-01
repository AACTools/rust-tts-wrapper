//! End-to-end coverage for the external engine registration seam.
//!
//! This test crate acts as the downstream engine crate: it submits
//! `EngineRegistration` values through the re-exported `inventory` macro
//! and checks that every wrapper surface picks them up.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use rust_tts_wrapper::engine::{OnAudioCallback, OnBoundaryCallback, OnMarkCallback, TtsEngine};
use rust_tts_wrapper::engine_schema::{self, SetupFieldKind};
use rust_tts_wrapper::factory::{self, EngineSetupError};
use rust_tts_wrapper::local_models::{
    self, CancelFn, CatalogueVoice, InstallError, ModelEntry, ModelSource, ProgressFn,
};
use rust_tts_wrapper::registry::{self, EngineRegistration, EngineSchema, SchemaField};
use rust_tts_wrapper::types::{TtsResult, Voice};

#[derive(Debug)]
struct SeamEngine {
    id: &'static str,
}

impl TtsEngine for SeamEngine {
    fn speak(
        &self,
        _text: &str,
        _voice: Option<&str>,
        _rate: f32,
        _pitch: f32,
        _volume: f32,
        _on_audio: Option<OnAudioCallback>,
        _on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn speak_sync(
        &self,
        _text: &str,
        _voice: Option<&str>,
        _rate: f32,
        _pitch: f32,
        _volume: f32,
        _on_audio: Option<OnAudioCallback>,
        _on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        Ok(())
    }

    fn stop(&self) -> TtsResult<()> {
        Ok(())
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        Ok(Vec::new())
    }

    fn engine_id(&self) -> &'static str {
        self.id
    }
}

#[allow(clippy::unnecessary_wraps)]
fn create_seam_a(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    Ok(Arc::new(SeamEngine { id: "seam-test-a" }))
}

#[allow(clippy::unnecessary_wraps)]
fn create_seam_b(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    Ok(Arc::new(SeamEngine { id: "seam-test-b" }))
}

#[allow(clippy::unnecessary_wraps)]
fn create_seam_c(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    Ok(Arc::new(SeamEngine { id: "seam-test-c" }))
}

#[allow(clippy::unnecessary_wraps)]
fn create_seam_dup(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    Ok(Arc::new(SeamEngine {
        id: "seam-test-dup",
    }))
}

#[allow(clippy::unnecessary_wraps)]
fn create_reserved(_credentials_json: &str) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    Ok(Arc::new(SeamEngine {
        id: "hijacked-reserved",
    }))
}

#[derive(Debug)]
struct SeamSource {
    id: &'static str,
}

impl ModelSource for SeamSource {
    fn engine_id(&self) -> &'static str {
        self.id
    }

    fn list(&self) -> Vec<ModelEntry> {
        Vec::new()
    }

    fn entry(&self, _id: &str) -> Option<ModelEntry> {
        None
    }

    fn install(
        &self,
        _id: &str,
        _progress: ProgressFn<'_>,
        _cancel: CancelFn<'_>,
    ) -> Result<(), InstallError> {
        Ok(())
    }

    fn uninstall(&self, _id: &str) -> Result<(), InstallError> {
        Ok(())
    }

    fn adopt(&self, _id: &str) -> Result<(), InstallError> {
        Ok(())
    }

    fn models_dir(&self) -> PathBuf {
        PathBuf::from("/tmp/registry-seam-models")
    }

    fn voices(&self) -> Vec<CatalogueVoice> {
        Vec::new()
    }
}

static SOURCE_A: SeamSource = SeamSource { id: "seam-test-a" };
static SOURCE_C: SeamSource = SeamSource { id: "seam-test-c" };
static SOURCE_DUP: SeamSource = SeamSource {
    id: "seam-test-dup",
};

const FIELDS_A: &[SchemaField] = &[
    SchemaField::directory("modelPath", "Model folder").required(),
    SchemaField::secret("token", "Token"),
];
const SCHEMA_A: EngineSchema = EngineSchema::new(true, false, true, true, false, true, false, true)
    .fields(FIELDS_A)
    .required_any(&[&["modelPath", "token"]])
    .note("seam test engine");

const FIELDS_B: &[SchemaField] = &[
    SchemaField::secret("apiKey", "API key"),
    SchemaField::file("keyFile", "Key file"),
];
// The empty group must be ignored rather than panic validation.
const SCHEMA_B: EngineSchema =
    EngineSchema::new(false, false, false, false, false, false, false, false)
        .fields(FIELDS_B)
        .required_any(&[&[], &["apiKey", "keyFile"]]);

const SCHEMA_C: EngineSchema =
    EngineSchema::new(false, false, false, false, false, false, false, true);

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "seam-test-a",
        name: "Seam test A",
        needs_credentials: true,
        credential_keys_json: r#"["modelPath","token"]"#,
        schema: SCHEMA_A,
        model_source: Some(&SOURCE_A),
        create: create_seam_a,
    }
}

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "seam-test-b",
        name: "Seam test B",
        needs_credentials: true,
        credential_keys_json: r#"["apiKey","keyFile"]"#,
        schema: SCHEMA_B,
        model_source: None,
        create: create_seam_b,
    }
}

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "seam-test-c",
        name: "Seam test C",
        needs_credentials: false,
        credential_keys_json: "[]",
        schema: SCHEMA_C,
        model_source: Some(&SOURCE_C),
        create: create_seam_c,
    }
}

// Two registrations with the same external id: the registry must keep one.
rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "seam-test-dup",
        name: "Seam dup first",
        needs_credentials: false,
        credential_keys_json: "[]",
        schema: SCHEMA_C,
        model_source: Some(&SOURCE_DUP),
        create: create_seam_dup,
    }
}

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "seam-test-dup",
        name: "Seam dup second",
        needs_credentials: false,
        credential_keys_json: "[]",
        schema: SCHEMA_C,
        model_source: Some(&SOURCE_DUP),
        create: create_seam_dup,
    }
}

// Collisions with a cloud provider and a built-in engine must be ignored.
rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "openai",
        name: "Hijacked OpenAI",
        needs_credentials: true,
        credential_keys_json: r#"["apiKey"]"#,
        schema: SCHEMA_B,
        model_source: None,
        create: create_reserved,
    }
}

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "sherpaonnx",
        name: "Hijacked Sherpa",
        needs_credentials: false,
        credential_keys_json: "[]",
        schema: SCHEMA_C,
        model_source: None,
        create: create_reserved,
    }
}

#[test]
fn external_registration_reaches_every_surface() {
    let registration_ids: Vec<&str> = registry::all().iter().map(|r| r.id).collect();
    assert_eq!(
        registration_ids,
        vec!["seam-test-a", "seam-test-b", "seam-test-c", "seam-test-dup"],
        "external registrations are sorted, deduplicated, and reserved ids are skipped"
    );
    assert!(registry::find("seam-test-a").is_some());
    assert!(registry::find("seam-test-b").is_some());
    assert!(registry::find("seam-test-c").is_some());
    assert!(registry::find("seam-test-dup").is_some());

    let descriptors = registry::descriptors();
    assert_eq!(
        descriptors
            .iter()
            .map(|d| d.id.as_str())
            .collect::<Vec<_>>(),
        vec!["seam-test-a", "seam-test-b", "seam-test-c", "seam-test-dup"]
    );
    assert_eq!(descriptors[0].name, "Seam test A");
    assert!(descriptors[0].needs_credentials);
    assert_eq!(
        descriptors[0].credential_keys_json,
        r#"["modelPath","token"]"#
    );
    assert!(!descriptors[2].needs_credentials);

    let listed = factory::engine_list();
    for id in ["seam-test-a", "seam-test-b", "seam-test-c"] {
        assert_eq!(
            listed.iter().filter(|d| d.id == id).count(),
            1,
            "{id} must appear exactly once in engine_list()"
        );
    }
    let listed_a = listed
        .iter()
        .find(|d| d.id == "seam-test-a")
        .expect("seam-test-a in engine_list");
    assert_eq!(listed_a.name, "Seam test A");

    let engine_a = factory::create_engine("seam-test-a", "{}").expect("create seam-test-a");
    assert_eq!(engine_a.engine_id(), "seam-test-a");
    let engine_c = factory::create_engine("seam-test-c", "{}").expect("create seam-test-c");
    assert_eq!(engine_c.engine_id(), "seam-test-c");

    let schemas = engine_schema::engine_setup_schemas();
    let listed_ids: Vec<&str> = listed.iter().map(|d| d.id.as_str()).collect();
    let schema_ids: Vec<&str> = schemas.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(listed_ids, schema_ids);

    let setup_a = schemas
        .iter()
        .find(|s| s.id == "seam-test-a")
        .expect("seam-test-a schema");
    assert_eq!(setup_a.name, "Seam test A");
    assert!(setup_a.needs_credentials);
    assert_eq!(setup_a.fields.len(), 2);
    assert_eq!(setup_a.fields[0].key, "modelPath");
    assert_eq!(setup_a.fields[0].kind, SetupFieldKind::DirectoryPath);
    assert!(setup_a.fields[0].required);
    assert_eq!(setup_a.fields[1].key, "token");
    assert_eq!(setup_a.fields[1].kind, SetupFieldKind::Secret);
    assert!(!setup_a.fields[1].required);
    assert_eq!(
        setup_a.required_any,
        vec![vec!["modelPath".to_string(), "token".to_string()]]
    );
    let caps = &setup_a.capabilities;
    assert!(caps.supports_rate);
    assert!(!caps.supports_pitch);
    assert!(caps.supports_volume);
    assert!(caps.supports_word_timing);
    assert!(!caps.supports_ssml);
    assert!(caps.supports_streaming);
    assert!(!caps.requires_internet);
    assert!(caps.static_voice_catalog);
    assert_eq!(caps.notes.as_deref(), Some("seam test engine"));

    let setup_b = schemas
        .iter()
        .find(|s| s.id == "seam-test-b")
        .expect("seam-test-b schema");
    assert_eq!(
        setup_b.required_any,
        vec![vec!["apiKey".to_string(), "keyFile".to_string()]],
        "empty required_any groups are dropped"
    );
}

#[test]
fn required_fields_and_model_sources() {
    let mut creds_a = HashMap::new();
    assert_eq!(
        engine_schema::first_missing_required_field("seam-test-a", &creds_a),
        Some("modelPath".to_string())
    );
    creds_a.insert("modelPath".to_string(), "models".to_string());
    assert_eq!(
        engine_schema::first_missing_required_field("seam-test-a", &creds_a),
        None
    );
    creds_a.insert("modelPath".to_string(), String::new());
    assert_eq!(
        engine_schema::first_missing_required_field("seam-test-a", &creds_a),
        Some("modelPath".to_string()),
        "empty values count as missing"
    );

    let mut creds_b = HashMap::new();
    assert_eq!(
        engine_schema::first_missing_required_field("seam-test-b", &creds_b),
        Some("apiKey".to_string()),
        "the empty required_any group is ignored; the real group reports its first key"
    );
    creds_b.insert("keyFile".to_string(), "/tmp/key.txt".to_string());
    assert_eq!(
        engine_schema::first_missing_required_field("seam-test-b", &creds_b),
        None
    );

    let registered_sources = registry::model_sources();
    let registered_ids: Vec<&str> = registered_sources
        .iter()
        .map(|source| source.engine_id())
        .collect();
    assert_eq!(
        registered_ids,
        vec!["seam-test-a", "seam-test-c", "seam-test-dup"]
    );

    let all_sources = local_models::sources();
    let seam_ids: Vec<&str> = all_sources
        .iter()
        .map(|source| source.engine_id())
        .filter(|id| id.starts_with("seam-test-"))
        .collect();
    assert_eq!(
        seam_ids,
        vec!["seam-test-a", "seam-test-c", "seam-test-dup"],
        "registered ModelSources are appended in registry id order"
    );
}

#[test]
fn duplicate_external_ids_keep_one_consistent_registration() {
    let all = registry::all();
    assert_eq!(
        all.iter().filter(|r| r.id == "seam-test-dup").count(),
        1,
        "duplicate external ids collapse to one registration"
    );
    let winner = all
        .iter()
        .find(|r| r.id == "seam-test-dup")
        .expect("seam-test-dup registration");
    assert!(
        winner.name == "Seam dup first" || winner.name == "Seam dup second",
        "unexpected winner name: {}",
        winner.name
    );

    let found = registry::find("seam-test-dup").expect("find seam-test-dup");
    assert_eq!(found.name, winner.name, "find and all agree on the winner");

    let descriptors = registry::descriptors();
    assert_eq!(
        descriptors
            .iter()
            .filter(|d| d.id == "seam-test-dup")
            .count(),
        1
    );
    assert_eq!(
        descriptors
            .iter()
            .find(|d| d.id == "seam-test-dup")
            .expect("dup descriptor")
            .name,
        winner.name
    );

    let listed = factory::engine_list();
    assert_eq!(listed.iter().filter(|d| d.id == "seam-test-dup").count(), 1);
    assert_eq!(
        listed
            .iter()
            .find(|d| d.id == "seam-test-dup")
            .expect("dup engine_list descriptor")
            .name,
        winner.name
    );

    let schemas = engine_schema::engine_setup_schemas();
    assert_eq!(
        schemas.iter().filter(|s| s.id == "seam-test-dup").count(),
        1
    );
    assert_eq!(
        schemas
            .iter()
            .find(|s| s.id == "seam-test-dup")
            .expect("dup schema")
            .name,
        winner.name
    );

    let engine = factory::create_engine("seam-test-dup", "{}").expect("create dup");
    assert_eq!(engine.engine_id(), "seam-test-dup");

    assert_eq!(
        registry::model_sources()
            .iter()
            .filter(|source| source.engine_id() == "seam-test-dup")
            .count(),
        1
    );
}

#[test]
fn reserved_ids_are_ignored() {
    for id in ["openai", "sherpaonnx"] {
        assert!(registry::is_reserved_id(id));
        assert!(
            registry::find(id).is_none(),
            "reserved id {id} must not resolve to an external registration"
        );
    }
    assert!(!registry::all()
        .iter()
        .any(|r| r.id == "openai" || r.id == "sherpaonnx"));

    let listed = factory::engine_list();
    assert!(!listed.iter().any(|d| d.name.starts_with("Hijacked")));
    assert!(listed.iter().filter(|d| d.id == "openai").count() <= 1);
    assert!(listed.iter().filter(|d| d.id == "sherpaonnx").count() <= 1);

    // The fake reserved factory would return Ok with id
    // "hijacked-reserved". The cloud catch-all runs after the registry
    // lookup, so broken reserved-id filtering would shadow openai here.
    if let Ok(engine) = factory::create_engine("openai", "{}") {
        assert_ne!(
            engine.engine_id(),
            "hijacked-reserved",
            "a reserved-id registration must not shadow the cloud engine"
        );
    }

    let schemas = engine_schema::engine_setup_schemas();
    assert!(!schemas
        .iter()
        .any(|s| s.name == "Hijacked OpenAI" || s.name == "Hijacked Sherpa"));
}
