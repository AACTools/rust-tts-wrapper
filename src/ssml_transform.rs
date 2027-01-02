//! The SSML `<phoneme>` transform layer (#109, the P2G half): engines
//! with no phoneme input receive plain text they pronounce correctly,
//! instead of IPA they cannot read.
//!
//! The third SSML strategy in the per-engine semantics table:
//!
//! | Engine class | SSML strategy |
//! |---|---|
//! | Native SSML (cloud engines) | pass through |
//! | Silence-capable locals | expand: segments + pauses |
//! | Plain-text-only engines | **transform: `<phoneme>` → P2G respell** |
//!
//! `<phoneme ph="h ə ˈ l oʊ">` → the ByT5 P2G model generates a
//! spelling in the engine's language's orthography ("hello") → the
//! engine receives plain text. Respelling is inherently lossy (homoph
//! ones exist) — shipped as a best-effort tier with the round-trip
//! measurements on the model card as the quality record.
//!
//! The middleware wraps plain-text-only engines at the factory level,
//! exactly like the pronunciation middleware (#125) and the word-align
//! middleware (#109): inner → SSML transform → pronunciation → caller.

use crate::byt5_p2g::Byt5P2G;
use crate::engine::{OnAudioCallback, OnBoundaryCallback, OnMarkCallback, TtsEngine};
use crate::types::{SpeakOptions, TtsResult, Voice};
use std::sync::Arc;

/// Wraps a plain-text-only engine so `<phoneme ph="…">` in its SSML
/// input is respelled to the engine's orthography via P2G.
pub struct PhonemeTransformEngine {
    inner: Arc<dyn TtsEngine>,
    p2g: Arc<Byt5P2G>,
    /// The model's internal language tag (ISO 639-3 + variety, e.g.
    /// `eng-US`, `deu`, `fra` — 264 tags). The factory resolves the
    /// engine's BCP-47 language to this via the voicegarden mapping.
    lang_tag: String,
}

impl PhonemeTransformEngine {
    /// Wrap `inner`; `lang_tag` selects the P2G model's output
    /// orthography.
    #[must_use]
    pub fn new(inner: Arc<dyn TtsEngine>, p2g: Arc<Byt5P2G>, lang_tag: &str) -> Self {
        Self {
            inner,
            p2g,
            lang_tag: lang_tag.to_string(),
        }
    }

    /// Replace every `<phoneme ph="…">…</phoneme>` with its P2G
    /// respelling. Unrespellable phonemes (P2G failure) fall back to
    /// the tag's text content — a wrong pronunciation beats no speech.
    fn transform_ssml(&self, text: &str) -> String {
        if !text.contains("<phoneme") {
            return text.to_string();
        }
        // Walk the text, replacing each <phoneme> pair.
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("<phoneme") {
            out.push_str(&rest[..start]);
            // find the closing >
            let Some(tag_end) = rest[start..].find('>') else {
                out.push_str(&rest[start..]);
                return out;
            };
            let tag = &rest[start..=(start + tag_end)];
            // extract ph="…"
            let ph = extract_attr(tag, "ph");
            // find </phoneme>
            let after_tag = &rest[start + tag_end + 1..];
            let Some(close) = after_tag.find("</phoneme>") else {
                out.push_str(&rest[start..]);
                return out;
            };
            let inner_text = &after_tag[..close];
            // Respell or fall back to the inner text
            let replacement = match ph {
                Some(ipa) => match self.p2g.respell(&self.lang_tag, &ipa) {
                    Ok(spelled) => {
                        eprintln!(
                            "p2g: <phoneme ph=\"{ipa}\"> → '{spelled}' ({})",
                            self.lang_tag
                        );
                        spelled
                    }
                    Err(e) => {
                        eprintln!("p2g: respell failed ({e}); using tag text '{inner_text}'");
                        inner_text.to_string()
                    }
                },
                None => inner_text.to_string(),
            };
            out.push_str(&replacement);
            rest = &after_tag[close + "</phoneme>".len()..];
        }
        out.push_str(rest);
        out
    }
}

/// Extract an attribute value from an opening tag: `ph="…"` or
/// `ph='…'`.
fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let pattern = format!("{name}=\"");
    if let Some(start) = tag.find(&pattern) {
        let val_start = start + pattern.len();
        if let Some(end) = tag[val_start..].find('"') {
            return Some(tag[val_start..val_start + end].to_string());
        }
    }
    let pattern = format!("{name}='");
    if let Some(start) = tag.find(&pattern) {
        let val_start = start + pattern.len();
        if let Some(end) = tag[val_start..].find('\'') {
            return Some(tag[val_start..val_start + end].to_string());
        }
    }
    None
}

