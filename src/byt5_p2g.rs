//! The ByT5 P2G model runner (issue #109, the P2G half): respells IPA
//! phoneme strings as plain text in a target language's orthography,
//! through the multilingual ByT5 tiny model exported as ONNX.
//!
//! This is the engine behind the SSML `<phoneme>` transform layer: an
//! engine with no phoneme input receives a spelled word it pronounces
//! correctly, instead of the raw IPA it cannot read.
//!
//! The model: [willwade/byt5-p2g-multilingual-tiny](https://huggingface.co/willwade/byt5-p2g-multilingual-tiny)
//! (v8, 17M params, int8 ONNX ≈ 19 MB — smaller than the MMS aligner
//! by 70×). Convention (from the model card):
//!
//! ```text
//! input:  "<lang>: IPA tokens"   → UTF-8 bytes + 3, EOS appended
//! output: autoregressive decode   → argmax until EOS, bytes − 3
//! ```
//!
//! The decoder is a loop: bootstrap `[pad, eos]`, each step feeds the
//! accumulated tokens with a padding mask (causal masking is baked
//! into the ONNX decoder graph), argmax the last position's logits,
//! append until EOS. `max_new_tokens` caps the loop.

use std::path::Path;
use std::sync::{Arc, Mutex};

/// ByT5 token conventions (the model card's, verified by execution).
const BYTE_OFFSET: i64 = 3;
const PAD_ID: i64 = 0;
const EOS_ID: i64 = 1;
/// Cap on the autoregressive decode loop — 20, matching the model's
/// `generation_config.json` max_length (bootstrap + generated).
const MAX_NEW_TOKENS: usize = 20;

/// The P2G respeller: one ort session pair, reused per call.
pub struct Byt5P2G {
    _env: Arc<ort::environment::Environment>,
    encoder: Mutex<ort::session::Session>,
    decoder: Mutex<ort::session::Session>,
}

/// Encode text as ByT5 token ids: UTF-8 bytes + 3, EOS appended.
fn encode(text: &str) -> Vec<i64> {
    text.bytes()
        .map(|b| i64::from(b) + BYTE_OFFSET)
        .chain(std::iter::once(EOS_ID))
        .collect()
}

/// Decode ByT5 token ids back to text: bytes − 3, special tokens
/// dropped.
fn decode(ids: &[i64]) -> String {
    let raw: Vec<u8> = ids
        .iter()
        .filter(|&&i| (BYTE_OFFSET..BYTE_OFFSET + 256).contains(&i))
        .map(|&i| (i - BYTE_OFFSET) as u8)
        .collect();
    String::from_utf8_lossy(&raw).into_owned()
}

