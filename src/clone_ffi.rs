//! C ABI for voice cloning — the surface hosts reach when they link the
//! shipped library instead of embedding the crate (the .NET bindings, the
//! C++ SAPI adapter, C/Go/Python hosts).
//!
//! All five functions take UTF-8 JSON in and return a JSON string the caller
//! frees with [`crate::tts_free_string`]:
//!
//! - [`tts_cloning_engines`] → JSON array of engine ids (`["azure", …]`).
//! - [`tts_clone_consent_spec`] → `{"script","locale","metadataKeys"}` or
//!   JSON `null` when the engine has no consent gate.
//! - [`tts_clone_voice`] → `{"handle": {...}}` when ready, `{"jobId": "..."}`
//!   when the provider enrolls asynchronously (poll with
//!   [`tts_poll_clone`]).
//! - [`tts_poll_clone`] → same outcome shape as `tts_clone_voice`.
//! - [`tts_delete_clone`] → `{"deleted": true}`.
//!
//! Failures are `{"error": "..."}` — never a null pointer. Builds without
//! the `cloning` feature still export every symbol and answer with that
//! error shape, so hosts can feature-detect at runtime instead of failing
//! to resolve entry points.
//!
//! The request/response shapes mirror the ones VoiceGarden-AVSynth proved
//! against its own shim (`vg_clone`): camelCase JSON, clip and consent
//! audio referenced by file path, provider credentials as a JSON object.

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use serde_json::{json, Value};