/// Replace every `<phoneme ph="…">…</phoneme>` with the respelling
/// from `respell`. Extracted as a free function so the SSML text
/// surgery is testable without the model (loop-review finding).
///
/// Unrespellable phonemes (P2G failure) fall back to the tag's text
/// content — a wrong pronunciation beats no speech.
fn transform_phoneme_tags(text: &str, respell: &dyn Fn(&str) -> Result<String, String>) -> String {
    if !text.contains("<phoneme") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<phoneme") {
        out.push_str(&rest[..start]);
        let Some(tag_end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let tag = &rest[start..=start + tag_end];
        let ph = extract_attr(tag, "ph");
        let after_tag = &rest[start + tag_end + 1..];
        let Some(close) = after_tag.find("</phoneme>") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner_text = &after_tag[..close];
        let replacement = if let Some(ipa) = ph {
            match respell(&ipa) {
                Ok(spelled) => spelled,
                Err(_) => inner_text.to_string(),
            }
        } else {
            inner_text.to_string()
        };
        out.push_str(&replacement);
        rest = &after_tag[close + "</phoneme>".len()..];
    }
    out.push_str(rest);
    out
}

impl TtsEngine for PhonemeTransformEngine {
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        let transformed = self.transform_ssml(text);
        self.inner.speak(
            &transformed,
            voice,
            rate,
            pitch,
            volume,
            on_audio,
            on_boundary,
            on_mark,
        )
    }

    fn speak_with_options(
        &self,
        text: &str,
        options: Option<&SpeakOptions>,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        let transformed = self.transform_ssml(text);
        self.inner
            .speak_with_options(&transformed, options, on_audio, on_boundary, on_mark)
    }

    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        let transformed = self.transform_ssml(text);
        self.inner.speak_sync(
            &transformed,
            voice,
            rate,
            pitch,
            volume,
            on_audio,
            on_boundary,
            on_mark,
        )
    }

    fn stop(&self) -> TtsResult<()> {
        self.inner.stop()
    }

    fn pause(&self) -> TtsResult<()> {
        self.inner.pause()
    }

    fn resume(&self) -> TtsResult<()> {
        self.inner.resume()
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        self.inner.get_voices()
    }

    fn engine_id(&self) -> &'static str {
        self.inner.engine_id()
    }

    /// The wrapped engine's rate — the middleware only reshapes text.
    fn output_sample_rate(&self) -> u32 {
        self.inner.output_sample_rate()
    }

    fn streams_at(&self, request: crate::engine::RequestShape<'_>) -> bool {
        self.inner.streams_at(request)
    }

    fn check_credentials(&self) -> TtsResult<bool> {
        self.inner.check_credentials()
    }

    fn check_credentials_status(&self) -> TtsResult<crate::engine::CredentialCheck> {
        self.inner.check_credentials_status()
    }
}

