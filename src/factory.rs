//! Engine factory: create engines by ID and list all registered engines.

use crate::engine::TtsEngine;
use crate::error_codes::TtsErrorCode;
use crate::types::EngineDescriptor;
use std::sync::Arc;

/// Structured engine-setup failure (GH #69). Carries a stable code, the
/// offending field key when the problem is a missing/invalid setting,
/// and the engine id — enough for a settings screen to point the user
/// at the exact row to fix.
#[derive(Debug, Clone)]
pub struct EngineSetupError {
    /// Stable classification (see [`TtsErrorCode`]).
    pub code: TtsErrorCode,
    /// Engine the failure belongs to.
    pub engine_id: String,
    /// Offending credential/setup field, when known.
    pub field_key: Option<String>,
    /// Human-readable detail (already redacted by the constructor).
    pub message: String,
}

impl EngineSetupError {
    /// Build a setup error (the constructor redacts the message).
    #[must_use]
    pub fn new(
        code: TtsErrorCode,
        engine_id: impl Into<String>,
        field_key: Option<&str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            engine_id: engine_id.into(),
            field_key: field_key.map(std::string::ToString::to_string),
            message: crate::error_codes::redact_message(&message.into()),
        }
    }

    /// The "engine compiled out / unknown id" error.
    #[must_use]
    pub fn not_available(engine_id: &str, reason: &str) -> Self {
        Self::new(
            TtsErrorCode::EngineNotAvailable,
            engine_id,
            None,
            format!("Engine '{engine_id}' is not available: {reason}"),
        )
    }
}

impl std::fmt::Display for EngineSetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for EngineSetupError {}

impl From<EngineSetupError> for crate::types::TtsError {
    fn from(e: EngineSetupError) -> Self {
        crate::types::TtsError(e.message)
    }
}

/// Parse engine credentials JSON into a string map, coercing JSON scalars
/// (numbers, bools) to their string form. Fixes #58: a single
/// `{"numSteps": 16}` (JSON number) no longer silently empties ALL
/// credentials — it coerces to `"16"` like the engine code expects.
#[must_use]
pub fn parse_credentials(credentials_json: &str) -> std::collections::HashMap<String, String> {
    if credentials_json.is_empty() {
        return std::collections::HashMap::new();
    }
    let parsed: std::collections::HashMap<String, serde_json::Value> =
        match serde_json::from_str(credentials_json) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "factory: credentials JSON is malformed ({e}) — \
                     engine will start with no credentials"
                );
                return std::collections::HashMap::new();
            }
        };
    parsed
        .into_iter()
        .map(|(k, v)| {
            let s = match v {
                serde_json::Value::String(s) => s,
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Null => String::new(),
                // objects/arrays become their JSON repr (rarely useful,
                // but at least visible in error messages)
                other => other.to_string(),
            };
            (k, s)
        })
        .collect()
}

/// Phonon: when the caller selected a checkpoint by `modelId` alone
/// (the generic create-for-model path passes no language), default the
/// normalization language from the checkpoint's registry locale.
/// An explicit `language` credential always wins. Without this every
/// checkpoint opened by id spoke with English normalization and
/// reported `en` (issue #190).
#[cfg(feature = "phonon")]
fn insert_phonon_language_from_model_id(creds: &mut std::collections::HashMap<String, String>) {
    if creds.get("language").is_none_or(String::is_empty) {
        if let Some(model_id) = creds.get("modelId").cloned() {
            if let Some(locale) = crate::phonon_model_source::locale_for_id(&model_id) {
                creds.insert("language".to_string(), locale.to_string());
            }
        }
    }
}

// The unused-import warning is a false positive — TtsEngine is a trait used as a dyn bound.
#[cfg(all(feature = "avsynth", target_os = "macos"))]
use crate::avsynth_engine::AvSynthEngine;
#[cfg(feature = "cloud")]
use crate::cloud_engine;
#[cfg(feature = "qwen3-local")]
use crate::qwen3_local_engine::Qwen3LocalEngine;
#[cfg(all(feature = "sapi", target_os = "windows"))]
use crate::sapi_engine::SapiEngine;
#[cfg(feature = "sherpaonnx")]
use crate::sherpaonnx_engine::SherpaOnnxEngine;
#[cfg(all(feature = "system", target_os = "linux"))]
use crate::system_engine::SystemEngine;