// Only called on the `cloning`-feature path; the stubs ignore their inputs.
#[allow(dead_code)]
fn read_str(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: callers pass NUL-terminated UTF-8 (the FFI contract).
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Wrap a cloning result as a heap C string: `{"error": …}` on failure.
fn json_result(result: Result<Value, String>) -> *mut c_char {
    let value = match result {
        Ok(v) => v,
        Err(e) => json!({ "error": e }),
    };
    crate::safe_cstring(value.to_string()).into_raw()
}

const DISABLED: &str =
    "voice cloning is not compiled into this build (enable the `cloning` feature)";

/// Engine ids whose cloners this build compiled in, as a JSON array —
/// `["qwen","elevenlabs","google","azure"]` plus `"qwen3-local"` when that
/// feature is on.
///
/// Caller frees with [`crate::tts_free_string`].
#[no_mangle]
pub extern "C" fn tts_cloning_engines() -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        #[cfg(feature = "cloning")]
        {
            json_result(Ok(json!(crate::cloning::cloning_engines())))
        }
        #[cfg(not(feature = "cloning"))]
        {
            json_result(Err(DISABLED.into()))
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// The consent script a gated engine (Google, Azure) needs recorded before
/// enrolment can start, as `{"script","locale","metadataKeys"}`, or JSON
/// `null` when the engine enrolls instantly. Ask this before recording so
/// the user reads the exact words.
///
/// `credentials_json` is the engine's credentials object (same shape
/// `tts_create` takes). Caller frees with [`crate::tts_free_string`].
#[no_mangle]
pub extern "C" fn tts_clone_consent_spec(
    engine_id: *const c_char,
    credentials_json: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        #[cfg(feature = "cloning")]
        {
            json_result(imp::consent_spec(
                &read_str(engine_id),
                &read_str(credentials_json),
            ))
        }
        #[cfg(not(feature = "cloning"))]
        {
            let _ = (engine_id, credentials_json);
            json_result(Err(DISABLED.into()))
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Enroll a voice with a cloning engine.
///
/// `request_json` (camelCase): `name` (required), `source` (required —
/// path to an audio file, or an Apple Personal Voice "Recordings" zip),
/// `language` (BCP-47 hint), `transcript` (exact words of `source`; some
/// engines require it), `consentFile` + `consentMetadata` (required when
/// [`tts_clone_consent_spec`] returns a spec).
///
/// Returns `{"handle": {...}}` or `{"jobId": "..."}`; poll the latter with
/// [`tts_poll_clone`]. The handle's `voice_id` is an ordinary voice string:
/// pass it to `tts_set_voice` (via the engine's normal credentials) to
/// speak with the cloned voice.
///
/// Caller frees with [`crate::tts_free_string`].
#[no_mangle]
pub extern "C" fn tts_clone_voice(
    engine_id: *const c_char,
    credentials_json: *const c_char,
    request_json: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        #[cfg(feature = "cloning")]
        {
            json_result(imp::clone_voice(
                &read_str(engine_id),
                &read_str(credentials_json),
                &read_str(request_json),
            ))
        }
        #[cfg(not(feature = "cloning"))]
        {
            let _ = (engine_id, credentials_json, request_json);
            json_result(Err(DISABLED.into()))
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Poll an asynchronous enrolment (Azure Personal Voice) started by
/// [`tts_clone_voice`] until it yields a handle or a terminal error.
///
/// Caller frees with [`crate::tts_free_string`].
#[no_mangle]
pub extern "C" fn tts_poll_clone(
    engine_id: *const c_char,
    credentials_json: *const c_char,
    job_id: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        #[cfg(feature = "cloning")]
        {
            json_result(imp::poll_clone(
                &read_str(engine_id),
                &read_str(credentials_json),
                &read_str(job_id),
            ))
        }
        #[cfg(not(feature = "cloning"))]
        {
            let _ = (engine_id, credentials_json, job_id);
            json_result(Err(DISABLED.into()))
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// Delete an enrolled voice at the provider (quota hygiene). `handle_json`
/// is the `{"engine","voice_id","model"}` object a ready outcome returned.
///
/// Caller frees with [`crate::tts_free_string`].
#[no_mangle]
pub extern "C" fn tts_delete_clone(
    engine_id: *const c_char,
    credentials_json: *const c_char,
    handle_json: *const c_char,
) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| {
        #[cfg(feature = "cloning")]
        {
            json_result(imp::delete_clone(
                &read_str(engine_id),
                &read_str(credentials_json),
                &read_str(handle_json),
            ))
        }
        #[cfg(not(feature = "cloning"))]
        {
            let _ = (engine_id, credentials_json, handle_json);
            json_result(Err(DISABLED.into()))
        }
    }))
    .unwrap_or(ptr::null_mut())
}

#[cfg(feature = "cloning")]
mod imp {
    use super::{json, Value};
    use crate::cloning::{
        create_cloner, AudioClip, CloneHandle, CloneOutcome, ConsentRecording, VoiceCorpus,
        VoiceIdentity,
    };
    use serde::Deserialize;
    use std::collections::HashMap;
    use std::path::Path;

    fn cloner(
        engine: &str,
        credentials_json: &str,
    ) -> Result<std::sync::Arc<dyn crate::cloning::VoiceCloning>, String> {
        create_cloner(engine, credentials_json).ok_or_else(|| {
            format!("could not open cloning engine '{engine}' (unknown engine, or cloning not compiled in)")
        })
    }

    pub(super) fn outcome_json(outcome: CloneOutcome) -> Value {
        match outcome {
            CloneOutcome::Ready(handle) => json!({ "handle": handle }),
            CloneOutcome::Pending { job_id, .. } => json!({ "jobId": job_id }),
        }
    }

    pub(super) fn consent_spec(engine: &str, credentials_json: &str) -> Result<Value, String> {
        let cloner = cloner(engine, credentials_json)?;
        Ok(match cloner.consent_spec() {
            Some(spec) => json!({
                "script": spec.script,
                "locale": spec.locale,
                "metadataKeys": spec.metadata_keys,
            }),
            None => Value::Null,
        })
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct CloneVoiceRequest {
        pub name: Option<String>,
        pub language: Option<String>,
        pub source: Option<String>,
        pub transcript: Option<String>,
        pub consent_file: Option<String>,
        pub consent_metadata: Option<HashMap<String, String>>,
    }

    /// Build the enrolment identity from a request: a Personal Voice zip
    /// becomes a corpus identity; anything else is one clip (with its
    /// transcript when supplied). `consent` carries `(locale, engine)` when
    /// the engine is consent-gated, mirroring the AVSynth shim's defaults:
    /// `locale` and `language_code` metadata are filled from the spec /
    /// requested language when the host did not supply them.
    pub(super) fn build_identity(
        request: &CloneVoiceRequest,
        consent: Option<(&str, &str)>,
    ) -> Result<VoiceIdentity, String> {
        let name = request
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or("Enter a voice name.")?;
        let source = request
            .source
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or("Choose a voice recording.")?;
        let language = request
            .language
            .as_deref()
            .filter(|lang| !lang.is_empty())
            .map(str::to_string);

        let mut identity = if Path::new(&source)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            let mut identity = VoiceCorpus::from_personal_voice_zip(&source)
                .map_err(|e| e.to_string())?
                .to_identity(language.as_deref());
            identity.name.clone_from(&name);
            identity
        } else {
            let mut clip = AudioClip::from_audio_file(&source).map_err(|e| e.to_string())?;
            if let Some(transcript) = request
                .transcript
                .as_deref()
                .filter(|t| !t.trim().is_empty())
            {
                clip.transcript = Some(transcript.trim().to_string());
            }
            VoiceIdentity::builder(&name)
                .language(language.as_deref().unwrap_or("en"))
                .add_clip(clip)
                .finish()
                .map_err(|e| e.to_string())?
        };

        if let Some((locale, engine)) = consent {
            let consent_path = request
                .consent_file
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .ok_or("Choose a recording of the consent script.")?;
            let clip = AudioClip::from_audio_file(&consent_path).map_err(|e| e.to_string())?;
            let mut metadata = request.consent_metadata.clone().unwrap_or_default();
            metadata
                .entry("locale".into())
                .or_insert_with(|| locale.to_string());
            metadata
                .entry("language_code".into())
                .or_insert_with(|| language.clone().unwrap_or_else(|| locale.to_string()));
            identity.consent.push(ConsentRecording {
                engine: engine.to_string(),
                pcm: clip.pcm,
                sample_rate: clip.sample_rate,
                metadata,
            });
        }

        Ok(identity)
    }

    pub(super) fn clone_voice(
        engine: &str,
        credentials_json: &str,
        request_json: &str,
    ) -> Result<Value, String> {
        let request: CloneVoiceRequest =
            serde_json::from_str(request_json).map_err(|e| e.to_string())?;
        let cloner = cloner(engine, credentials_json)?;
        let consent = cloner
            .consent_spec()
            .map(|spec| (spec.locale, engine.to_string()));
        let identity = build_identity(
            &request,
            consent
                .as_ref()
                .map(|(locale, eng)| (locale.as_str(), eng.as_str())),
        )?;
        let outcome = cloner.clone_voice(&identity).map_err(|e| e.to_string())?;
        Ok(outcome_json(outcome))
    }

    pub(super) fn poll_clone(
        engine: &str,
        credentials_json: &str,
        job_id: &str,
    ) -> Result<Value, String> {
        if job_id.is_empty() {
            return Err("Missing job identifier.".into());
        }
        let cloner = cloner(engine, credentials_json)?;
        let outcome = cloner.poll_clone(job_id).map_err(|e| e.to_string())?;
        Ok(outcome_json(outcome))
    }

    pub(super) fn delete_clone(
        engine: &str,
        credentials_json: &str,
        handle_json: &str,
    ) -> Result<Value, String> {
        let handle: CloneHandle = serde_json::from_str(handle_json).map_err(|e| e.to_string())?;
        let cloner = cloner(engine, credentials_json)?;
        cloner.delete_cloned(&handle).map_err(|e| e.to_string())?;
        Ok(json!({ "deleted": true }))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Minimal PCM16 mono WAV (0.25 s of silence at 24 kHz) as bytes —
        /// enough for `AudioClip::from_audio_file` (symphonia) to decode.
        fn wav_bytes() -> Vec<u8> {
            let samples: Vec<i16> = vec![0; 6000];
            let data_len = (samples.len() * 2) as u32;
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
            bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
            bytes.extend_from_slice(&24000u32.to_le_bytes());
            bytes.extend_from_slice(&48000u32.to_le_bytes()); // byte rate
            bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
            bytes.extend_from_slice(&16u16.to_le_bytes()); // bits
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&data_len.to_le_bytes());
            for s in samples {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            bytes
        }

        fn write_temp_wav(tag: &str) -> std::path::PathBuf {
            let path =
                std::env::temp_dir().join(format!("vg-clone-ffi-{tag}-{}.wav", std::process::id()));
            std::fs::write(&path, wav_bytes()).expect("write temp wav");
            path
        }

        fn request(source: &std::path::Path) -> CloneVoiceRequest {
            CloneVoiceRequest {
                name: Some(" Mum ".into()),
                language: Some("en".into()),
                source: Some(source.to_string_lossy().into_owned()),
                transcript: Some("hello there".into()),
                consent_file: None,
                consent_metadata: None,
            }
        }

        #[test]
        fn outcome_shapes() {
            let ready = outcome_json(CloneOutcome::Ready(CloneHandle {
                engine: "azure".into(),
                voice_id: "voice-1".into(),
                model: None,
            }));
            assert_eq!(ready["handle"]["voice_id"], "voice-1");
            assert_eq!(ready["handle"]["engine"], "azure");

            let pending = outcome_json(CloneOutcome::Pending {
                engine: "azure".into(),
                job_id: "job-9".into(),
            });
            assert_eq!(pending["jobId"], "job-9");
            assert!(pending.get("handle").is_none());
        }

        #[test]
        fn identity_from_clip_carries_transcript() {
            let path = write_temp_wav("clip");
            let identity = build_identity(&request(&path), None).expect("identity");
            let _ = std::fs::remove_file(&path);
            assert_eq!(identity.name, " Mum ");
            assert_eq!(identity.clips.len(), 1);
            assert_eq!(identity.clips[0].transcript.as_deref(), Some("hello there"));
            assert_eq!(identity.clips[0].sample_rate, 24000);
            assert!(identity.consent.is_empty());
        }

        #[test]
        fn identity_validates_request() {
            let mut req = request(std::path::Path::new("x.wav"));
            req.name = None;
            assert!(build_identity(&req, None)
                .unwrap_err()
                .contains("voice name"));
            req.name = Some("   ".into());
            assert!(build_identity(&req, None)
                .unwrap_err()
                .contains("voice name"));

            let mut req = request(std::path::Path::new("x.wav"));
            req.source = None;
            assert!(build_identity(&req, None)
                .unwrap_err()
                .contains("voice recording"));
            req.source = Some("  ".into());
            assert!(build_identity(&req, None)
                .unwrap_err()
                .contains("voice recording"));

            // Consent-gated engine but no consent recording supplied.
            let clip = write_temp_wav("consent-missing");
            let mut req = request(&clip);
            let err = build_identity(&req, Some(("en-US", "azure"))).unwrap_err();
            assert!(err.contains("consent script"), "got: {err}");
            req.consent_file = Some("  ".into());
            let err = build_identity(&req, Some(("en-US", "azure"))).unwrap_err();
            let _ = std::fs::remove_file(&clip);
            assert!(err.contains("consent script"), "got: {err}");
        }

        #[test]
        fn consent_recording_and_metadata_defaults() {
            let clip = write_temp_wav("consent-clip");
            let consent = write_temp_wav("consent");
            let mut req = request(&clip);
            req.consent_file = Some(consent.to_string_lossy().into_owned());
            let identity = build_identity(&req, Some(("en-US", "azure"))).expect("identity");
            let _ = std::fs::remove_file(&clip);
            let _ = std::fs::remove_file(&consent);

            assert_eq!(identity.consent.len(), 1);
            let consent = &identity.consent[0];
            assert_eq!(consent.engine, "azure");
            assert_eq!(consent.sample_rate, 24000);
            assert_eq!(consent.metadata["locale"], "en-US");
            // Request language ("en") wins over the spec locale fallback.
            assert_eq!(consent.metadata["language_code"], "en");
        }

        #[test]
        fn poll_requires_job_id() {
            assert!(poll_clone("azure", "{}", "").unwrap_err().contains("job"));
        }

        #[test]
        fn unknown_engine_errors_without_network() {
            let err = clone_voice("bogus-engine", "{}", "{}").unwrap_err();
            assert!(err.contains("bogus-engine"), "got: {err}");
            let err = consent_spec("bogus-engine", "{}").unwrap_err();
            assert!(err.contains("bogus-engine"), "got: {err}");
        }
    }
}

#[cfg(test)]
mod ffi_tests {
    use super::*;
    use std::ffi::CString;

    fn call_json(ptr: *mut c_char) -> Value {
        assert!(!ptr.is_null(), "FFI must answer with JSON, never null");
        let text = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        crate::tts_free_string(ptr);
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("invalid JSON {text:?}: {e}"))
    }

    #[test]
    fn engines_listing_shape() {
        let value = call_json(tts_cloning_engines());
        if cfg!(feature = "cloning") {
            let ids: Vec<&str> = value
                .as_array()
                .expect("engines JSON array")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            for expected in ["qwen", "elevenlabs", "google", "azure"] {
                assert!(ids.contains(&expected), "{expected} in {ids:?}");
            }
        } else {
            assert!(value["error"]
                .as_str()
                .is_some_and(|e| e.contains("cloning")));
        }
    }

    #[test]
    fn null_arguments_error_instead_of_crashing() {
        let value = call_json(tts_clone_voice(ptr::null(), ptr::null(), ptr::null()));
        assert!(value["error"].is_string(), "got {value}");

        let value = call_json(tts_poll_clone(ptr::null(), ptr::null(), ptr::null()));
        assert!(value["error"].is_string(), "got {value}");

        let value = call_json(tts_clone_consent_spec(ptr::null(), ptr::null()));
        assert!(value["error"].is_string(), "got {value}");
    }

    #[test]
    fn bogus_engine_errors_instead_of_crashing() {
        let engine = CString::new("bogus-engine").unwrap();
        let creds = CString::new("{}").unwrap();
        let request = CString::new("{}").unwrap();
        let value = call_json(tts_clone_voice(
            engine.as_ptr(),
            creds.as_ptr(),
            request.as_ptr(),
        ));
        let err = value["error"].as_str().expect("error string");
        // With the feature on this is the unknown-engine message; without
        // it, the not-compiled-in message. Either way: no crash, no null.
        assert_ne!(err, "");
    }
}
