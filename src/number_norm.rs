//! Per-language number normalizers, on their own.
//!
//! Digits → words in a model's language (`"42"` → `"zweiundvierzig"`,
//! `"quarante-deux"`, … — 35+ languages), for engines whose front end
//! cannot read numbers itself: character vocabularies (MMS) that would
//! articulate raw digits one by one, or an engine that needs number words
//! in the voice's language rather than English. This is the pure part of
//! [`crate::sherpa_g2p`]: no bundle loader, no FST, no data download —
//! enable it with the `number-normalizers` feature.
//!
//! ```
//! use rust_tts_wrapper::number_norm::normalize_digits_in_text;
//! let (text, dropped) = normalize_digits_in_text("Ich bin 42 Jahre alt.", "de");
//! assert_eq!(text, "Ich bin zweiundvierzig Jahre alt.");
//! assert_eq!(dropped, 0);
//! ```
//!
//! Unhandled numerics (malformed separators, out of range, a locale
//! without rules) are reported through the drop count, never expanded in
//! the wrong language; a language without a normalizer gets the identity
//! (digit-bearing tokens drop with a count).

#[allow(deprecated)] // re-export only
pub use crate::sherpa_g2p::normalizer_for;
pub use crate::sherpa_g2p::{normalize_digits_in_text, token_parts_with, LangNormalizer};