/// Create an engine by its string identifier.
///
/// `credentials_json` is a JSON object with engine-specific credentials
/// (e.g. `{"apiKey": "..."}`). Pass `""` for engines that don't need credentials.
///
/// # Examples
///
/// Cloud engines construct lazily — creation succeeds offline, the
/// first synthesis call exercises the credentials:
///
/// ```no_run
/// use rust_tts_wrapper::factory::create_engine;
///
/// let engine = create_engine("openai", r#"{"apiKey":"sk-…"}"#)?;
///
/// // 24 kHz mono PCM16 chunks arrive as they are decoded:
/// let mut chunks = 0;
/// engine.speak("Hello world", None, 1.0, 1.0, 1.0,
///     Some(&mut |_chunk: &[u8]| chunks += 1), None, None)?;
/// # Ok::<(), rust_tts_wrapper::types::TtsError>(())
/// ```
///
/// The error is structured (GH #69): unknown or compiled-out engines
/// carry [`TtsErrorCode::EngineNotAvailable`]; missing local setup
/// paths carry [`TtsErrorCode::MissingConfiguration`] with the
/// offending field key.
///
/// [`TtsErrorCode::EngineNotAvailable`]: crate::error_codes::TtsErrorCode::EngineNotAvailable
/// [`TtsErrorCode::MissingConfiguration`]: crate::error_codes::TtsErrorCode::MissingConfiguration
///
/// # Errors
/// Returns [`EngineSetupError`] with a stable code (GH #69):
/// `EngineNotAvailable` for unknown/compiled-out ids,
/// `MissingConfiguration` (with the field key) when a required local
/// setup path is absent, and engine-specific codes for load failures.
///
/// The returned engine carries the user pronunciation overrides
/// (#125) where the engine applies them itself: every engine except
/// `sherpaonnx` (which owns both the respell and the phoneme-form
/// application) is wrapped in
/// [`crate::pronunciation_mw::PronouncingEngine`], so text-form overrides
/// apply uniformly for every consumer of this factory.
pub fn create_engine(
    engine_id: &str,
    credentials_json: &str,
) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    let engine = create_engine_inner(engine_id, credentials_json)?;
    // #109: estimate-only engines get the word-align boundary
    // middleware when a `wordAligner` model is configured (feature
    // `word-align`). Native/mixed-tier engines are never wrapped —
    // see word_aligner_mw's module docs.
    let engine = maybe_wrap_aligner(engine, engine_id, credentials_json);
    // #109: plain-text-only engines get the <phoneme> P2G transform
    // when a `p2gModel` directory is configured (features
    // `ssml-phoneme` + the model's `encoder_model.onnx` +
    // `decoder_model.onnx`). See ssml_transform's module docs.
    let engine = maybe_wrap_phoneme_transform(engine, engine_id, credentials_json);
    if engine.engine_id() == "sherpaonnx" {
        // self-managed: the sherpa engine applies overrides at its
        // own text-prep and G2P seams (mode-aware)
        return Ok(engine);
    }
    Ok(Arc::new(crate::pronunciation_mw::PronouncingEngine::new(
        engine,
    )))
}