impl Byt5P2G {
    /// Load the encoder + decoder ONNX files (the int8 pair from the
    /// HuggingFace repo's `onnx-int8/` directory).
    ///
    /// # Errors
    /// When either file cannot be loaded as an ONNX session.
    pub fn load(encoder_path: &Path, decoder_path: &Path) -> Result<Self, String> {
        fn err<E: std::fmt::Display>(e: E) -> String {
            e.to_string()
        }
        let env = Arc::new(ort::init().build().map_err(|e| format!("ort env: {e}"))?);
        let mk = |path: &Path| -> Result<ort::session::Session, String> {
            ort::session::Session::builder(&env)
                .map_err(err)?
                .with_intra_threads(2)
                .map_err(err)?
                .with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)
                .map_err(err)?
                .commit_from_file(path)
                .map_err(|e| format!("ort session from {}: {e}", path.display()))
        };
        Ok(Self {
            encoder: Mutex::new(mk(encoder_path)?),
            decoder: Mutex::new(mk(decoder_path)?),
            _env: env,
        })
    }

    /// Respell `ipa` as a word spelled in `lang_tag`'s orthography.
    ///
    /// `lang_tag` is the model's internal tag (ISO 639-3 with variety
    /// suffixes: `eng-US`, `eng-UK`, `deu`, `fra`, `rus`, … — 264
    /// tags; the voicegarden `langs.json` maps BCP-47 to these).
    ///
    /// # Errors
    /// When inference fails or the input produces no output tokens.
    pub fn respell(&self, lang_tag: &str, ipa: &str) -> Result<String, String> {
        fn err<E: std::fmt::Display>(e: E) -> String {
            e.to_string()
        }
        let input = format!("<{lang_tag}>: {ipa}");
        let enc_ids = encode(&input);
        let enc_len = enc_ids.len();

        // Encoder: single forward pass.
        let hidden = {
            let mut session = self.encoder.lock().map_err(|_| "encoder poisoned")?;
            let input_tensor =
                ort::value::Tensor::from_array((vec![1usize, enc_len], enc_ids.clone()))
                    .map_err(err)?;
            let enc_mask_tensor =
                ort::value::Tensor::from_array((vec![1usize, enc_len], vec![1i64; enc_len]))
                    .map_err(err)?;
            let outputs = session
                .run(ort::inputs!["input_ids" => input_tensor, "attention_mask" => enc_mask_tensor])
                .map_err(err)?;
            let (shape, data) = outputs["last_hidden_state"]
                .try_extract_tensor::<f32>()
                .map_err(err)?;
            (shape.to_vec(), data.to_vec())
        };
        let enc_shape = hidden.0;
        let enc_data = hidden.1;
        // Reshape [1, s, 256] for the decoder's cross-attention input.
        #[allow(clippy::cast_possible_truncation)]
        let s = enc_shape[1] as usize;
        #[allow(clippy::cast_possible_truncation)]
        let d = enc_shape[2] as usize;

        // Decoder: autoregressive loop from the [pad, eos] bootstrap.
        let mut dec_ids: Vec<i64> = vec![PAD_ID, EOS_ID];
        let mut generated: Vec<i64> = Vec::new();

        {
            let mut session = self.decoder.lock().map_err(|_| "decoder poisoned")?;
            for _ in 0..MAX_NEW_TOKENS {
                let t = dec_ids.len();
                let input_tensor =
                    ort::value::Tensor::from_array((vec![1usize, t], dec_ids.clone()))
                        .map_err(err)?;
                // The decoder takes encoder_hidden_states as a 3D
                // tensor [1, s, d] — rebuild it from the flat data.
                let hidden_tensor =
                    ort::value::Tensor::from_array((vec![1usize, s, d], enc_data.clone()))
                        .map_err(err)?;
                let enc_mask =
                    ort::value::Tensor::from_array((vec![1usize, enc_len], vec![1i64; enc_len]))
                        .map_err(err)?;
                let dec_mask = ort::value::Tensor::from_array((vec![1usize, t], vec![1i64; t]))
                    .map_err(err)?;

                let outputs = session
                    .run(ort::inputs![
                        "input_ids" => input_tensor,
                        "attention_mask" => dec_mask,
                        "encoder_hidden_states" => hidden_tensor,
                        "encoder_attention_mask" => enc_mask,
                    ])
                    .map_err(err)?;
                let (logits_shape, logits_data) =
                    outputs["logits"].try_extract_tensor::<f32>().map_err(err)?;
                // shape [1, t, vocab] — argmax of the LAST position
                let vocab = logits_shape[2] as usize;
                let offset = vocab * (t - 1);
                let last = &logits_data[offset..(offset + vocab).min(logits_data.len())];
                let best = last
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .map_or(0, |(i, _)| i64::try_from(i).unwrap_or(0));
                if best == EOS_ID {
                    break;
                }
                generated.push(best);
                dec_ids.push(best);
            }
        }

        if generated.is_empty() {
            return Err("P2G produced no output tokens".into());
        }
        Ok(decode(&generated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_appends_eos() {
        let ids = encode("hi");
        assert_eq!(ids, vec![i64::from(b'h') + 3, i64::from(b'i') + 3, 1]);
    }

    #[test]
    fn decode_drops_specials() {
        assert_eq!(decode(&[i64::from(b'h') + 3, i64::from(b'i') + 3]), "hi");
        assert_eq!(
            decode(&[0, 1, i64::from(b'h') + 3, 2, i64::from(b'i') + 3, 1]),
            "hi"
        );
        assert_eq!(decode(&[]), "");
    }

    /// The live P2G round trip (issue #109's gate). Needs the ONNX
    /// models downloaded:
    ///
    /// ```text
    /// BYT5_P2G_DIR=~/.cache/rust-tts-wrapper/byt5-p2g \
    ///     cargo test --features word-align --lib byt5 -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs the ByT5 P2G ONNX models (see scripts/aligner/README.md)"]
    fn respells_known_words() {
        let dir = if let Ok(d) = std::env::var("BYT5_P2G_DIR") {
            std::path::PathBuf::from(d)
        } else {
            eprintln!("BYT5_P2G_DIR not set; skipping");
            return;
        };
        let p2g = Byt5P2G::load(
            &dir.join("encoder_model.onnx"),
            &dir.join("decoder_model.onnx"),
        )
        .expect("load P2G models");

        // The model card's own examples (test words it was not trained
        // on and got right) — the strongest ground truth available.
        let cases = [
            ("eng-UK", "h a ɪ ə d", "hired"),
            ("spa", "d e b e n g a", "devenga"),
            ("fra", "m ɛ ʁ", "mer"),
            ("eng-US", "s ɪ k s", "six"),
        ];
        let mut hits = 0;
        for (lang, ipa, want) in cases {
            let out = p2g.respell(lang, ipa).expect("respell");
            let ok = out == want;
            hits += usize::from(ok);
            eprintln!(
                "  <{lang}>: {ipa} → '{out}' (want '{want}') {}",
                if ok { "✓" } else { "" }
            );
        }
        // The tiny model's own benchmark is ~71% exact; on the model
        // card's cherry-picked examples it should be near-perfect.
        assert!(hits >= 3, "expected ≥3/4 exact, got {hits}/4");
    }
}