impl std::fmt::Debug for PhonemeTransformEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhonemeTransformEngine")
            .field("inner", &self.inner)
            .field("lang_tag", &self.lang_tag)
            .field("p2g", &"<model>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mock engine that records the text it receives.
    #[derive(Debug)]
    struct RecordingEngine {
        received: std::sync::Mutex<Vec<String>>,
    }

    impl TtsEngine for RecordingEngine {
        fn speak(
            &self,
            text: &str,
            _voice: Option<&str>,
            _rate: f32,
            _pitch: f32,
            _volume: f32,
            _on_audio: Option<OnAudioCallback>,
            _on_boundary: Option<OnBoundaryCallback>,
            _on_mark: Option<OnMarkCallback>,
        ) -> TtsResult<()> {
            self.received.lock().unwrap().push(text.to_string());
            Ok(())
        }
        fn speak_sync(
            &self,
            text: &str,
            voice: Option<&str>,
            rate: f32,
            pitch: f32,
            volume: f32,
            on_audio: Option<OnAudioCallback>,
            on_boundary: Option<OnBoundaryCallback>,
            on_mark: Option<OnMarkCallback>,
        ) -> TtsResult<()> {
            self.speak(
                text,
                voice,
                rate,
                pitch,
                volume,
                on_audio,
                on_boundary,
                on_mark,
            )
        }
        fn stop(&self) -> TtsResult<()> {
            Ok(())
        }
        fn get_voices(&self) -> TtsResult<Vec<Voice>> {
            Ok(vec![])
        }
        fn engine_id(&self) -> &'static str {
            "mock"
        }
        fn output_sample_rate(&self) -> u32 {
            22_050
        }
    }

    #[test]
    fn extract_ph_attribute() {
        assert_eq!(
            extract_attr(r#"<phoneme ph="h ə ˈ l oʊ">"#, "ph"),
            Some("h ə ˈ l oʊ".into())
        );
        assert_eq!(
            extract_attr(r"<phoneme ph='test'>", "ph"),
            Some("test".into())
        );
        assert_eq!(extract_attr("<phoneme>", "ph"), None);
    }

    /// The SSML text surgery, tested without the model via a mock
    /// respell closure (loop-review finding: the core surgery had no
    /// model-free coverage).
    #[test]
    fn phoneme_tags_are_replaced_and_plain_text_passes_through() {
        let ok = |ipa: &str| Ok(format!("[{ipa}]"));
        let fail = |_: &str| Err("model exploded".to_string());

        // Single tag with surrounding text
        assert_eq!(
            transform_phoneme_tags("Say <phoneme ph=\"test\">word</phoneme> now", &ok),
            "Say [test] now",
        );
        // Multiple tags with interleaved text
        assert_eq!(
            transform_phoneme_tags(
                "a <phoneme ph=\"x\">1</phoneme> b <phoneme ph=\"y\">2</phoneme> c",
                &ok,
            ),
            "a [x] b [y] c",
        );
        // Missing ph attribute → falls back to the tag's text content
        assert_eq!(
            transform_phoneme_tags("<phoneme>fallback</phoneme>", &ok),
            "fallback",
        );
        // Unclosed tag → verbatim passthrough
        let unclosed = "text <phoneme ph=\"x\">rest of string";
        assert_eq!(transform_phoneme_tags(unclosed, &ok), unclosed);
        // P2G failure → falls back to the tag's text content
        assert_eq!(
            transform_phoneme_tags("<phoneme ph=\"z\">backup</phoneme>", &fail),
            "backup",
        );
        // No tags → unchanged
        assert_eq!(transform_phoneme_tags("plain text", &ok), "plain text");
        // Tag without closing > → verbatim passthrough
        let no_gt = "text <phoneme ph=\"x\" rest";
        assert_eq!(transform_phoneme_tags(no_gt, &ok), no_gt);
        // Extra attributes alongside ph
        assert_eq!(
            transform_phoneme_tags("<phoneme alphabet=\"ipa\" ph=\"q\">word</phoneme>", &ok,),
            "[q]",
        );
    }

    #[test]
    #[ignore = "needs the ByT5 P2G ONNX models (see scripts/aligner/README.md)"]
    fn phoneme_respells_through_the_middleware() {
        let dir = if let Ok(d) = std::env::var("BYT5_P2G_DIR") {
            std::path::PathBuf::from(d)
        } else {
            eprintln!("BYT5_P2G_DIR not set; skipping");
            return;
        };
        let p2g = Arc::new(
            Byt5P2G::load(
                &dir.join("encoder_model.onnx"),
                &dir.join("decoder_model.onnx"),
            )
            .expect("load P2G"),
        );
        let engine = Arc::new(RecordingEngine {
            received: std::sync::Mutex::new(Vec::new()),
        });
        let mw = PhonemeTransformEngine::new(engine.clone(), p2g, "eng-US");
        // #244: the middleware forwards the wrapped engine's rate
        assert_eq!(mw.output_sample_rate(), 22_050);

        // The model card's own example: <eng-UK>: h a ɪ ə d → hired
        // (using eng-US here — the factory resolves the language tag)
        mw.speak(
            r#"Say <phoneme ph="s ɪ k s">six</phoneme> out loud"#,
            None,
            1.0,
            1.0,
            1.0,
            None,
            None,
            None,
        )
        .expect("speak");

        let received = engine.received.lock().unwrap();
        assert_eq!(received.len(), 1);
        // The EXACT respelled text: the model turned the IPA into the
        // word, and the middleware kept the surrounding text. (Only
        // asserting prefix/suffix would pass even if the tag were merely
        // stripped to its display text.)
        assert_eq!(
            received[0], "Say six out loud",
            "IPA respelled to the intended word"
        );
        eprintln!("  middleware output: '{}'", received[0]);
    }
}