#[allow(unused_variables)]
#[allow(clippy::too_many_lines)]
fn create_engine_inner(
    engine_id: &str,
    credentials_json: &str,
) -> Result<Arc<dyn TtsEngine>, EngineSetupError> {
    // Detect engines that exist in the full catalogue but were compiled out
    // by disabled features, so callers get a useful error rather than a
    // generic "unknown engine". Only emit these messages when the
    // caller actually asked for one of the gated engines.
    match engine_id {
        "googletrans" => {
            #[cfg(feature = "googletrans")]
            return crate::googletrans_engine::GoogleTranslateEngine::new()
                .map(|engine| Arc::new(engine) as Arc<dyn TtsEngine>)
                .map_err(|error| EngineSetupError::not_available(engine_id, &error.0));
            #[cfg(not(feature = "googletrans"))]
            return Err(EngineSetupError::not_available(
                engine_id,
                "requires the 'googletrans' feature",
            ));
        }
        "espeak-ng" => {
            #[cfg(all(
                feature = "espeak-ng",
                any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "windows",
                    target_os = "ios",
                    target_os = "android"
                )
            ))]
            {
                let credentials = parse_credentials(credentials_json);
                let data_path = credentials
                    .get("dataPath")
                    .filter(|path| !path.is_empty())
                    .map(std::path::PathBuf::from);
                return crate::espeak_engine::EspeakEngine::new(data_path.as_deref())
                    .map(|engine| Arc::new(engine) as Arc<dyn TtsEngine>)
                    .map_err(|error| EngineSetupError::not_available(engine_id, &error.0));
            }
            #[cfg(not(all(
                feature = "espeak-ng",
                any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "windows",
                    target_os = "ios",
                    target_os = "android"
                )
            )))]
            return Err(EngineSetupError::not_available(
                engine_id,
                "requires the 'espeak-ng' feature (desktop, iOS or Android)",
            ));
        }
        "system" => {
            #[cfg(all(feature = "system", target_os = "linux"))]
            {
                return Ok(Arc::new(SystemEngine::new()));
            }
            #[cfg(not(all(feature = "system", target_os = "linux")))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "requires the 'system' feature on Linux",
                ));
            }
        }
        "avsynth" => {
            #[cfg(all(feature = "avsynth", target_os = "macos"))]
            {
                return Ok(Arc::new(AvSynthEngine::new()));
            }
            #[cfg(not(all(feature = "avsynth", target_os = "macos")))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "requires the 'avsynth' feature and macOS",
                ));
            }
        }
        "sapi" => {
            #[cfg(all(feature = "sapi", target_os = "windows"))]
            {
                return Ok(Arc::new(SapiEngine::new()));
            }
            #[cfg(not(all(feature = "sapi", target_os = "windows")))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "requires the 'sapi' feature and Windows",
                ));
            }
        }
        "sherpaonnx" => {
            #[cfg(feature = "sherpaonnx")]
            {
                return Ok(Arc::new(SherpaOnnxEngine::new(credentials_json)));
            }
            #[cfg(not(feature = "sherpaonnx"))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "not enabled in this build — rebuild with --features sherpaonnx",
                ));
            }
        }
        "qwen3-local" => {
            #[cfg(feature = "qwen3-local")]
            {
                let mut creds = parse_credentials(credentials_json);
                // #102/#180: a bare modelId resolves to an installed
                // checkpoint folder; an explicit modelsDir still wins.
                if creds.get("modelsDir").is_none_or(String::is_empty) {
                    if let Some(model_id) = creds.get("modelId").cloned() {
                        if let Some(dir) =
                            crate::qwen3_model_source::resolve_installed_files(&model_id)
                        {
                            creds.insert("modelsDir".to_string(), dir);
                        }
                    }
                }
                return match Qwen3LocalEngine::new(&creds) {
                    Ok(engine) => Ok(Arc::new(engine)),
                    Err(e) => Err(fielded_setup_error(engine_id, &creds, e.0)),
                };
            }
            #[cfg(not(feature = "qwen3-local"))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "not enabled in this build — rebuild with --features qwen3-local",
                ));
            }
        }
        "omnivoice-local" => {
            #[cfg(feature = "omnivoice-local")]
            {
                use crate::omnivoice_local_engine::{OmniVoiceLocalEngine, OmniVoiceLocalParams};
                let mut creds = parse_credentials(credentials_json);
                // #102: a bare modelId resolves to an installed model's
                // GGUF pair (tts_create_for_model / tts_model_install
                // flow) — explicit modelPath/codecPath still win
                if let Some(model_id) = creds.get("modelId").cloned() {
                    let missing_paths = creds.get("modelPath").is_none_or(String::is_empty)
                        || creds.get("codecPath").is_none_or(String::is_empty);
                    if missing_paths {
                        if let Some((base, codec)) =
                            crate::omnivoice_model_source::resolve_installed_files(&model_id)
                        {
                            creds.entry("modelPath".to_string()).or_insert(base);
                            creds.entry("codecPath".to_string()).or_insert(codec);
                        }
                    }
                }
                // Name the first missing path so the error carries the
                // exact field key (GH #69).
                for key in ["modelPath", "codecPath"] {
                    if creds.get(key).is_none_or(String::is_empty) {
                        return Err(EngineSetupError::new(
                            TtsErrorCode::MissingConfiguration,
                            engine_id,
                            Some(key),
                            format!("omnivoice-local: {key} is required"),
                        ));
                    }
                }
                let params = OmniVoiceLocalParams {
                    model_path: creds.get("modelPath").cloned().unwrap_or_default(),
                    codec_path: creds.get("codecPath").cloned().unwrap_or_default(),
                    num_steps: creds
                        .get("numSteps")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(32),
                    seed: creds.get("seed").and_then(|s| s.parse().ok()).unwrap_or(42),
                    instruct: creds.get("instruct").cloned(),
                    device: creds.get("device").cloned().filter(|d| !d.is_empty()),
                    language: creds.get("language").cloned().unwrap_or_default(),
                    ..Default::default()
                };
                return match OmniVoiceLocalEngine::new(params) {
                    Ok(engine) => Ok(Arc::new(engine)),
                    Err(e) => Err(fielded_setup_error(engine_id, &creds, e.0)),
                };
            }
            #[cfg(not(feature = "omnivoice-local"))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "not enabled in this build — rebuild with --features omnivoice-local",
                ));
            }
        }
        "phonon" => {
            #[cfg(feature = "phonon")]
            {
                use crate::phonon_engine::{PhononEngine, PhononParams};
                let mut creds = parse_credentials(credentials_json);
                insert_phonon_language_from_model_id(&mut creds);
                // #102/#180: a bare modelId resolves to an installed
                // checkpoint folder; explicit modelPath still wins.
                if creds.get("modelPath").is_none_or(String::is_empty) {
                    if let Some(model_id) = creds.get("modelId").cloned() {
                        if let Some(dir) =
                            crate::phonon_model_source::resolve_installed_files(&model_id)
                        {
                            creds.insert("modelPath".to_string(), dir);
                        }
                    }
                }
                if creds.get("modelPath").is_none_or(String::is_empty) {
                    return Err(EngineSetupError::new(
                        TtsErrorCode::MissingConfiguration,
                        engine_id,
                        Some("modelPath"),
                        "phonon: modelPath is required (the checkpoint folder)".to_string(),
                    ));
                }
                let params = PhononParams {
                    model_path: creds.get("modelPath").cloned().unwrap_or_default(),
                    voice: creds.get("voice").cloned().filter(|v| !v.is_empty()),
                    language: creds
                        .get("language")
                        .cloned()
                        .unwrap_or_else(|| "en".to_string()),
                    quant: creds.get("quant").cloned().unwrap_or_default(),
                    temperature: creds.get("temperature").and_then(|s| s.parse().ok()),
                    seed: creds.get("seed").and_then(|s| s.parse().ok()),
                    voice_file: creds.get("voiceFile").cloned().filter(|r| !r.is_empty()),
                    // #213: live delivery opt-in ("true"/"1", the
                    // lexiconCompat convention)
                    streaming: creds
                        .get("streaming")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
                };
                return match PhononEngine::new(params) {
                    Ok(engine) => Ok(Arc::new(engine)),
                    Err(e) => Err(fielded_setup_error(engine_id, &creds, e.0)),
                };
            }
            #[cfg(not(feature = "phonon"))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "not enabled in this build — rebuild with --features phonon",
                ));
            }
        }
        "floravox" => {
            #[cfg(feature = "floravox")]
            {
                return Ok(Arc::new(crate::floravox_engine::FloravoxEngine::new(
                    credentials_json,
                )));
            }
            #[cfg(not(feature = "floravox"))]
            {
                return Err(EngineSetupError::not_available(
                    engine_id,
                    "not enabled in this build — rebuild with --features floravox",
                ));
            }
        }
        _ => {}
    }

    // Downstream crate registrations (registry::EngineRegistration).
    if let Some(registration) = crate::registry::find(engine_id) {
        return (registration.create)(credentials_json);
    }

    // Cloud catch-all. If the cloud feature is on we delegate; otherwise the
    // engine id is unknown to this build.
    #[cfg(feature = "cloud")]
    {
        match cloud_engine::create_cloud_engine(engine_id, credentials_json) {
            Ok(engine) => Ok(engine),
            // a setup-specific message (e.g. #129's service-account
            // JSON detection) arrives as Err(String); the generic
            // unknown-engine shape keeps the available-engines hint
            Err(message) if message.starts_with("Unknown cloud engine") => {
                Err(EngineSetupError::new(
                    TtsErrorCode::EngineNotAvailable,
                    engine_id,
                    None,
                    format!(
                        "Unknown engine '{engine_id}'. Available engines: {}",
                        engine_list()
                            .iter()
                            .map(|e| e.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ))
            }
            Err(message) => Err(EngineSetupError::new(
                TtsErrorCode::MissingConfiguration,
                engine_id,
                None,
                message,
            )),
        }
    }

    #[cfg(not(feature = "cloud"))]
    {
        Err(EngineSetupError::new(
            TtsErrorCode::EngineNotAvailable,
            engine_id,
            None,
            format!(
                "Unknown engine '{engine_id}' (cloud feature is disabled; only \
                 built-in engines are available). Available engines: {}",
                engine_list()
                    .iter()
                    .map(|e| e.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ))
    }
}

/// Build a setup error for a local-engine load failure, attaching the
/// first missing required field when the credentials make the cause
/// unambiguous (GH #69). When nothing is missing — e.g. a corrupt model
/// file — no field key is claimed (the user's paths are filled in;
/// pointing at them would be misleading).
fn fielded_setup_error(
    engine_id: &str,
    creds: &std::collections::HashMap<String, String>,
    raw_message: String,
) -> EngineSetupError {
    let field = crate::engine_schema::first_missing_required_field(engine_id, creds);
    let code = crate::error_codes::classify_error_message(&raw_message);
    EngineSetupError::new(code, engine_id, field.as_deref(), raw_message)
}

/// Return the number of registered engines.
#[must_use]
pub fn engine_count() -> usize {
    engine_list().len()
}

/// Return a list of all registered engine descriptors (only the
/// engines compiled into this build — see the [features
/// list](https://github.com/AACTools/rust-tts-wrapper#features) in
/// the README).
///
/// # Examples
///
/// ```
/// let engines = rust_tts_wrapper::factory::engine_list();
/// # #[cfg(any(feature = "cloud", feature = "sherpaonnx", feature = "system", feature = "cloning", feature = "floravox", feature = "pocket-timing", feature = "qwen3-local", feature = "omnivoice-local"))]
/// assert!(!engines.is_empty());
/// for e in &engines {
///     println!("{}: {} (credentials: {})", e.id, e.name, e.credential_keys_json);
/// }
/// ```
#[must_use]
#[allow(clippy::vec_init_then_push)]
#[allow(clippy::too_many_lines)]
pub fn engine_list() -> Vec<EngineDescriptor> {
    #[allow(unused_mut)]
    let mut engines = Vec::new();

    #[cfg(feature = "googletrans")]
    engines.push(EngineDescriptor {
        id: "googletrans".into(),
        name: "Google Translate TTS (experimental)".into(),
        needs_credentials: false,
        credential_keys_json: "[]".into(),
    });

    #[cfg(all(
        feature = "espeak-ng",
        any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows",
            target_os = "ios",
            target_os = "android"
        )
    ))]
    engines.push(EngineDescriptor {
        id: "espeak-ng".into(),
        name: "eSpeak NG (native)".into(),
        needs_credentials: false,
        credential_keys_json: r#"["dataPath"]"#.into(),
    });

    #[cfg(all(feature = "system", target_os = "linux"))]
    engines.push(EngineDescriptor {
        id: "system".into(),
        name: "System (Speech Dispatcher)".into(),
        needs_credentials: false,
        credential_keys_json: "[]".into(),
    });

    #[cfg(all(feature = "avsynth", target_os = "macos"))]
    engines.push(EngineDescriptor {
        id: "avsynth".into(),
        name: "macOS AVSpeechSynthesizer".into(),
        needs_credentials: false,
        credential_keys_json: "[]".into(),
    });

    #[cfg(all(feature = "sapi", target_os = "windows"))]
    engines.push(EngineDescriptor {
        id: "sapi".into(),
        name: "Windows SAPI".into(),
        needs_credentials: false,
        credential_keys_json: "[]".into(),
    });

    #[cfg(feature = "sherpaonnx")]
    engines.push(EngineDescriptor {
        id: "sherpaonnx".into(),
        name: "Sherpa-ONNX".into(),
        needs_credentials: false,
        credential_keys_json: r#"["modelPath","modelId","numThreads","numSteps","provider","referenceAudio","referenceText","seed","rateMode"]"#.into(),
    });

    #[cfg(feature = "qwen3-local")]
    engines.push(EngineDescriptor {
        id: "qwen3-local".into(),
        name: "Qwen3-TTS local (qwen3-tts.cpp)".into(),
        needs_credentials: true,
        credential_keys_json: r#"["modelsDir","threads","temperature","topK","maxTokens"]"#.into(),
    });

    #[cfg(feature = "floravox")]
    engines.push(EngineDescriptor {
        id: "floravox".into(),
        name: "floravox".into(),
        needs_credentials: true,
        credential_keys_json: r#"["modelsDir","modelId","misaki","chars","speaker"]"#.into(),
    });

    #[cfg(feature = "omnivoice-local")]
    engines.push(EngineDescriptor {
        id: "omnivoice-local".into(),
        name: "OmniVoice local (600+ languages, offline)".into(),
        needs_credentials: true,
        credential_keys_json:
            r#"["modelPath","codecPath","numSteps","seed","instruct","language","wordAligner"]"#
                .into(),
    });

    #[cfg(feature = "phonon")]
    engines.push(EngineDescriptor {
        id: "phonon".into(),
        name: "Phonon TTS (tiny, streaming-first, on-device)".into(),
        needs_credentials: true,
        credential_keys_json:
            r#"["modelPath","voice","language","quant","temperature","seed","voiceFile","streaming","wordAligner","p2gModel","p2gLang"]"#
            .into(),
    });

    #[cfg(feature = "pocket-timing")]
    engines.push(EngineDescriptor {
        id: "pocket".into(),
        name: "Pocket TTS (attention-timed, phoneme-driven)".into(),
        needs_credentials: true,
        credential_keys_json: r#"["bundleDir","reference"]"#.into(),
    });

    #[cfg(feature = "cloud")]
    {
        let cloud = [
            ("openai", "OpenAI", true, r#"["apiKey"]"#),
            (
                "elevenlabs",
                "ElevenLabs",
                true,
                r#"["apiKey","modelId","voiceId","language"]"#,
            ),
            ("azure", "Azure", true, r#"["subscriptionKey","region"]"#),
            ("edge", "Microsoft Edge (Read Aloud)", false, "[]"),
            (
                "google",
                "Google Cloud",
                true,
                r#"["apiKey","keyFilePath"]"#,
            ),
            (
                "gemini",
                "Google Gemini (3.8 TTS)",
                true,
                r#"["apiKey","modelId","voice","style"]"#,
            ),
            (
                "qwen",
                "Qwen (Alibaba Cloud Model Studio)",
                true,
                r#"["apiKey","modelId","region","instruction","wsUrl","customizationUrl"]"#,
            ),
            (
                "polly",
                "Amazon Polly",
                true,
                r#"["accessKeyId","secretAccessKey","region"]"#,
            ),
            ("cartesia", "Cartesia", true, r#"["apiKey"]"#),
            ("deepgram", "Deepgram", true, r#"["apiKey"]"#),
            ("playht", "PlayHT", true, r#"["apiKey","userId"]"#),
            ("fishaudio", "Fish Audio", true, r#"["apiKey"]"#),
            ("hume", "Hume AI", true, r#"["apiKey"]"#),
            ("mistral", "Mistral", true, r#"["apiKey"]"#),
            ("murf", "Murf", true, r#"["apiKey"]"#),
            ("resemble", "Resemble AI", true, r#"["apiKey"]"#),
            ("unrealspeech", "Unreal Speech", true, r#"["apiKey"]"#),
            ("upliftai", "UpliftAI", true, r#"["apiKey"]"#),
            (
                "watson",
                "IBM Watson",
                true,
                r#"["apiKey","region","instanceId"]"#,
            ),
            ("witai", "Wit.ai", true, r#"["token"]"#),
            ("xai", "xAI", true, r#"["apiKey"]"#),
            ("modelslab", "ModelsLab", true, r#"["apiKey"]"#),
        ];
        for (id, name, creds, keys) in &cloud {
            engines.push(EngineDescriptor {
                id: (*id).into(),
                name: (*name).into(),
                needs_credentials: *creds,
                credential_keys_json: (*keys).into(),
            });
        }
    }

    // Engines registered by downstream crates.
    engines.extend(crate::registry::descriptors());

    engines
}

/// The estimate-only engines eligible for the aligner middleware, with
/// their audio sample rates (#109). Mixed-tier engines (sherpa: some
/// voices native; floravox: per-voice tiers) stay unwrapped — delaying
/// their native events would be a regression.
#[cfg(feature = "word-align")]
const ALIGNER_ELIGIBLE: &[(&str, u32)] = &[
    ("omnivoice-local", 24_000),
    ("qwen3-local", 24_000),
    ("phonon", 24_000),
];

/// Wrap an estimate-only engine in the aligner middleware when the
/// `wordAligner` credential names a loadable ONNX model. Any failure
/// (missing credential, bad path) leaves the engine unwrapped — the
/// boundary estimates are the status quo, not an error.
#[cfg(feature = "word-align")]
fn maybe_wrap_aligner(
    engine: Arc<dyn TtsEngine>,
    engine_id: &str,
    credentials_json: &str,
) -> Arc<dyn TtsEngine> {
    use crate::word_aligner_mw::AligningEngine;
    use crate::word_aligner_rt::WordAligner;
    use std::path::PathBuf;

    let Some((_id, rate)) = ALIGNER_ELIGIBLE.iter().find(|(id, _)| *id == engine_id) else {
        return engine;
    };
    let creds = parse_credentials(credentials_json);
    let Some(model) = creds.get("wordAligner").filter(|m| !m.is_empty()) else {
        return engine;
    };
    match WordAligner::load(&PathBuf::from(model)) {
        Ok(aligner) => {
            eprintln!("word-align: {engine_id} boundaries via CTC forced alignment ({model})");
            Arc::new(AligningEngine::new(engine, aligner, *rate))
        }
        Err(e) => {
            eprintln!(
                "word-align: could not load '{model}' for {engine_id} ({e}); \
                 keeping proportional boundary estimates"
            );
            engine
        }
    }
}

/// Without the feature the middleware is compiled out: the credential
/// is ignored and the engine passes through.
#[cfg(not(feature = "word-align"))]
fn maybe_wrap_aligner(
    engine: Arc<dyn TtsEngine>,
    _engine_id: &str,
    _credentials_json: &str,
) -> Arc<dyn TtsEngine> {
    engine
}

/// Engines eligible for the <phoneme> P2G transform: those with no
/// phoneme input at all (SSML pass-through or plain-text-only). Engines
/// with native SSML/phoneme support (cloud, sherpa with phoneme
/// voices) are never wrapped — their own phoneme handling is better.
#[cfg(feature = "ssml-phoneme")]
const PHONEME_TRANSFORM_ELIGIBLE: &[&str] = &["omnivoice-local", "qwen3-local", "phonon"];

/// Wrap a plain-text-only engine in the <phoneme> P2G transform
/// middleware when the `p2gModel` credential names a directory with
/// the ByT5 ONNX pair. The `p2gLang` credential (optional) overrides
/// the language tag; otherwise it is derived from the engine's
/// primary language.
#[cfg(feature = "ssml-phoneme")]
fn maybe_wrap_phoneme_transform(
    engine: Arc<dyn TtsEngine>,
    engine_id: &str,
    credentials_json: &str,
) -> Arc<dyn TtsEngine> {
    use crate::byt5_p2g::Byt5P2G;
    use crate::p2g_lang::bcp47_to_model_tag;
    use crate::ssml_transform::PhonemeTransformEngine;
    use std::path::PathBuf;

    if !PHONEME_TRANSFORM_ELIGIBLE.contains(&engine_id) {
        return engine;
    }
    let creds = parse_credentials(credentials_json);
    let Some(model_dir) = creds.get("p2gModel").filter(|m| !m.is_empty()) else {
        return engine;
    };
    let encoder = PathBuf::from(model_dir).join("encoder_model.onnx");
    let decoder = PathBuf::from(model_dir).join("decoder_model.onnx");
    if !encoder.is_file() || !decoder.is_file() {
        eprintln!(
            "p2g: model dir '{model_dir}' missing encoder_model.onnx or decoder_model.onnx; \
             <phoneme> tags will pass through to the engine's own SSML handling"
        );
        return engine;
    }
    match Byt5P2G::load(&encoder, &decoder) {
        Ok(p2g) => {
            // The language tag: explicit credential > the engine's
            // first voice's language > empty (the model gets a bare
            // tag and uses its default)
            let lang_tag = creds
                .get("p2gLang")
                .filter(|l| !l.is_empty())
                .map(String::as_str)
                .map(bcp47_to_model_tag)
                .filter(|t| !t.is_empty())
                .or_else(|| {
                    engine
                        .get_voices()
                        .ok()
                        .and_then(|voices| voices.first().map(|v| v.primary_language().to_string()))
                        .map(|lang| bcp47_to_model_tag(&lang))
                })
                .unwrap_or_default();
            if lang_tag.is_empty() {
                eprintln!(
                    "p2g: {engine_id} loaded but no language tag resolved \
                     (set p2gLang or a voice with a language); <phoneme> passthrough"
                );
                return engine;
            }
            eprintln!("p2g: {engine_id} <phoneme> → ByT5 P2G respelling (lang: {lang_tag})");
            Arc::new(PhonemeTransformEngine::new(
                engine,
                Arc::new(p2g),
                &lang_tag,
            ))
        }
        Err(e) => {
            eprintln!(
                "p2g: could not load ByT5 from '{model_dir}' ({e}); \
                 <phoneme> tags will pass through"
            );
            engine
        }
    }
}

#[cfg(not(feature = "ssml-phoneme"))]
fn maybe_wrap_phoneme_transform(
    engine: Arc<dyn TtsEngine>,
    _engine_id: &str,
    _credentials_json: &str,
) -> Arc<dyn TtsEngine> {
    engine
}

#[cfg(test)]
mod credentials_tests {
    use super::parse_credentials;

    #[test]
    fn json_numbers_coerce_to_strings() {
        let creds = parse_credentials(r#"{"modelPath":"/m.gguf","numSteps":16,"seed":42}"#);
        assert_eq!(creds.get("modelPath").map(String::as_str), Some("/m.gguf"));
        assert_eq!(creds.get("numSteps").map(String::as_str), Some("16"));
        assert_eq!(creds.get("seed").map(String::as_str), Some("42"));
    }

    #[test]
    fn json_bools_coerce() {
        let creds = parse_credentials(r#"{"verbose":true,"fast":false}"#);
        assert_eq!(creds.get("verbose").map(String::as_str), Some("true"));
        assert_eq!(creds.get("fast").map(String::as_str), Some("false"));
    }

    #[test]
    fn malformed_json_warns_not_silences() {
        let creds = parse_credentials(r#"{"broken": tru}"#);
        assert!(creds.is_empty());
    }

    #[test]
    fn empty_input_is_empty_map() {
        assert!(parse_credentials("").is_empty());
    }

    #[test]
    fn mixed_types_all_coerce() {
        let creds =
            parse_credentials(r#"{"path":"/a/b","count":3,"ratio":0.5,"flag":true,"name":"test"}"#);
        assert_eq!(creds.len(), 5);
        assert_eq!(creds.get("count").map(String::as_str), Some("3"));
        assert_eq!(creds.get("ratio").map(String::as_str), Some("0.5"));
    }

    /// Issue #190: creating a Phonon engine by modelId alone (the
    /// generic create-for-model path) must select the checkpoint's
    /// language, not default to English.
    #[cfg(feature = "phonon")]
    #[test]
    fn phonon_model_id_infers_checkpoint_language() {
        use std::collections::HashMap;
        let mut creds = HashMap::from([("modelId".to_string(), "phonon-40m-es".to_string())]);
        super::insert_phonon_language_from_model_id(&mut creds);
        assert_eq!(creds.get("language").map(String::as_str), Some("es"));

        // An explicit language always wins over the checkpoint's.
        let mut creds = HashMap::from([
            ("modelId".to_string(), "phonon-40m-es".to_string()),
            ("language".to_string(), "de".to_string()),
        ]);
        super::insert_phonon_language_from_model_id(&mut creds);
        assert_eq!(creds.get("language").map(String::as_str), Some("de"));

        // Unknown id: nothing invented.
        let mut creds = HashMap::from([("modelId".to_string(), "phonon-40m-xx".to_string())]);
        super::insert_phonon_language_from_model_id(&mut creds);
        assert!(!creds.contains_key("language"));
    }
}
