//! Phoneme-convention mapping from voicegarden (gruut) lexicons to
//! sherpa-onnx model vocabularies, and sherpa-format `lexicon.txt`
//! generation for espeak-orphaned models (piper, matcha-en, kokoro-en,
//! kitten) under sherpa-onnx 2.x.
//!
//! sherpa-onnx 2.0 removed the bundled espeak-ng phonemizer; models whose
//! only phonetic front-end was `espeak-ng-data/` synthesize silence
//! unless a lexicon ships beside the model. This module generates one
//! from the MIT-licensed voicegarden gruut lexicons (see #66).
//!
//! Two converter flavors:
//! - [`PhonemeMap::for_english`] — the #66/#67 tables for English
//!   (gruut → misaki/espeak conventions, P2P pairs, phonological rules).
//! - [`VocabPhonemeMap`] — the vocabulary-driven ladder for any bundle
//!   language (#82): no per-language tables, everything derived from the
//!   target `tokens.txt` plus universal Unicode facts (tie bars, length
//!   marks, the offglide breve, ASCII→IPA homoglyphs, NFD base
//!   stripping). Validated against `piper-de_DE-thorsten-medium`: the
//!   base `de` bundle converts 277,912/277,912 entries, expanded `deu`
//!   333,944/333,945 (one loanword carries `ɝ`, which no German model
//!   vocabulary contains).
//!
//! Non-English gruut languages (de, fr, es, …) follow the same pattern:
//! the generator reads the target model's `tokens.txt` and only emits
//! words whose phonemes are fully in-vocabulary after mapping, so it
//! works for any language where the gruut inventory ⊆ model inventory
//! (or decomposes into it).

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization as _;

/// A gruut→model phoneme mapping. Each gruut source symbol maps to a
/// sequence of model-vocabulary symbols (identity for most, two-part
/// decomposition for diphthongs/affricates, stress + parts for stressed
/// variants).
#[derive(Debug)]
pub struct PhonemeMap {
    /// gruut symbol → sequence of target-vocab symbols
    map: std::collections::HashMap<String, Vec<String>>,
    /// the target vocabulary (from tokens.txt) — used to filter unmapped
    target_vocab: HashSet<String>,
}

/// gruut English base phonemes that appear as single IPA characters in
/// every observed sherpa-onnx English model vocabulary.
const GRUUT_EN_IDENTITY: &[&str] = &[
    "b", "d", "f", "h", "i", "j", "k", "l", "m", "n", "p", "s", "t", "u", "v", "w",
    "z", // consonants
    "æ", "ð", "ŋ", "ɑ", "ɔ", "ə", "ɚ", "ɛ", "ɡ", "ɪ", "ɹ", "ʃ", "ʊ", "ʌ", "ʒ",
    "θ", // vowels & fricatives
];

/// gruut multi-character symbols and their two-part decompositions.
/// Every component character is present in every observed vocabulary.
const GRUUT_EN_DECOMP: &[(&str, &str, &str)] = &[
    ("aɪ", "a", "ɪ"),
    ("aʊ", "a", "ʊ"),
    ("eɪ", "e", "ɪ"),
    ("oʊ", "o", "ʊ"),
    ("ɔɪ", "ɔ", "ɪ"),
    ("t͡ʃ", "t", "ʃ"),
    ("d͡ʒ", "d", "ʒ"),
];

const STRESS_PRIMARY: &str = "ˈ";
const STRESS_SECONDARY: &str = "ˌ";

/// Lexicon-generation failure (parse or generation error message).
#[derive(Debug)]
pub struct LexiconGenError(pub String);

impl std::fmt::Display for LexiconGenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for LexiconGenError {}

impl PhonemeMap {
    /// Build a mapping for the gruut English inventory against a target
    /// model's `tokens.txt` vocabulary.
    ///
    /// # Errors
    /// Returns an error if the tokens.txt is unreadable or if any
    /// identity-mapped symbol is absent from the vocabulary (the model
    /// uses a non-IPA convention — kitten/matcha non-English variants).
    pub fn for_english(tokens_path: &Path) -> Result<Self, LexiconGenError> {
        let target_vocab = read_tokens_txt(tokens_path)?;

        // verify all identity symbols are in the target vocab
        let missing: Vec<&str> = GRUUT_EN_IDENTITY
            .iter()
            .filter(|s| !target_vocab.contains(**s))
            .copied()
            .collect();
        if !missing.is_empty() {
            return Err(LexiconGenError(format!(
                "target vocabulary missing {} identity symbols: {} — not an IPA-convention English model",
                missing.len(),
                missing.join(" ")
            )));
        }

        // verify all decomposition components are in the target vocab
        for (src, a, b) in GRUUT_EN_DECOMP {
            if !target_vocab.contains(*a) || !target_vocab.contains(*b) {
                return Err(LexiconGenError(format!(
                    "target vocabulary missing decomposition components for {src}: need {a} + {b}"
                )));
            }
        }

        let mut map = std::collections::HashMap::new();

        // identity symbols
        for sym in GRUUT_EN_IDENTITY {
            map.insert((*sym).to_string(), vec![(*sym).to_string()]);
        }

        // decompositions
        for (src, a, b) in GRUUT_EN_DECOMP {
            let parts = vec![a.to_string(), b.to_string()];
            map.insert((*src).to_string(), parts.clone());
            // stressed variants: ˈsrc → ˈ a b, ˌsrc → ˌ a b
            map.insert(format!("{STRESS_PRIMARY}{src}"), {
                let mut v = vec![STRESS_PRIMARY.to_string()];
                v.extend(parts.iter().cloned());
                v
            });
            map.insert(format!("{STRESS_SECONDARY}{src}"), {
                let mut v = vec![STRESS_SECONDARY.to_string()];
                v.extend(parts.iter().cloned());
                v
            });
        }

        Ok(Self { map, target_vocab })
    }

    /// Map a sequence of gruut phoneme tokens to target-vocabulary tokens.
    /// Returns `None` if any token is unmappable (caller should skip the
    /// word — partial lexicons are fine, sherpa falls back to character
    /// splitting for OOV words).
    #[must_use]
    pub fn map_phonemes(&self, gruut_tokens: &[&str]) -> Option<Vec<String>> {
        let mut out = Vec::with_capacity(gruut_tokens.len() + 2);
        for tok in gruut_tokens {
            if let Some(mapped) = self.map.get(*tok) {
                out.extend(mapped.iter().cloned());
            } else if self.target_vocab.contains(*tok) {
                // already in the target vocab (punctuation, pauses, etc.)
                out.push((*tok).to_string());
            } else {
                return None;
            }
        }
        Some(out)
    }

    /// Number of gruut source symbols in the mapping.
    #[must_use]
    pub fn source_symbol_count(&self) -> usize {
        self.map.len()
    }
}

/// Read a sherpa-onnx `tokens.txt` into a vocabulary set.
/// Format: `symbol id` per line (the id is ignored; symbols may be
/// multi-character Unicode).
///
/// # Errors
/// Returns an error if the file is unreadable or contains invalid UTF-8.
pub fn read_tokens_txt_public(path: &Path) -> Result<HashSet<String>, LexiconGenError> {
    read_tokens_txt(path)
}

/// Derive a missing `tokens.txt` from the model's own vocabulary
/// source, in order: a Piper voice's `.onnx.json` config
/// (`phoneme_id_map`: symbol → `[id]`), an MMS `vocab.json`
/// (symbol → id), or a `tokenizer.json` `model.vocab`.
///
/// Raw Piper downloads (VoiceGarden-SAPI provisions some voices this
/// way) ship `X.onnx` + `X.onnx.json` with no `tokens.txt`; the
/// sherpa-onnx archives generate one from the same map. Inverting it
/// (sorted by id, `symbol id` per line) reproduces those files —
/// verified entry-for-entry against
/// `vits-piper-ku_TR-berfin_renas-medium` (161/161, including the
/// space symbol at id 3 whose line is `"  3"`). MMS `vocab.json`
/// derivation likewise matches sherpa's shipped MMS `tokens.txt`
/// including its case-duplicate lines (#204). Manually-placed MMS
/// dirs (facebook `mms-tts-*` vocab.json beside a converted
/// `model.onnx`) take the vocab.json path.
///
/// Symbols are filtered the way sherpa-onnx's own converter filters
/// them: single-character only (its Piper token reader `_Exit`s the
/// host process on a multi-character token), plus no whitespace
/// symbols other than the space itself. Multi-id lists take the
/// first id; bare-int values are accepted. Duplicate ids keep the
/// lexicographically first symbol (deterministic).
///
/// No-op (`Ok(false)`) when `tokens.txt` exists, when no
/// `.onnx.json` with a sibling `.onnx` exists, or when the map is
/// implausibly small. Writes atomically (temp sibling + rename, the
/// lexicon generation pattern). Returns `Ok(true)` when written.
///
/// # Errors
/// Returns an error when a candidate config exists but cannot be
/// read/parsed or the write fails.
// clippy suggests Path::extension here, but these are file-name strings
#[allow(clippy::case_sensitive_file_extension_comparisons)]
pub fn ensure_tokens_txt(model_dir: &Path) -> Result<bool, LexiconGenError> {
    // Unique temp names across threads/processes (lexicon pattern).
    static GEN_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dest = model_dir.join("tokens.txt");
    if dest.exists() {
        return Ok(false);
    }
    // Gather sources in one directory pass. Only configs whose .onnx
    // sits beside them count: an orphaned config (stale/mismatched)
    // must never lock in a wrong-but-loadable tokens.txt via the
    // exists-gate above.
    let mut paired_json: Vec<PathBuf> = Vec::new();
    let mut has_onnx = false;
    let rd = std::fs::read_dir(model_dir)
        .map_err(|e| LexiconGenError(format!("reading {}: {e}", model_dir.display())))?;
    for entry in rd.filter_map(Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".onnx") && !lower.ends_with(".onnx.json") {
            has_onnx = true;
        }
        if let Some(stem) = name.strip_suffix(".onnx.json") {
            if model_dir.join(format!("{stem}.onnx")).is_file() {
                paired_json.push(entry.path());
            }
        }
    }
    paired_json.sort();

    // Source chain (#204): Piper phoneme_id_map, then MMS vocab.json,
    // then tokenizer.json model.vocab. Each source that exists but
    // yields <10 usable entries falls through to the next.
    let mut pairs: Vec<(i64, String)> = Vec::new();
    if let Some(cfg_path) = paired_json.first() {
        if let Some(map) = read_json_object_map(cfg_path, &["phoneme_id_map"])? {
            pairs = collect_token_pairs(&map, false);
        }
    }
    if pairs.len() < 10 && has_onnx {
        let vocab = model_dir.join("vocab.json");
        if vocab.is_file() {
            if let Some(map) = read_json_object_map(&vocab, &[])? {
                pairs = collect_token_pairs(&map, true);
            }
        }
    }
    if pairs.len() < 10 && has_onnx {
        let tokenizer = model_dir.join("tokenizer.json");
        if tokenizer.is_file() {
            if let Some(map) = read_json_object_map(&tokenizer, &["model", "vocab"])? {
                pairs = collect_token_pairs(&map, true);
            }
        }
    }
    // Real inventories are 30+ symbols; refuse junk maps the way the
    // MMS tokens fetch refuses implausible files.
    if pairs.len() < 10 {
        return Ok(false);
    }
    pairs.sort();
    let mut out = String::new();
    for (id, symbol) in &pairs {
        use std::fmt::Write as _;
        let _ = writeln!(out, "{symbol} {id}");
    }
    // Atomic write: unique temp sibling + rename (lexicon pattern).
    let n = GEN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = model_dir.join(format!("tokens.txt.{}.{n}.tmp", std::process::id()));
    let write_res = std::fs::write(&tmp, out).and_then(|()| std::fs::rename(&tmp, &dest));
    if let Err(e) = write_res {
        std::fs::remove_file(&tmp).ok();
        return Err(LexiconGenError(format!("writing {}: {e}", dest.display())));
    }
    Ok(true)
}

/// Read the JSON object at `key_path` in `path` (`&[]` = the root
/// object). `Ok(None)` when the key path is absent or not an object;
/// read/parse failures are `Err` (a present-but-broken source should
/// be visible, not silently skipped).
fn read_json_object_map(
    path: &Path,
    key_path: &[&str],
) -> Result<Option<serde_json::Map<String, serde_json::Value>>, LexiconGenError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| LexiconGenError(format!("reading {}: {e}", path.display())))?;
    let json: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| LexiconGenError(format!("parsing {}: {e}", path.display())))?;
    let mut cur = &json;
    for key in key_path {
        let Some(next) = cur.get(*key) else {
            return Ok(None);
        };
        cur = next;
    }
    Ok(cur.as_object().cloned())
}

/// Collect `(id, symbol)` pairs from a symbol→id map under the
/// host-safety filter (see [`ensure_tokens_txt`]). Iteration is in
/// symbol order so results are deterministic regardless of
/// serde_json's `preserve_order` feature. With `case_dups`, each
/// symbol also emits its case-swapped counterpart at the same id
/// (sherpa's MMS conversion does this; its Piper files don't).
fn collect_token_pairs(
    map: &serde_json::Map<String, serde_json::Value>,
    case_dups: bool,
) -> Vec<(i64, String)> {
    let mut entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut out: Vec<(i64, String)> = Vec::new();
    // Symbols already emitted (base or case-alt): cross-symbol case
    // folds can collide (σ/ς both uppercase to Σ; ı/i to I) — sherpa's
    // converter suppresses duplicate-uppercased symbols entirely, so
    // first-emitted wins here too.
    let mut emitted: HashSet<String> = HashSet::new();
    let usable = |symbol: &str| {
        symbol.chars().count() == 1
            && (symbol == " " || !symbol.chars().next().is_some_and(char::is_whitespace))
    };
    for (symbol, value) in entries {
        if !usable(symbol) {
            continue;
        }
        let id_opt = value.as_i64().or_else(|| {
            value
                .as_array()
                .and_then(|a| a.first())
                .and_then(serde_json::Value::as_i64)
        });
        let Some(id) = id_opt else { continue };
        if id < 0 {
            continue;
        }
        out.push((id, symbol.clone()));
        emitted.insert(symbol.clone());
        if case_dups {
            for alt in [symbol.to_lowercase(), symbol.to_uppercase()] {
                if alt != *symbol
                    && usable(&alt)
                    && !map.contains_key(&alt)
                    && !emitted.contains(&alt)
                {
                    emitted.insert(alt.clone());
                    out.push((id, alt));
                }
            }
        }
    }
    out
}

// ──────────────────────────────────────────────────────────────────
// Vocabulary-driven symbol ladder (#82)
// ──────────────────────────────────────────────────────────────────

/// Tie bars joining an affricate into one symbol (`p͡f`, `t͡s`).
const TIE_BARS: [char; 2] = ['\u{0361}', '\u{035C}'];
/// Modifier letters that lengthen the preceding vowel.
const LENGTH_MARKS: [char; 2] = ['\u{02D0}', '\u{02D1}'];
/// Stress marks (suprasegmental; German bundle carries none, gruut
/// English does).
const STRESS_MARKS: [char; 2] = ['\u{02C8}', '\u{02CC}'];
/// Diacritics stripped after identity/tie/modifier attempts: the
/// offglide breve (`̯`, diphthong offglides `aʊ̯`), syllabic (`̩`),
/// voiceless (`̥`), nasalized (`̃`), lowered (`̞`), dental (`̪`),
/// raised (`̝`), pre-aspirated (`ˀ`). Occurrence counts in the v0.3.1
/// German bundles are recorded in SHERPA_NONENGLISH_G2P_PLAN.md (the
/// offglide breve is common — ~12k — the rest ≤60 each).
const STRIPPABLE_DIACRITICS: [char; 9] = [
    '\u{032F}', '\u{0329}', '\u{0325}', '\u{0303}', '\u{031E}', '\u{032A}', '\u{031D}', '\u{02C0}',
    // ʱ voiced-aspiration release (wave-3: WikiPron hi/ur/gu emit ɡʱ;
    // the voices carry plain ɡ — a modifier LETTER, so NFD never
    // drops it)
    '\u{02B1}',
];

/// ASCII→IPA homoglyphs: phonemizers that emit ASCII look-alikes for IPA
/// letters. NFC/NFD do NOT fold these. ASCII `g` appears 92,996 times in
/// the deu lexicon; IPA `ɡ` (U+0261) is what piper vocabularies carry.
const HOMOGLYPHS: &[(char, char)] = &[('g', '\u{0261}')];

/// Multi-character sound-identity equivalences — notations for the
/// SAME sound that the char-level homoglyph pass cannot express.
/// `r̝` (r + combining caron, the raised-trill notation WikiPron's
/// Polish lexicons use for graphemic *rz*) is the voiced retroflex
/// fricative the piper voices tokenize as `ʐ` (voicegarden-lexicons#5
/// audit; folding it closes the pol bundle to ~0 phone drops — the
/// NFD mark-drop would otherwise degrade it to the trill `r`). Both
/// spellings are listed because `map_symbol` NFC-normalizes first:
/// r + U+030C composes to the precomposed `ř` (U+0159). In-vocab
/// identity always outranks the fold, so a Czech voice whose
/// vocabulary carries its own `ř` is untouched.
const SOUND_EQUIV: &[(&str, &str)] = &[
    ("r\u{030C}", "ʐ"),
    ("\u{0159}", "ʐ"),
    // retroflex flap → tap (wave-3 bn: mimic3 carries ɾ not ɽ; voices
    // that carry their own ɽ win at identity)
    ("\u{027D}", "\u{027E}"),
    // prenasalized g → ŋ + ɡ (wave-3 sw: the voice carries both
    // separately; a MULTI-SYMBOL target — the ladder splits on
    // spaces and requires every part in-vocabulary)
    ("\u{1D51}g", "\u{014B} \u{0261}"),
    // the prenasalization modifier alone (the OOV fallback emits
    // ᵑ and g as separate symbols) → the plain nasal
    ("\u{1D51}", "\u{014B}"),
    // the rest of the prenasalized class (sw lexicon): each
    // decomposes to its nasal + stop, which the voices carry
    // separately — ᵐɓ m ɓ, ⁿd̄ n d, ⁿz n z, ⁿd͡ʒ n d ʒ
    ("\u{1D50}\u{0253}", "m \u{0253}"),
    ("\u{207F}\u{0257}", "n \u{0257}"),
    ("\u{207F}z", "n z"),
    ("\u{207F}d\u{0361}\u{0292}", "n d \u{0292}"),
    // lone modifiers (the fallback path emits them detached)
    ("\u{1D50}", "m"),
    ("\u{207F}", "n"),
    // broad-IPA vowel/glide notations the Indic voices tokenize with
    // their plain counterparts (wave-4 gu: the WikiPron gu bundle
    // writes ɑ 2,068× and ɦ/ɭ ~300× each; mimic3-gu carries a/h/l —
    // identity still wins for voices that carry ɑ/ɦ/ɭ themselves)
    ("\u{0251}", "a"), // ɑ → a
    ("\u{0266}", "h"), // ɦ (voiced glottal) → h
    ("\u{026D}", "l"), // ɭ (retroflex lateral) → l
    // voiced postalveolar fricative → its voiceless counterpart
    // (wave-4 gu: mimic3-gu has no ʒ, so every d͡ʒ in the bundle
    // failed the tie-split; d + ʃ degrades the affricate instead of
    // dropping the word — voices carrying ʒ keep it via identity)
    ("\u{0292}", "\u{0283}"), // ʒ → ʃ
    // mimic3-vi carries neither ɨ nor ɓ (#227): the high central
    // vowel folds to i, the voiced bilabial implosive (U+0253) to
    // b — the closest tokens the voice was trained with. Voices
    // carrying ɨ/ɓ themselves keep them via identity. (U+0263 is
    // ɣ, the voiced velar fricative — folds to ɡ where uncarried;
    // mimic3-vi carries ɣ itself.)
    ("\u{0268}", "i"),        // ɨ → i
    ("\u{0253}", "b"),        // ɓ → b
    ("\u{0263}", "\u{0261}"), // ɣ → ɡ
    // ASCII r → IPA ɹ where the voice carries only ɹ (mimic3-vi:
    // its last 9 unmappable lexicon entries all lead with r, #227)
    ("r", "\u{0279}"), // r → ɹ
    // retroflex pair mimic3-vi lacks (#227 remainder): voiced
    // fricative devoices to ʂ (mirrors ʒ→ʃ), voiceless plosive
    // neutralizes place to t (mirrors ɭ→l)
    ("\u{0290}", "\u{0282}"), // ʐ → ʂ
    ("\u{0288}", "t"),        // ʈ → t
    ("\u{0256}", "d"),        // ɖ → d
];

fn homoglyph_sub(s: &str) -> String {
    s.chars()
        .map(|c| {
            HOMOGLYPHS
                .iter()
                .find(|(a, _)| *a == c)
                .map_or(c, |(_, b)| *b)
        })
        .collect()
}

/// Sound-identity substitution for multi-char symbols; identity for
/// everything else.
fn sound_equiv_sub(s: &str) -> String {
    SOUND_EQUIV
        .iter()
        .find(|(a, _)| s == *a)
        .map_or_else(|| s.to_string(), |(_, b)| b.to_string())
}

/// Resolve a sound-equivalence candidate that may be MULTI-SYMBOL
/// (space-separated): every part must be in the vocabulary, else the
/// mapping does not apply (wave-3: ᵑg → "ŋ ɡ").
fn sound_equiv_multi(vocab: &std::collections::HashSet<String>, sym: &str) -> Option<Vec<String>> {
    let target = sound_equiv_sub(sym);
    if target == sym || !target.contains(' ') {
        return None;
    }
    let parts: Vec<String> = target.split(' ').map(str::to_string).collect();
    parts.iter().all(|p| vocab.contains(p)).then_some(parts)
}

/// A bundle phone symbol → model-token-sequence mapper driven entirely
/// by the target vocabulary: no per-language tables. The ladder, per
/// symbol (SHERPA_NONENGLISH_G2P_PLAN.md Phase 2, rules 1–10; every
/// candidate validates against the vocabulary before emitting, segments
/// resolve recursively, resolutions are memoized):
///
/// 1. NFC → exact vocabulary match (identity);
/// 2. homoglyph substitution (`g` → `ɡ`) and sound-identity
///    substitution (`r̝` → `ʐ`, the WikiPron-notation raised trill the
///    Polish lexicons use for *rz*), identity retry;
/// 3. tie bars: the tie-stripped whole (`p͡f` → `pf`) if it is a token,
///    else split at the tie bars and resolve each segment recursively
///    (`p͡f` → `p` `f`; `t͡s̯` → `t` `s` via the segment ladder);
/// 4. trailing length-mark split (`uː` → `u` `ː`; `kˑ` → `k` `ˑ`),
///    base resolved recursively;
/// 5. stress marks (checked before the diacritic strips so an in-vocab
///    composite like `ˈs̯` keeps its parts): bare marks absent from the
///    vocabulary map to nothing (dropped); stress-prefixed symbols
///    retry without the prefix and KEEP the mark when the vocabulary
///    carries it;
/// 6. strip one strippable diacritic and recurse (offglide breve before
///    the rare ones);
/// 7. NFD: precomposed letters (`ã ä ü õ`) decompose to base + combining
///    mark; drop the marks and retry (`äː` → `a` `ː`);
/// 8. character split as the last resort (`aʊ̯` → `a` `ʊ` after the
///    breve strip);
/// 9. tone digits: bare ASCII digits are suprasegmental tone symbols
///    in bundles that encode tone numerically (the vi bundle: `aː 2`,
///    `t 3` — ~58k occurrences); a digit the vocabulary does not carry
///    maps to nothing, exactly like a bare uncarried stress mark
///    (voices that carry digits — piper-vi vais1000 — keep them via
///    rule 1). Trailing tone digits / aspiration `ʰ` attached to a
///    composite are dropped only after char-split fails, so a voice
///    carrying `ʰ` still splits `tʰ` → `t` `ʰ` while a voice without
///    it (piper-vi vivos) degrades `tʰ` → `t` instead of dropping
///    the word (#220). The glottal stop `ʔ` follows the same
///    bare/trailing drop when uncarried (mimic3-vi carries none;
///    every word written with one dropped whole, #227);
/// 10. else `None` — unmappable (the caller skips the word / entry).
///
/// Resolutions are memoized per symbol: a lexicon repeats symbols
/// heavily (92,996 `g`s), and the ladder allocates.
pub struct VocabPhonemeMap {
    target_vocab: HashSet<String>,
    cache: std::collections::HashMap<String, Option<Vec<String>>>,
}

impl VocabPhonemeMap {
    /// Build a ladder over a model's `tokens.txt`.
    ///
    /// # Errors
    /// Returns an error if the tokens.txt is unreadable, invalid UTF-8,
    /// or parses to an empty vocabulary (same refusal as the English
    /// path: an empty vocabulary would silently convert nothing).
    pub fn for_language(tokens_path: &Path) -> Result<Self, LexiconGenError> {
        let target_vocab = read_tokens_txt(tokens_path)?;
        if target_vocab.is_empty() {
            return Err(LexiconGenError(format!(
                "{} parsed to an empty vocabulary — refusing to convert a lexicon",
                tokens_path.display()
            )));
        }
        Ok(Self {
            target_vocab,
            cache: std::collections::HashMap::new(),
        })
    }

    /// Map one bundle phone symbol to target-vocabulary tokens. `None` =
    /// unmappable; `Some(vec![])` = resolves to nothing (a stress mark
    /// or tone digit the vocabulary does not carry). Input is
    /// NFC-normalized first (rule 1).
    #[must_use]
    pub fn map_symbol(&mut self, sym: &str) -> Option<Vec<String>> {
        if let Some(cached) = self.cache.get(sym) {
            return cached.clone();
        }
        let nfc: String = sym.nfc().collect();
        let resolved = self.resolve(&nfc);
        self.cache.insert(sym.to_string(), resolved.clone());
        resolved
    }

    /// The ladder, on the memoized path's already-NFC'd input.
    fn resolve(&mut self, sym: &str) -> Option<Vec<String>> {
        // rules 1–2: identity, homoglyph identity, sound identity
        for candidate in [sym.to_string(), homoglyph_sub(sym), sound_equiv_sub(sym)] {
            if self.target_vocab.contains(&candidate) {
                return Some(vec![candidate]);
            }
        }
        // multi-symbol sound equivalence (ᵑg → "ŋ ɡ"): every part
        // must be in-vocabulary (wave-3)
        if let Some(parts) = sound_equiv_multi(&self.target_vocab, sym) {
            return Some(parts);
        }
        // rule 3: tie bars
        if sym.chars().any(|c| TIE_BARS.contains(&c)) {
            let stripped: String = sym.chars().filter(|c| !TIE_BARS.contains(c)).collect();
            if self.target_vocab.contains(&stripped) {
                return Some(vec![stripped]);
            }
            let mut out = Vec::new();
            let mut all = true;
            for segment in tie_segments(sym) {
                if let Some(mut parts) = self.resolve_segment(&segment) {
                    out.append(&mut parts);
                } else {
                    all = false;
                    break;
                }
            }
            if all {
                return Some(out);
            }
        }
        self.resolve_segment(sym)
    }

    /// The segment ladder (no tie bars inside): identity, homoglyph,
    /// length-mark split, diacritic strip (recursive), NFD base strip,
    /// stress handling, char split.
    fn resolve_segment(&mut self, seg: &str) -> Option<Vec<String>> {
        // rules 1–2 again at segment level
        for candidate in [seg.to_string(), homoglyph_sub(seg), sound_equiv_sub(seg)] {
            if self.target_vocab.contains(&candidate) {
                return Some(vec![candidate]);
            }
        }
        // multi-symbol sound equivalence (segment level)
        if let Some(parts) = sound_equiv_multi(&self.target_vocab, seg) {
            return Some(parts);
        }
        // rule 4: trailing length mark splits off; the base resolves
        // recursively (e.g. `ɡ̥ː` strips U+0325 first, then splits)
        let last = seg.chars().next_back();
        if last.is_some_and(|c| LENGTH_MARKS.contains(&c)) {
            let base: String = seg.chars().take(seg.chars().count() - 1).collect();
            if let Some(mut parts) = self.resolve_segment(&base) {
                parts.push(last.unwrap().to_string());
                if parts.iter().all(|p| self.target_vocab.contains(p)) {
                    return Some(parts);
                }
            }
        }
        // rule 7: stress marks
        let chars: Vec<char> = seg.chars().collect();
        if chars.len() == 1 && STRESS_MARKS.contains(&chars[0]) {
            // a bare stress mark the vocabulary does not carry → emit
            // nothing (identity above already handled the carried case)
            return Some(Vec::new());
        }
        // rule 9 (bare): a tone digit (or lone aspiration modifier)
        // the vocabulary does not carry → emit nothing, like a bare
        // stress mark (identity already handled the carried case).
        // The glottal stop joins them (#227): mimic3-vi carries no
        // ʔ at all, so every lexicon word written with one — most
        // tone-6 (nặng) syllables end in ʔ — dropped whole, when
        // the trained voice simply renders the syllable without
        // the glottal segment.
        if chars.len() == 1
            && (chars[0].is_ascii_digit() || chars[0] == '\u{02B0}' || chars[0] == '\u{0294}')
        {
            return Some(Vec::new());
        }
        if chars.first().is_some_and(|c| STRESS_MARKS.contains(c)) {
            let mark = chars[0];
            let rest: String = chars[1..].iter().collect();
            if let Some(mut parts) = self.resolve_segment(&rest) {
                // the mark is kept only when the vocabulary carries it
                // (rule 7: deleted when absent); prepending preserves
                // prosody for languages whose bundles stress-prefix
                if self.target_vocab.contains(&mark.to_string()) {
                    parts.insert(0, mark.to_string());
                }
                return Some(parts);
            }
        }
        // rule 5: strip one strippable diacritic, recurse (offglide
        // breve first — it is the common case)
        if let Some(pos) = seg.chars().position(|c| STRIPPABLE_DIACRITICS.contains(&c)) {
            let stripped: String = seg
                .chars()
                .enumerate()
                .filter(|(i, _)| *i != pos)
                .map(|(_, c)| c)
                .collect();
            if let Some(parts) = self.resolve_segment(&stripped) {
                return Some(parts);
            }
        }
        // rule 6: NFD — precomposed letters to base + combining marks;
        // drop the combining marks and retry (ã→a, ä→a, ü→u, õ→o)
        let nfd: String = seg.nfd().filter(|c| !is_combining_mark(*c)).collect();
        if nfd != seg {
            if let Some(parts) = self.resolve_segment(&nfd) {
                return Some(parts);
            }
        }
        // rule 8: char split — every character must be a token
        if chars.len() > 1
            && chars
                .iter()
                .all(|c| self.target_vocab.contains(&c.to_string()))
        {
            return Some(chars.iter().map(std::string::ToString::to_string).collect());
        }
        // rule 9 (trailing): drop a trailing tone digit / aspiration
        // ʰ the vocabulary does not carry and re-resolve the base —
        // only reached when char-split failed, and guarded on the
        // digit/ʰ being uncarried, so voices carrying it keep it via
        // identity/char-split above
        if chars.len() > 1
            && chars.last().is_some_and(|c| {
                (c.is_ascii_digit() || *c == '\u{02B0}' || *c == '\u{0294}')
                    && !self.target_vocab.contains(&c.to_string())
            })
        {
            let base: String = chars[..chars.len() - 1].iter().collect();
            if let Some(parts) = self.resolve_segment(&base) {
                return Some(parts);
            }
        }
        None
    }
}

/// Split a symbol at its tie bars into segments (`p͡f` → `p`, `f`).
fn tie_segments(sym: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in sym.chars() {
        if TIE_BARS.contains(&c) {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Locally available conversion assets for one model.
#[derive(Debug, Default, Clone)]
pub struct LexiconAssets {
    /// gruut source lexicon (`word\tph ph ph` per line).
    pub gruut_lexicon: Option<PathBuf>,
    /// aligned P2P pairs TSV (`gruut|ph\ttgt ph` per line).
    pub pairs: Option<PathBuf>,
}

/// The five uppercase diphthong symbols that distinguish the misaki
/// phoneme convention (kokoro-en, kitten) from espeak IPA (piper,
/// matcha-en) in a model's `tokens.txt`.
const MISAKI_SIGNATURE: [&str; 5] = ["A", "I", "O", "W", "Y"];

/// Detect the model's phoneme convention from its vocabulary: the
/// misaki convention uses the five uppercase diphthongs as standalone
/// symbols; their absence means espeak IPA.
fn detect_convention(vocab: &HashSet<String>) -> crate::sherpa_convention::Convention {
    use crate::sherpa_convention::Convention;
    if MISAKI_SIGNATURE.iter().all(|s| vocab.contains(*s)) {
        Convention::Misaki
    } else {
        Convention::Espeak
    }
}

/// An explicitly-set env var whose path doesn't exist — worth a
/// warning, or the silent fallthrough costs an afternoon of debugging.
fn env_path_or_warn(var: &str) -> Option<PathBuf> {
    let val = std::env::var_os(var)?;
    let p = PathBuf::from(&val);
    if p.exists() {
        Some(p)
    } else {
        eprintln!(
            "sherpa: {var} is set but {} does not exist — ignoring",
            p.display()
        );
        None
    }
}

/// voicegarden lexicon cache layouts that can hold the gruut English
/// lexicon, in preference order:
/// - `eng-US/` — the expanded v2 layout (what the local machine and
///   the CI download use)
/// - `en/` — the `lexicons.json` client layout (`fetch("en")`)
/// - `expanded/eng-US/` — the `expanded.json` client layout
const GRUUT_CACHE_LAYOUTS: [&str; 3] = ["eng-US", "en", "expanded/eng-US"];

/// Locate the cached gruut English lexicon across the known cache
/// layouts (see [`GRUUT_CACHE_LAYOUTS`]).
fn cached_gruut_lexicon() -> Option<PathBuf> {
    let cache = voicegarden_cache_dir()?;
    GRUUT_CACHE_LAYOUTS
        .iter()
        .map(|sub| cache.join(sub).join("lexicon.txt"))
        .find(|p| p.exists())
}

/// Discover conversion assets for an orphaned model: the `SHERPA_*` env
/// vars first, then conventional locations (pairs beside the model or
/// the gruut lexicon; the voicegarden lexicon cache).
#[must_use]
pub fn discover_lexicon_assets(model_dir: &Path, pairs_name: &str) -> LexiconAssets {
    let gruut = env_path_or_warn("SHERPA_GRUUT_LEXICON").or_else(cached_gruut_lexicon);

    let pairs = env_path_or_warn("SHERPA_P2P_PAIRS").or_else(|| {
        let in_model = model_dir.join(pairs_name);
        if in_model.exists() {
            return Some(in_model);
        }
        // beside whichever gruut lexicon was found, then any other
        // cache layout (the voicegarden release ships the pairs inside
        // every English bundle)
        let beside = gruut
            .as_ref()
            .and_then(|g| g.parent())
            .map(|d| d.join(pairs_name));
        if let Some(p) = beside.filter(|p| p.exists()) {
            return Some(p);
        }
        let cache = voicegarden_cache_dir()?;
        GRUUT_CACHE_LAYOUTS
            .iter()
            .map(|sub| cache.join(sub).join(pairs_name))
            .find(|p| p.exists())
    });

    LexiconAssets {
        gruut_lexicon: gruut,
        pairs,
    }
}

/// Discover conversion assets for an orphaned model, detecting the
/// convention from the model's own `tokens.txt` (uppercase diphthongs
/// `A I O W Y` ⇒ misaki pairs, else espeak pairs).
///
/// Cheap enough for per-load calls, but prefer calling it only after
/// [`ensure_generated_lexicon`]'s "already has a lexicon" check — see
/// the engine integration.
#[must_use]
pub fn discover_model_assets(model_dir: &Path) -> LexiconAssets {
    let pairs_name = detect_pairs_name(model_dir);
    discover_lexicon_assets(model_dir, &pairs_name)
}

/// Pairs filename for the model's phoneme convention (`p2p-misaki.tsv`
/// when the model vocabulary has the five uppercase misaki diphthongs,
/// else `p2p-espeak.tsv`).
#[must_use]
pub fn detect_pairs_name(model_dir: &Path) -> String {
    let convention = read_tokens_txt(&model_dir.join("tokens.txt")).map_or(
        // no tokens.txt / unreadable: misaki pairs are the ones
        // that exist today, so that's the useful default
        crate::sherpa_convention::Convention::Misaki,
        |vocab| detect_convention(&vocab),
    );
    match convention {
        crate::sherpa_convention::Convention::Misaki => "p2p-misaki.tsv".to_owned(),
        crate::sherpa_convention::Convention::Espeak => "p2p-espeak.tsv".to_owned(),
    }
}

/// Is this a lexicon file name sherpa collects (`lexicon.txt`,
/// `lexicon-*.txt`)?
#[must_use]
pub fn is_lexicon_file_name(name: &str) -> bool {
    name == "lexicon.txt" || name.starts_with("lexicon-")
}

/// True when the model dir already carries at least one lexicon file.
/// Cheap (one read_dir) — safe to call before any asset discovery.
#[must_use]
pub fn has_lexicon_file(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_str().is_some_and(is_lexicon_file_name))
    })
}

/// Generate a lexicon.txt for an espeak-orphaned model when the needed
/// assets are available. No-op (returns `None`) when the model already
/// has a lexicon, has no `tokens.txt`, or the assets are incomplete.
///
/// **Callers must gate this to orphaned English model families** — the
/// engine does (see `should_auto_generate_lexicon` there). This
/// function only checks file presence, not model identity.
///
/// **Convention detection**: from the model's own `tokens.txt` — the
/// misaki convention (kokoro-en, kitten) uses the five uppercase
/// diphthong symbols `A I O W Y`; their absence means the espeak
/// convention (piper, matcha-en). An empty/unparseable vocabulary is an
/// error, not a default.
///
/// **Pairs are required** — rules alone garble ~10% of common words
/// (word-specific stress/weak-form/allophone choices; see
/// [`crate::sherpa_p2p`]).
///
/// **Atomicity**: writes a unique `lexicon.txt.<pid>.<n>.tmp` sibling
/// first and renames — a crash mid-generation can't leave a truncated
/// `lexicon.txt` that poisons every later load, and concurrent
/// generation attempts (threads share a pid) don't share a temp path.
/// An output with zero entries is deleted and reported as an error for
/// the same reason.
///
/// Generation only runs for English models; non-English gruut languages
/// can be wired the same way once their pairs exist.
///
/// # Errors
/// Returns an error when assets were found but generation failed (I/O,
/// an unreadable vocabulary, or zero convertible entries); `Ok(None)`
/// means "nothing to do".
pub fn ensure_generated_lexicon(
    model_dir: &Path,
    assets: &LexiconAssets,
) -> Result<Option<crate::sherpa_convention::LexiconGenStats>, LexiconGenError> {
    // per-call counter for unique temp names — two threads in one
    // process share a pid, so the pid alone isn't enough
    static GEN_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    // already has a lexicon (lexicon.txt or lexicon-*.txt)? done.
    if has_lexicon_file(model_dir) {
        return Ok(None);
    }
    let tokens_path = model_dir.join("tokens.txt");
    if !tokens_path.exists() {
        return Ok(None);
    }
    // both assets required (see module docs)
    let (Some(gruut), Some(pairs)) = (&assets.gruut_lexicon, &assets.pairs) else {
        return Ok(None);
    };

    // detect the convention from the model's own vocabulary
    let vocab = read_tokens_txt(&tokens_path)?;
    if vocab.is_empty() {
        return Err(LexiconGenError(format!(
            "{} parsed to an empty vocabulary — refusing to generate a lexicon",
            tokens_path.display()
        )));
    }
    let convention = detect_convention(&vocab);

    let table = crate::sherpa_p2p::P2pTable::from_tsv(pairs)?;
    if table.is_empty() {
        // an empty table would silently downgrade generation to
        // rules-only, which garbles ~10% of common words — the exact
        // failure the pairs requirement exists to prevent
        return Err(LexiconGenError(format!(
            "pairs table {} is empty — refusing rules-only generation",
            pairs.display()
        )));
    }

    // atomic: write to a temp sibling, rename on success. The
    // pid+counter suffix keeps concurrent generation attempts from
    // interleaving writes to a shared temp path; the rename stays
    // same-directory, i.e. atomic.
    let n = GEN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = model_dir.join(format!("lexicon.txt.{}.{}.tmp", std::process::id(), n));
    let stats = crate::sherpa_convention::convert_lexicon_file(
        gruut,
        &tokens_path,
        convention,
        Some(&table),
        &tmp,
    );
    match stats {
        Ok(stats) if stats.written > 0 => {
            std::fs::rename(&tmp, model_dir.join("lexicon.txt")).map_err(|e| {
                LexiconGenError(format!("renaming into {}: {e}", model_dir.display()))
            })?;
            Ok(Some(stats))
        }
        Ok(stats) => {
            // zero entries: a wrong-language gruut lexicon or an
            // incompatible vocabulary — an empty lexicon.txt would
            // change engine behaviour forever (the "has lexicon" check
            // would pass on every later load). Remove and report.
            let _ = std::fs::remove_file(&tmp);
            Err(LexiconGenError(format!(
                "generation produced 0 entries (skipped {}) — wrong gruut lexicon or \
                 incompatible vocabulary? no lexicon written",
                stats.skipped
            )))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The voicegarden lexicon cache root, resolved ONCE and used by
/// every wrapper path (#123): `VOICEGARDEN_LEXICON_DIR`, then `HOME`,
/// then `USERPROFILE` (Windows — where `HOME` is typically unset).
///
/// The crate's `default_cache_dir()` checks `HOME` only; on Windows
/// that falls through to a **CWD-relative** `.voicegarden-lexicons`,
/// so installs provisioned the bundle beside whatever directory the
/// app happened to run from while the auto-lexicon (kitten/kokoro/
/// matcha) looked in `%USERPROFILE%\.voicegarden\lexicons` —
/// "no lexicon available" at engine creation on a fresh machine,
/// exactly the split the Windows team hit. The crate accepts an
/// explicit cache dir on every API we use, so the wrapper never
/// needs its default.
pub(crate) fn lexicon_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("VOICEGARDEN_LEXICON_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match home {
        Some(h) => {
            // iOS data-container roots reject direct child creation on
            // device (the simulator permissively allows it —
            // Dasher-Apple saw exactly that split: same code,
            // provisioning "creating …/.voicegarden/lexicons" fails on
            // hardware and passes in the sim), so the dot-directory
            // default is uncreatable there. Library/Caches is the
            // idiomatic, guaranteed-writable spot; under storage
            // pressure the system clears it and the bundle re-fetches
            // (checksums intact).
            #[cfg(target_os = "ios")]
            let dir = PathBuf::from(h)
                .join("Library")
                .join("Caches")
                .join("voicegarden-lexicons");
            #[cfg(not(target_os = "ios"))]
            let dir = PathBuf::from(h).join(".voicegarden").join("lexicons");
            dir
        }
        None => PathBuf::from(".voicegarden-lexicons"),
    }
}

/// voicegarden lexicon cache root (`~/.voicegarden/lexicons` by
/// default; `VOICEGARDEN_LEXICON_DIR` overrides, mirroring the crate),
/// when it exists.
fn voicegarden_cache_dir() -> Option<PathBuf> {
    // one canonical resolution (#123) so provisioning and discovery
    // can never disagree (the split-cache bug the Windows team hit)
    let dir = lexicon_cache_dir();
    dir.exists().then_some(dir)
}

/// Bundle lexicon locations for one bundle key, in preference order:
/// the flat layout (`<key>/` — crate 0.3.0 caches BOTH archives flat)
/// and the newer `expanded/<key>/` layout. The bundle's `lexicon.txt`
/// is the plain-text form of the dictionary (word<TAB>phones).
fn bundle_lexicon_candidates(cache: &Path, key: &str) -> Vec<PathBuf> {
    vec![
        cache.join(key).join("lexicon.txt"),
        cache.join("expanded").join(key).join("lexicon.txt"),
    ]
}

/// Locate the cached bundle lexicon for a bundle key: the
/// `SHERPA_BUNDLE_LEXICON` env override first (warn when it points
/// nowhere), then the voicegarden cache layouts.
fn discover_bundle_lexicon(key: &str) -> Option<PathBuf> {
    if let Some(p) = env_path_or_warn("SHERPA_BUNDLE_LEXICON") {
        return Some(p);
    }
    let cache = voicegarden_cache_dir()?;
    bundle_lexicon_candidates(&cache, key)
        .into_iter()
        .find(|p| p.exists())
}

/// Outcome of a compat-lexicon generation: stats plus where the file
/// landed (the model dir, or the fallback dir when the model dir is not
/// writable — the config must point there explicitly).
#[derive(Debug)]
pub struct CompatLexiconResult {
    /// entries written by the converter (0 when an existing lexicon was
    /// reused — see [`CompatLexiconResult::reused`])
    pub written: usize,
    /// entries skipped (unmappable symbols)
    pub skipped: usize,
    /// final lexicon.txt location
    pub path: PathBuf,
    /// true when a lexicon already existed at the target and the full
    /// conversion was skipped. The engine re-runs this on every
    /// `synthesize` until the model dir has its own lexicon, so a
    /// read-only model dir (iOS bundles) must NOT re-convert 277k
    /// entries per utterance — the fallback-dir lexicon is reused and
    /// its path returned cheaply (the config needs it every call: it
    /// sits outside the model dir and is not auto-discovered).
    pub reused: bool,
}

/// Generate a sherpa `lexicon.txt` for a non-English model from its
/// language bundle (the `lexiconCompat: true` option, plan Phase 2).
/// Resolves the bundle via `discover_bundle_lexicon` (private) and
/// delegates to [`ensure_compat_lexicon_from`]. Purely local: the
/// bundle must already
/// be cached (fetched by provisioning, Phase 3) — no download happens
/// here. See [`ensure_compat_lexicon_from`] for the write-target and
/// atomicity contract.
///
/// # Errors
/// See [`ensure_compat_lexicon_from`].
pub fn ensure_compat_lexicon(
    model_dir: &Path,
    bundle_key: &str,
    fallback_root: &Path,
    model_id: &str,
) -> Result<Option<CompatLexiconResult>, LexiconGenError> {
    let Some(bundle_lexicon) = discover_bundle_lexicon(bundle_key) else {
        // silent here: the ENGINE logs this once (an opted-in user gets
        // one clear line, not one per utterance — it never self-heals)
        return Ok(None);
    };
    ensure_compat_lexicon_from(model_dir, &bundle_lexicon, fallback_root, model_id)
}

/// [`ensure_compat_lexicon`] with an explicit bundle lexicon path (the
/// cache-layout resolution is the only difference — tests inject paths
/// directly instead of racing on env vars).
///
/// No-op (`Ok(None)`) when the model already has a lexicon or has no
/// `tokens.txt`. Write target: the model dir when writable; otherwise
/// `<fallback_root>/lexicons-gen/<model_id>/lexicon.txt` — the caller
/// must add a returned outside path to the model config (it is not
/// discovered automatically). Atomic like the English path: temp
/// sibling + rename; a zero-entry output is deleted and reported.
///
/// # Errors
/// Assets-found-but-conversion-failed (I/O, empty vocabulary, or zero
/// convertible entries).
pub fn ensure_compat_lexicon_from(
    model_dir: &Path,
    bundle_lexicon: &Path,
    fallback_root: &Path,
    model_id: &str,
) -> Result<Option<CompatLexiconResult>, LexiconGenError> {
    // per-call counter for unique temp names — see ensure_generated_lexicon
    static COMPAT_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    if has_lexicon_file(model_dir) {
        return Ok(None);
    }
    let tokens_path = model_dir.join("tokens.txt");
    if !tokens_path.exists() {
        return Ok(None);
    }

    // write into the model dir when possible, else the fallback dir
    // (a lexicon outside the model dir must be passed to the config
    // explicitly — it is not discovered automatically)
    let probe = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .truncate(false)
        .open(model_dir.join(".lexicon-write-probe"));
    let target_dir = if probe.is_ok() {
        let _ = std::fs::remove_file(model_dir.join(".lexicon-write-probe"));
        model_dir.to_path_buf()
    } else {
        let dir = fallback_root.join("lexicons-gen").join(model_id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| LexiconGenError(format!("creating {}: {e}", dir.display())))?;
        dir
    };

    // the engine calls this on EVERY synthesize until the model dir has
    // its own lexicon: a read-only model dir lands here repeatedly, and
    // must reuse the fallback-dir lexicon instead of re-converting the
    // whole bundle per utterance (checked before the vocabulary parse —
    // the reuse path should cost one stat, nothing else)
    let existing = target_dir.join("lexicon.txt");
    if existing.is_file() {
        return Ok(Some(CompatLexiconResult {
            written: 0,
            skipped: 0,
            path: existing,
            reused: true,
        }));
    }

    let mut map = VocabPhonemeMap::for_language(&tokens_path)?;

    let n = COMPAT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = target_dir.join(format!("lexicon.txt.{}.{}.tmp", std::process::id(), n));
    let stats = generate_lexicon_txt(bundle_lexicon, &mut map, &tmp);
    match stats {
        Ok((written, skipped)) if written > 0 => {
            let final_path = target_dir.join("lexicon.txt");
            std::fs::rename(&tmp, &final_path).map_err(|e| {
                LexiconGenError(format!("renaming into {}: {e}", target_dir.display()))
            })?;
            Ok(Some(CompatLexiconResult {
                written,
                skipped,
                path: final_path,
                reused: false,
            }))
        }
        Ok((_written, skipped)) => {
            let _ = std::fs::remove_file(&tmp);
            Err(LexiconGenError(format!(
                "conversion produced 0 entries (skipped {skipped}) — bundle {} against {} \
                 has no convertible words; no lexicon written",
                bundle_lexicon.display(),
                tokens_path.display()
            )))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn read_tokens_txt(path: &Path) -> Result<HashSet<String>, LexiconGenError> {
    let file = std::fs::File::open(path)
        .map_err(|e| LexiconGenError(format!("reading {}: {e}", path.display())))?;
    let reader = std::io::BufReader::new(file);
    let mut vocab = HashSet::new();
    for line in reader.lines() {
        let line = line.map_err(|e| LexiconGenError(format!("reading {}: {e}", path.display())))?;
        // the format is "symbol<SPACE or TAB>id"; the symbol may itself
        // contain anything except the separator
        let sym = line
            .rsplit_once(' ')
            .or_else(|| line.rsplit_once('\t'))
            .map(|(s, _)| s);
        if let Some(sym) = sym {
            vocab.insert(sym.to_string());
        }
    }
    Ok(vocab)
}

/// A symbol mapper: one source phone symbol → a sequence of
/// target-vocabulary tokens. `None` = unmappable (skip the word);
/// empty = resolves to nothing (e.g. a stress mark the vocabulary does
/// not carry). Implemented by the English tables ([`PhonemeMap`]) and
/// the vocabulary-driven ladder ([`VocabPhonemeMap`]).
pub trait SymbolMapper {
    /// Map one phone symbol; see the trait docs for the contract.
    fn map_symbol(&mut self, sym: &str) -> Option<Vec<String>>;
}

impl SymbolMapper for PhonemeMap {
    fn map_symbol(&mut self, sym: &str) -> Option<Vec<String>> {
        self.map_phonemes(&[sym])
    }
}

impl SymbolMapper for VocabPhonemeMap {
    fn map_symbol(&mut self, sym: &str) -> Option<Vec<String>> {
        VocabPhonemeMap::map_symbol(self, sym)
    }
}

/// Convert a gruut lexicon file (`word ph1 ph2 ph3...` per line) into a
/// sherpa-onnx lexicon.txt, mapping phonemes through `map`.
///
/// Words with unmappable phonemes are skipped (sherpa's lexicon front-end
/// falls back to character-splitting for OOV words at runtime).
/// Returns (entries_written, entries_skipped).
///
/// # Errors
/// Returns an error if either file is unreadable or the output cannot be
/// written.
pub fn generate_lexicon_txt<M: SymbolMapper>(
    gruut_lexicon_path: &Path,
    map: &mut M,
    output_path: &Path,
) -> Result<(usize, usize), LexiconGenError> {
    let input = std::fs::File::open(gruut_lexicon_path)
        .map_err(|e| LexiconGenError(format!("reading {}: {e}", gruut_lexicon_path.display())))?;
    let mut reader = std::io::BufReader::new(input);

    let output = std::fs::File::create(output_path)
        .map_err(|e| LexiconGenError(format!("creating {}: {e}", output_path.display())))?;
    let mut writer = std::io::BufWriter::new(output);

    let mut written = 0usize;
    let mut skipped = 0usize;

    // read_line loop (not `lines().map_while(Result::ok)`): a mid-file
    // I/O or UTF-8 error must abort — same rule as convert_lexicon_file
    let mut buf = String::new();
    loop {
        buf.clear();
        if reader.read_line(&mut buf).map_err(|e| {
            LexiconGenError(format!("reading {}: {e}", gruut_lexicon_path.display()))
        })? == 0
        {
            break;
        }
        let line = buf.trim_end();
        let mut parts = line.split_whitespace();
        let Some(word) = parts.next() else { continue };
        let gruut_phones: Vec<&str> = parts.collect();
        if gruut_phones.is_empty() {
            continue;
        }
        let mut mapped: Vec<String> = Vec::with_capacity(gruut_phones.len() + 2);
        let mut ok = true;
        for sym in &gruut_phones {
            if let Some(parts) = map.map_symbol(sym) {
                mapped.extend(parts);
            } else {
                ok = false;
                break;
            }
        }
        if ok && !mapped.is_empty() {
            writeln!(writer, "{word}||{}", mapped.join(" "))
                .map_err(|e| LexiconGenError(format!("writing: {e}")))?;
            written += 1;
        } else {
            skipped += 1;
        }
    }

    writer
        .flush()
        .map_err(|e| LexiconGenError(format!("flushing: {e}")))?;
    Ok((written, skipped))
}

/// One ASCII digit run found by [`map_digit_runs`]: the parsed
/// parts plus the nearest alphabetic neighbours on each side (for
/// script-context classification on bilingual models, #232).
pub(crate) struct DigitRun {
    int_digits: String,
    frac_digits: Option<String>,
    negative: bool,
    percent: bool,
    prev_alpha: Option<char>,
    next_alpha: Option<char>,
}

/// Map every ASCII digit run in `text` through `f`; `None` from
/// the closure keeps the original run verbatim. Runs cover
/// comma-grouped integers, one decimal point, a leading `-` under
/// the guards in the scanner, and a trailing `%`.
pub(crate) fn map_digit_runs<F: FnMut(&DigitRun) -> Option<String>>(
    text: &str,
    mut f: F,
) -> String {
    if !text.bytes().any(|b| b.is_ascii_digit()) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // ASCII-only prev check: CJK chars are `is_alphanumeric`
        // (Lo) in Rust, and `溫度-3度` is natural CJK typing — the
        // guard only needs to stop `3-5`/`a-3` ranges/words.
        let negative = chars[i] == '-'
            && i + 1 < chars.len()
            && chars[i + 1].is_ascii_digit()
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric());
        if chars[i].is_ascii_digit() || negative {
            if negative {
                i += 1;
            }
            let start = i;
            let mut int_digits = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || (chars[i] == ',' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()))
            {
                if chars[i].is_ascii_digit() {
                    int_digits.push(chars[i]);
                }
                i += 1;
            }
            let mut frac_digits: Option<String> = None;
            if i < chars.len()
                && chars[i] == '.'
                && i + 1 < chars.len()
                && chars[i + 1].is_ascii_digit()
            {
                i += 1;
                let mut frac = String::new();
                while i < chars.len() && chars[i].is_ascii_digit() {
                    frac.push(chars[i]);
                    i += 1;
                }
                frac_digits = Some(frac);
            }
            // Nearest alphabetic neighbours, bounded at sentence
            // terminators (a previous sentence's script must not
            // classify this run).
            let is_terminator = |c: char| {
                matches!(
                    c,
                    '.' | '!' | '?' | ';' | ':' | '\n' | '。' | '！' | '？' | '；' | '：'
                )
            };
            let prev_alpha = chars[..start]
                .iter()
                .rev()
                .find_map(|c| {
                    if is_terminator(*c) {
                        Some(None)
                    } else if c.is_alphabetic() {
                        Some(Some(*c))
                    } else {
                        None
                    }
                })
                .flatten();
            let next_alpha = chars[i..]
                .iter()
                .find_map(|c| {
                    if is_terminator(*c) {
                        Some(None)
                    } else if c.is_alphabetic() {
                        Some(Some(*c))
                    } else {
                        None
                    }
                })
                .flatten();
            let percent = i < chars.len() && chars[i] == '%';
            if percent {
                i += 1;
            }
            let run = DigitRun {
                int_digits,
                frac_digits,
                negative,
                percent,
                prev_alpha,
                next_alpha,
            };
            if let Some(spoken) = f(&run) {
                out.push_str(&spoken);
            } else {
                // Unmapped: hand sherpa the original run verbatim
                // (OOV-drop, as before).
                let from = if negative { start - 1 } else { start };
                out.extend(&chars[from..i]);
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Expand ASCII digit runs in `text` to written Chinese numerals
/// (三, 十二, 二十五, …) for the CJK text path (#228). Integers,
/// comma-grouped integers, decimals (`3.14` → `三點一四`),
/// negatives (`負三`), and percents (`50%` → `百分之五十`) are
/// handled; runs beyond 垓 scale are left untouched (they OOV-drop
/// as before rather than misread). Non-digit text passes through.
pub(crate) fn expand_cjk_number_runs(text: &str) -> String {
    map_digit_runs(text, |run| {
        cjk_number(
            &run.int_digits,
            run.frac_digits.as_deref(),
            run.negative,
            run.percent,
        )
    })
}

pub(crate) fn is_cjk_char(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

/// Mixed-script figure expansion for bilingual zh_en voices
/// (#232): each digit run expands in the script of its context —
/// nearest alphabetic neighbours (bounded at sentence
/// terminators); CJK on either side reads the run as Chinese
/// (measure words make it Chinese), otherwise the English
/// normalizer speaks it. Without `sherpa-g2p` there is no English
/// normalizer, so Latin-context runs pass through (CJK-context
/// runs still expand — `cjk_number` is feature-free).
pub(crate) fn expand_bilingual_zh_en_runs(text: &str) -> String {
    #[cfg(feature = "sherpa-g2p")]
    let norm = crate::sherpa_g2p::normalizer_for("en");
    map_digit_runs(text, |run| {
        let cjk_context = [run.prev_alpha, run.next_alpha]
            .into_iter()
            .flatten()
            .any(is_cjk_char);
        if cjk_context {
            // Feature-free: CJK-context runs expand even in
            // sherpa-g2p-off builds (like the monolingual path).
            return cjk_number(
                &run.int_digits,
                run.frac_digits.as_deref(),
                run.negative,
                run.percent,
            );
        }
        #[cfg(feature = "sherpa-g2p")]
        {
            // The English normalizer rejects '-' (unsigned digits
            // only): normalize the magnitude, say "minus" ourselves.
            let mut src = run.int_digits.clone();
            if let Some(frac) = &run.frac_digits {
                src.push('.');
                src.push_str(frac);
            }
            norm.normalize_numeric(&src).map(|words| {
                let mut out = if run.negative {
                    format!("minus {words}")
                } else {
                    words
                };
                if run.percent {
                    out.push_str(" percent");
                }
                out
            })
        }
        #[cfg(not(feature = "sherpa-g2p"))]
        {
            None
        }
    })
}

/// One integer/decimal/percent/negative run → written form.
pub(crate) fn cjk_number(
    int_digits: &str,
    frac_digits: Option<&str>,
    negative: bool,
    percent: bool,
) -> Option<String> {
    let mut body = cjk_integer(int_digits)?;
    if let Some(frac) = frac_digits {
        body.push('點');
        for d in frac.chars() {
            body.push(digit_char(d));
        }
    }
    let mut out = String::new();
    if negative {
        out.push('負');
    }
    if percent {
        out.push_str("百分之");
    }
    out.push_str(&body);
    Some(out)
}

/// Integer digits (ASCII, commas already stripped) → written
/// Chinese numeral, `None` past the 垓 section. Section-zeros
/// compress to a single 零; a zero section between nonzero
/// sections also yields one 零 (`一萬零五`).
pub(crate) fn cjk_integer(digits: &str) -> Option<String> {
    const SMALL: [char; 4] = ['千', '百', '十', '\0'];
    const SECTION: [char; 6] = ['\0', '萬', '億', '兆', '京', '垓'];
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some("零".to_string());
    }
    let groups: Vec<&str> = digits
        .as_bytes()
        .rchunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect();
    if groups.len() > SECTION.len() {
        return None;
    }
    let mut out = String::new();
    let mut pending_zero = false;
    for (from_right, group) in groups.iter().enumerate().rev() {
        let value: u32 = group.parse().unwrap_or(0);
        if value == 0 {
            if !out.is_empty() {
                pending_zero = true;
            }
            continue;
        }
        let padded = format!("{value:04}");
        // 零 separator before a lower section when a whole zero
        // section was skipped, or this section's thousands digit
        // is zero (一萬零五, 一萬零一百零五).
        if pending_zero || (!out.is_empty() && padded.starts_with('0')) {
            out.push('零');
        }
        pending_zero = false;
        let mut section_zero = false;
        let mut section_started = false;
        for (pos, d) in padded.chars().enumerate() {
            if d == '0' {
                if section_started && !section_zero && pos != 3 {
                    // interior zero (after a nonzero digit, not
                    // before the last digit of the section)
                    section_zero = true;
                }
                continue;
            }
            if section_zero {
                out.push('零');
                section_zero = false;
            }
            section_started = true;
            out.push(digit_char(d));
            if SMALL[pos] != '\0' {
                out.push(SMALL[pos]);
            }
        }
        if SECTION[from_right] != '\0' {
            out.push(SECTION[from_right]);
        }
    }
    // Leading 一十 canonicalizes to 十 (十, 十一, 十萬 — but
    // 一百一十 keeps its 一): drop a single leading 一.
    if let Some(rest) = out.strip_prefix("一十") {
        out = format!("十{rest}");
    }
    Some(out)
}

pub(crate) fn digit_char(d: char) -> char {
    match d {
        '0' => '零',
        '1' => '一',
        '2' => '二',
        '3' => '三',
        '4' => '四',
        '5' => '五',
        '6' => '六',
        '7' => '七',
        '8' => '八',
        _ => '九',
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    /// Write a tokens.txt with `vocab` into its OWN temp dir (tests that
    /// share a fixed path race each other and flake by execution order).
    fn write_test_tokens(vocab: &[&str]) -> std::path::PathBuf {
        let dir = tempfile::tempdir().unwrap().keep();
        let p = dir.join("tokens.txt");
        let mut s = String::new();
        for (i, sym) in vocab.iter().enumerate() {
            writeln!(s, "{sym} {i}").expect("in-memory write");
        }
        std::fs::write(&p, s).unwrap();
        p
    }

    fn english_vocab() -> Vec<&'static str> {
        let mut v: Vec<&str> = GRUUT_EN_IDENTITY.to_vec();
        // decomposition components
        for (_, a, b) in GRUUT_EN_DECOMP {
            v.push(a);
            v.push(b);
        }
        v.push(STRESS_PRIMARY);
        v.push(STRESS_SECONDARY);
        // punctuation / pad / bos / eos
        v.extend_from_slice(&[
            "_", "^", "$", "!", "'", "(", ")", ",", "-", ".", ":", ";", "?", " ",
        ]);
        v
    }

    #[test]
    fn identity_symbols_map_to_themselves() {
        let tokens = write_test_tokens(&english_vocab());
        let map = PhonemeMap::for_english(&tokens).unwrap();
        assert_eq!(map.source_symbol_count(), 40 + 14); // 40 base + 14 stressed variants
        let out = map.map_phonemes(&["h", "ɛ", "l", "oʊ"]).unwrap();
        assert_eq!(out, vec!["h", "ɛ", "l", "o", "ʊ"]);
    }

    #[test]
    fn diphthongs_decompose() {
        let tokens = write_test_tokens(&english_vocab());
        let map = PhonemeMap::for_english(&tokens).unwrap();
        // "my" → gruut: m aɪ → mapped: m a ɪ
        let out = map.map_phonemes(&["m", "aɪ"]).unwrap();
        assert_eq!(out, vec!["m", "a", "ɪ"]);
        // "choice" → gruut: t͡ʃ ɔɪ → mapped: t ʃ ɔ ɪ
        let out = map.map_phonemes(&["t͡ʃ", "ɔɪ"]).unwrap();
        assert_eq!(out, vec!["t", "ʃ", "ɔ", "ɪ"]);
    }

    #[test]
    fn stressed_variants_split_into_stress_plus_parts() {
        let tokens = write_test_tokens(&english_vocab());
        let map = PhonemeMap::for_english(&tokens).unwrap();
        // gruut "ˈaɪ" → "ˈ a ɪ"
        let out = map.map_phonemes(&["ˈaɪ"]).unwrap();
        assert_eq!(out, vec!["ˈ", "a", "ɪ"]);
        let out = map.map_phonemes(&["ˌeɪ"]).unwrap();
        assert_eq!(out, vec!["ˌ", "e", "ɪ"]);
    }

    #[test]
    fn unmappable_symbol_returns_none() {
        let tokens = write_test_tokens(&english_vocab());
        let map = PhonemeMap::for_english(&tokens).unwrap();
        // a symbol not in the mapping and not in the vocab
        // (combining vertical line below U+0335 — deliberately non-NFC)
        assert!(map.map_phonemes(&["x\u{0335}"]).is_none());
    }

    #[test]
    fn non_ipa_vocabulary_rejected() {
        // a vocabulary missing IPA symbols → clear error
        let tokens = write_test_tokens(&["a", "b", "c", "_", "^"]);
        let err = PhonemeMap::for_english(&tokens).unwrap_err();
        assert!(err.0.contains("identity symbols"));
    }

    #[test]
    fn lexicon_generation_round_trip() {
        let tokens = write_test_tokens(&english_vocab());
        let mut map = PhonemeMap::for_english(&tokens).unwrap();

        let dir = tokens.parent().unwrap();
        let gruut = dir.join("test_gruut.txt");
        std::fs::write(&gruut, "hello h ə l oʊ\nsky s k aɪ\nxyz ɑ b ϥ\n").unwrap();

        let out = dir.join("test_lexicon.txt");
        let (written, skipped) = generate_lexicon_txt(&gruut, &mut map, &out).unwrap();
        assert_eq!(written, 2);
        assert_eq!(skipped, 1);

        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("hello||h ə l o ʊ"));
        assert!(content.contains("sky||s k a ɪ"));
        assert!(!content.contains("xyz"));
    }

    // ── ensure_generated_lexicon (engine auto-generation) ──

    /// Build a fake orphaned-model dir: tokens.txt + no lexicon.
    fn orphan_model_dir(vocab: &[&str]) -> std::path::PathBuf {
        let dir = tempfile::tempdir().unwrap().keep();
        let mut s = String::new();
        for (i, sym) in vocab.iter().enumerate() {
            writeln!(s, "{sym} {i}").expect("in-memory write");
        }
        std::fs::write(dir.join("tokens.txt"), s).unwrap();
        dir
    }

    /// Full misaki-ish vocabulary + gruut + pairs in one temp tree.
    fn assets_tree() -> std::path::PathBuf {
        let dir = tempfile::tempdir().unwrap().keep();
        let gruut_dir = dir.join("eng-US");
        std::fs::create_dir_all(&gruut_dir).unwrap();
        std::fs::write(gruut_dir.join("lexicon.txt"), "the ð ə\nday d ˈeɪ\n").unwrap();
        std::fs::write(gruut_dir.join("p2p-misaki.tsv"), "ð|ə\tð i\n").unwrap();
        dir
    }

    fn assets_for(tree: &std::path::Path) -> LexiconAssets {
        LexiconAssets {
            gruut_lexicon: Some(tree.join("eng-US").join("lexicon.txt")),
            pairs: Some(tree.join("eng-US").join("p2p-misaki.tsv")),
        }
    }

    #[test]
    fn ensure_generates_when_assets_present() {
        let assets = assets_for(&assets_tree());
        // misaki vocab (uppercase diphthongs)
        let model = orphan_model_dir(&["ð", "ə", "i", "d", "ˈ", "A", "I", "O", "W", "Y", "ʧ", "ʤ"]);

        let stats = ensure_generated_lexicon(&model, &assets)
            .unwrap()
            .expect("should generate");
        assert_eq!((stats.written, stats.skipped, stats.via_table), (2, 0, 1)); // "the" table, "day" rules
        assert_eq!(stats.rules(), 1);
        let content = std::fs::read_to_string(model.join("lexicon.txt")).unwrap();
        assert!(content.contains("the||ð i"));
        assert!(content.contains("day||d ˈ A"));
        assert!(!model.join("lexicon.txt.tmp").exists());
        // pid-suffixed temp variant also cleaned up
        assert!(
            !std::fs::read_dir(&model)
                .unwrap()
                .filter_map(Result::ok)
                .any(|e| e.file_name().to_string_lossy().ends_with(".tmp")),
            "a .tmp file survived generation"
        );
    }

    /// Raw Piper layout (X.onnx + X.onnx.json, no tokens.txt): derive
    /// the token table from phoneme_id_map — sherpa-onnx's own
    /// archives generate exactly this file (ku_TR fixture shape,
    /// including the space symbol whose line is `"  3"`).
    #[test]
    fn ensure_tokens_txt_derives_from_piper_onnx_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("voice.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("voice.onnx.json"),
            r#"{"phoneme_id_map": {
                "_": [0], "^": [1], "$": [2], " ": [3], "!": [4],
                "'": [5], "(": [6], ")": [7], ",": [8], "-": [9],
                ".": [10], ":": [11], ";": [12], "?": [13], "a": [14]
            }}"#,
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("derive"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        let lines: Vec<&str> = tokens.lines().collect();
        assert_eq!(lines.len(), 15, "{tokens}");
        assert_eq!(lines[0], "_ 0");
        assert_eq!(lines[3], "  3", "space symbol line");
        assert_eq!(lines[14], "a 14");
        // Idempotent: existing file is left alone.
        assert!(!ensure_tokens_txt(dir.path()).expect("noop"));
    }

    /// Loop-review blockers: multi-char symbols (diphthongs) and
    /// whitespace symbols other than space must be SKIPPED — sherpa's
    /// Piper reader _Exit()s the host on a multi-codepoint token.
    /// Bare-int id values are accepted; multi-id lists take the first.
    #[test]
    fn ensure_tokens_txt_skips_host_killing_symbols() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("voice.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("voice.onnx.json"),
            r#"{"phoneme_id_map": {
                "_": [0], "^": [1], "$": [2], " ": [3], "!": [4],
                "'": [5], "(": [6], ")": [7], ",": [8], "-": [9],
                ".": [10], "aɪ": [11], "\n": [12], "oʊ": 13, "a": 14, "b": [15, 99]
            }}"#,
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("derive"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        let lines: Vec<&str> = tokens.lines().collect();
        // aɪ (11), "\n" (12), oʊ (13) skipped; a (bare int → 14), b (first of [15,99]).
        assert_eq!(lines.len(), 13, "{tokens}");
        assert!(lines.iter().all(|l| l.chars().count() >= 3), "{tokens}");
        assert!(tokens.contains("\na 14\n"), "{tokens}");
        assert!(tokens.contains("\nb 15\n"), "{tokens}");
        assert!(!tokens.contains("aɪ") && !tokens.contains("oʊ"), "{tokens}");
        // No blank lines (the "\n" symbol must not create one).
        assert!(
            !tokens.lines().any(|l| l.trim().is_empty() && l != "  3"),
            "{tokens}"
        );
    }

    /// An .onnx.json WITHOUT its sibling .onnx is never used: a stale
    /// config must not lock in a wrong tokens.txt.
    #[test]
    fn ensure_tokens_txt_requires_sibling_onnx() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("orphan.onnx.json"),
            r#"{"phoneme_id_map": {"a": [0], "b": [1], "c": [2], "d": [3], "e": [4],
                "f": [5], "g": [6], "h": [7], "i": [8], "j": [9], "k": [10]}}"#,
        )
        .unwrap();
        assert!(!ensure_tokens_txt(dir.path()).expect("orphan refused"));
        assert!(!dir.path().join("tokens.txt").exists());
        // With a second, properly paired config present, that one wins
        // even though the orphan sorts first.
        std::fs::write(dir.path().join("voice.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("voice.onnx.json"),
            r#"{"phoneme_id_map": {"a": [0], "b": [1], "c": [2], "d": [3], "e": [4],
                "f": [5], "g": [6], "h": [7], "i": [8], "j": [9], "z": [10]}}"#,
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("paired derives"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        assert!(tokens.contains("\nz 10\n"), "{tokens}");
    }

    /// #204: MMS vocab.json (facebook layout) beside a converted
    /// model.onnx derives tokens.txt — including sherpa's
    /// case-duplicate lines (k/K same id) — with the host-safety
    /// filter applied (multi-char piece skipped).
    #[test]
    fn ensure_tokens_txt_derives_from_mms_vocab_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("model.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("vocab.json"),
            r#"{" ": 19, "'": 1, "-": 14, "0": 23, "k": 0, "z": 2, "y": 3, "u": 4,
                "a": 26, "e": 7, "ab": 40, "\n": 41, "–": 10}"#,
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("derive"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        // case dups: k→K, z→Z, y→Y, u→U, a→A, e→E at the same ids
        for line in [
            "k 0\n", "K 0\n", "z 2\n", "Z 2\n", "a 26\n", "A 26\n", "  19\n",
        ] {
            assert!(tokens.contains(line), "missing {line:?} in:\n{tokens}");
        }
        assert!(!tokens.contains("ab"), "multi-char piece must be skipped");
        assert!(
            !tokens.lines().any(str::is_empty),
            "no blank lines:\n{tokens}"
        );
    }

    /// Cross-symbol case folds collide (σ/ς → Σ): the alt is emitted
    /// once (first by sorted-symbol order), matching sherpa's
    /// converter suppressing duplicate-uppercased symbols.
    #[test]
    fn ensure_tokens_txt_case_alt_dedup() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("model.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("vocab.json"),
            "{\"a\": 0, \"b\": 1, \"c\": 2, \"d\": 3, \"e\": 4, \"f\": 5, \"g\": 6, \
             \"h\": 7, \"i\": 8, \"j\": 9, \"σ\": 53, \"ς\": 61}",
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("derive"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        assert_eq!(tokens.matches("Σ ").count(), 1, "{tokens}");
        assert!(tokens.contains("σ 53\n"), "{tokens}");
        assert!(tokens.contains("ς 61\n"), "{tokens}");
    }

    /// tokenizer.json (model.vocab) is the third source in the chain.
    #[test]
    fn ensure_tokens_txt_derives_from_tokenizer_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("model.onnx"), b"fake").unwrap();
        std::fs::write(
            dir.path().join("tokenizer.json"),
            r#"{"model": {"type": "Unigram", "vocab": {
                "a": 0, "b": 1, "c": 2, "d": 3, "e": 4, "f": 5, "g": 6,
                "h": 7, "i": 8, "j": 9, "k": 10, "ab": 11}}}"#,
        )
        .unwrap();
        assert!(ensure_tokens_txt(dir.path()).expect("derive"));
        let tokens = std::fs::read_to_string(dir.path().join("tokens.txt")).unwrap();
        assert!(tokens.contains("k 10\n"), "{tokens}");
        assert!(tokens.contains("K 10\n"), "{tokens}");
        assert!(!tokens.contains("ab 11"), "{tokens}");
    }

    /// vocab.json without a sibling .onnx must not derive (same
    /// anti-orphan discipline as the .onnx.json source).
    #[test]
    fn ensure_tokens_txt_vocab_requires_sibling_onnx() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("vocab.json"),
            r#"{"a": 0, "b": 1, "c": 2, "d": 3, "e": 4, "f": 5, "g": 6,
                "h": 7, "i": 8, "j": 9, "k": 10}"#,
        )
        .unwrap();
        assert!(!ensure_tokens_txt(dir.path()).expect("orphan refused"));
        assert!(!dir.path().join("tokens.txt").exists());
    }

    #[test]
    fn ensure_tokens_txt_noop_cases() {
        // No .onnx.json at all → nothing derived, no file.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("voice.onnx"), b"fake").unwrap();
        assert!(!ensure_tokens_txt(dir.path()).expect("none"));
        assert!(!dir.path().join("tokens.txt").exists());
        // Implausibly small map → refused.
        std::fs::write(
            dir.path().join("voice.onnx.json"),
            r#"{"phoneme_id_map": {"a": [0], "b": [1]}}"#,
        )
        .unwrap();
        assert!(!ensure_tokens_txt(dir.path()).expect("refused"));
        assert!(!dir.path().join("tokens.txt").exists());
        // Config without phoneme_id_map → nothing.
        std::fs::write(dir.path().join("voice.onnx.json"), r#"{"audio": {}}"#).unwrap();
        assert!(!ensure_tokens_txt(dir.path()).expect("no map"));
        assert!(!dir.path().join("tokens.txt").exists());
    }

    #[test]
    fn ensure_noop_when_lexicon_exists() {
        let assets = assets_for(&assets_tree());
        let model = orphan_model_dir(&["a", "b"]);
        std::fs::write(model.join("lexicon.txt"), "existing\n").unwrap();
        assert!(ensure_generated_lexicon(&model, &assets).unwrap().is_none());
        // unchanged
        assert_eq!(
            std::fs::read_to_string(model.join("lexicon.txt")).unwrap(),
            "existing\n"
        );
    }

    #[test]
    fn ensure_noop_without_assets() {
        let model = orphan_model_dir(&["a", "b"]);
        assert!(ensure_generated_lexicon(&model, &LexiconAssets::default())
            .unwrap()
            .is_none());
        assert!(!model.join("lexicon.txt").exists());
    }

    #[test]
    fn ensure_noop_without_pairs() {
        let tree = assets_tree();
        // gruut exists but pairs don't → no generation (rules alone garble)
        let assets = LexiconAssets {
            gruut_lexicon: Some(tree.join("eng-US/lexicon.txt")),
            pairs: None,
        };
        let model = orphan_model_dir(&["ð", "ə", "i", "A", "I", "O", "W", "Y"]);
        assert!(ensure_generated_lexicon(&model, &assets).unwrap().is_none());
        assert!(!model.join("lexicon.txt").exists());
    }

    #[test]
    fn zero_entry_generation_refused_and_cleaned_up() {
        let tree = assets_tree();
        // a gruut lexicon whose words nothing can convert (vocab without
        // any matching symbols) → written == 0 must NOT leave a lexicon
        let empty_out = tree.join("eng-US/empty.txt");
        // combining-mark symbols no vocabulary contains
        std::fs::write(&empty_out, "zzz x\u{0335} y\u{0335}\n").unwrap();
        let assets = LexiconAssets {
            gruut_lexicon: Some(empty_out),
            pairs: Some(tree.join("eng-US/p2p-misaki.tsv")),
        };
        let model = orphan_model_dir(&["ð", "ə", "i", "A", "I", "O", "W", "Y"]);
        let err = ensure_generated_lexicon(&model, &assets).unwrap_err();
        assert!(err.0.contains("0 entries"), "got: {err}");
        // neither the final file nor any temp remains (the temp name
        // carries pid + counter, so sweep for the suffix)
        assert!(!model.join("lexicon.txt").exists());
        assert!(
            !std::fs::read_dir(&model)
                .unwrap()
                .filter_map(Result::ok)
                .any(|e| e.file_name().to_string_lossy().ends_with(".tmp")),
            "a .tmp file survived the refused generation"
        );
    }

    #[test]
    fn empty_vocabulary_is_an_error() {
        let assets = assets_for(&assets_tree());
        // a tokens.txt whose lines don't parse → empty vocab, not a
        // silent espeak-convention default
        let model = tempfile::tempdir().unwrap().keep();
        std::fs::write(model.join("tokens.txt"), "\n\n").unwrap();
        assert!(ensure_generated_lexicon(&model, &assets).is_err());
        assert!(!model.join("lexicon.txt").exists());
    }

    #[test]
    fn pairs_name_follows_vocabulary_convention() {
        let misaki = orphan_model_dir(&["a", "A", "I", "O", "W", "Y"]);
        let espeak = orphan_model_dir(&["a", "e", "ɪ"]);
        assert_eq!(detect_pairs_name(&misaki), "p2p-misaki.tsv");
        assert_eq!(detect_pairs_name(&espeak), "p2p-espeak.tsv");
    }

    #[test]
    fn tokens_txt_tab_separator_parsed() {
        let model = tempfile::tempdir().unwrap().keep();
        std::fs::write(model.join("tokens.txt"), "a\t0\nb\t1\n").unwrap();
        let vocab = read_tokens_txt(&model.join("tokens.txt")).unwrap();
        assert!(
            vocab.contains("a") && vocab.contains("b"),
            "vocab: {vocab:?}"
        );
    }

    // ── VocabPhonemeMap: the vocabulary-driven ladder (#82) ──

    /// A thorsten-like vocabulary: the real de_DE-thorsten-medium
    /// tokens.txt is 152 single-character IPA symbols including `ː ɡ ˈ ˌ`
    /// — and NOT ASCII `g`, `pf`, `aʊ`, or `ts` (affricates/diphthongs
    /// must decompose). This synthetic set mirrors those facts.
    fn thorsten_vocab() -> std::path::PathBuf {
        let syms = [
            "_", "^", "$", " ", "!", "?", ",", ".", "\u{02C8}",
            "\u{02CC}", // stress IS carried
            "a", "e", "i", "o", "u", "ʏ", "y", "ø", "œ", "ɔ", "ɛ", "ə", "ɪ", "ʊ", "ɐ",
            "a", // vowels
            "b", "d", "f", "h", "j", "k", "l", "m", "n", "p", "s", "t", "v", "x",
            "z", // consonants
            "\u{0261}", "ʁ", "ʃ", "ʒ", "ç", "ŋ", "ɲ", "ʔ", "\u{02D0}",
            "\u{02D1}", // ɡ, ː, ˑ
        ];
        let dir = tempfile::tempdir().unwrap().keep();
        let mut s = String::new();
        for (i, sym) in syms.iter().enumerate() {
            writeln!(s, "{sym} {i}").expect("in-memory write");
        }
        std::fs::write(dir.join("tokens.txt"), s).unwrap();
        dir.join("tokens.txt")
    }

    /// The measured v0.3.1 German lexicon symbols that drive the ladder
    /// rules — one case per rule, counts in the plan's inventory table.
    /// wave-3 folds: retroflex flap→tap, the prenasalized class →
    /// nasal+stop (multi-symbol), voiced aspiration release strips.
    #[test]
    fn wave3_sound_equivalence_folds() {
        let tokens = write_test_tokens(&[
            "a", "ɛ", "i", "m", "n", "z", "ŋ", "ɡ", "ɾ", "ɓ", "ɗ", "d", "ʒ",
        ]);
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        // retroflex flap → tap
        assert_eq!(map.map_symbol("\u{027D}").unwrap(), vec!["\u{027E}"]);
        // prenasalized g → ŋ + ɡ (multi-symbol target)
        assert_eq!(map.map_symbol("\u{1D51}g").unwrap(), vec!["ŋ", "ɡ"]);
        // the rest of the prenasalized class (sw lexicon)
        assert_eq!(map.map_symbol("\u{1D50}\u{0253}").unwrap(), vec!["m", "ɓ"]);
        assert_eq!(map.map_symbol("\u{207F}z").unwrap(), vec!["n", "z"]);
        assert_eq!(
            map.map_symbol("\u{207F}d\u{0361}\u{0292}").unwrap(),
            vec!["n", "d", "ʒ"]
        );
        // lone modifiers (the OOV fallback emits them detached)
        assert_eq!(map.map_symbol("\u{1D51}").unwrap(), vec!["ŋ"]);
        assert_eq!(map.map_symbol("\u{1D50}").unwrap(), vec!["m"]);
        // voiced aspiration release strips: ɡʱ → ɡ
        assert_eq!(map.map_symbol("ɡ\u{02B1}").unwrap(), vec!["ɡ"]);
    }

    #[test]
    fn vocab_ladder_resolves_german_symbol_inventory() {
        let tokens = thorsten_vocab();
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();

        // rule 1: identity
        assert_eq!(map.map_symbol("haus-not-a-symbol").map(|_| ()), None); // sanity: unmappable
        assert_eq!(map.map_symbol("ʃ").unwrap(), vec!["ʃ"]);
        // rule 2: ASCII g → IPA ɡ (92,996 occurrences in deu)
        assert_eq!(map.map_symbol("g").unwrap(), vec!["\u{0261}"]);
        // rule 2 (sound identity): WikiPron-notation r̝ (r + caron,
        // the raised trill their Polish lexicons use for graphemic
        // rz) is the retroflex fricative piper-pl tokenizes as ʐ —
        // without the fold the diacritic strip would degrade it to
        // the trill r (#108, voicegarden-lexicons#5)
        let pl_tokens = write_test_tokens(&["a", "ɔ", "ʐ", "r", "ʂ", "t", "ɕ"]);
        let mut pl_map = VocabPhonemeMap::for_language(&pl_tokens).unwrap();
        assert_eq!(pl_map.map_symbol("r\u{030C}").unwrap(), vec!["ʐ"]);
        // a vocabulary WITHOUT ʐ: the fold cannot fire (the ladder
        // only emits in-vocabulary symbols) and the pre-existing NFD
        // mark-drop path degrades r̝ to the trill r — documented
        // behavior, not a regression: piper-pl carries ʐ
        let no_retroflex = write_test_tokens(&["a", "ɔ", "r", "ʂ", "t", "ɕ"]);
        let mut strict_map = VocabPhonemeMap::for_language(&no_retroflex).unwrap();
        assert_eq!(strict_map.map_symbol("r\u{030C}").unwrap(), vec!["r"]);
        // rule 3: tie-split p͡f → p f (7,910 occurrences)
        assert_eq!(map.map_symbol("p\u{0361}f").unwrap(), vec!["p", "f"]);
        // rule 3 + 5 chained: t͡s̯ → t s (tie-split, then offglide strip)
        assert_eq!(
            map.map_symbol("t\u{0361}s\u{032F}").unwrap(),
            vec!["t", "s"]
        );
        // rule 4: length split uː → u ː (346,964 occurrences)
        assert_eq!(map.map_symbol("u\u{02D0}").unwrap(), vec!["u", "\u{02D0}"]);
        // rule 4 + 5: ɡ̥ː → ɡ ː (strip voiceless mark, then split)
        assert_eq!(
            map.map_symbol("\u{0261}\u{0325}\u{02D0}").unwrap(),
            vec!["\u{0261}", "\u{02D0}"]
        );
        // rule 5: offglide breve — aʊ̯ tries aʊ (not a token), char-splits
        assert_eq!(
            map.map_symbol("a\u{028A}\u{032F}").unwrap(),
            vec!["a", "\u{028A}"]
        );
        // rule 6: NFD — precomposed ãː / ä / ü / õ strip to base + marks
        assert_eq!(
            map.map_symbol("\u{00E3}\u{02D0}").unwrap(),
            vec!["a", "\u{02D0}"]
        );
        assert_eq!(map.map_symbol("\u{00E4}").unwrap(), vec!["a"]);
        assert_eq!(map.map_symbol("\u{00FC}").unwrap(), vec!["u"]);
        assert_eq!(
            map.map_symbol("\u{00F5}\u{02D0}").unwrap(),
            vec!["o", "\u{02D0}"]
        );
        // rule 7: stress IS in this vocab → kept; bare stress in a
        // vocab without it → dropped (checked in the next test)
        assert_eq!(map.map_symbol("\u{02C8}").unwrap(), vec!["\u{02C8}"]);
        // rule 1 (NFC): decomposed input composes to the precomposed
        // vocab entry when one exists (distinguishes rule 1's NFC from
        // rule 7's strip — which yields the bare base instead)
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join("tokens.txt"), "\u{00E3} 0\nb 1\n").unwrap();
        let mut m = VocabPhonemeMap::for_language(&dir.join("tokens.txt")).unwrap();
        assert_eq!(m.map_symbol("a\u{0303}").unwrap(), vec!["\u{00E3}"]);
        // rule 4: half-long (ˑ IS in the thorsten vocab — 28 deu
        // occurrences attach to consonants and vowels)
        assert_eq!(map.map_symbol("k\u{02D1}").unwrap(), vec!["k", "\u{02D1}"]);
        // rule 6, rare marks: syllabic, voiceless, nasalized, lowered,
        // dental, raised, pre-aspirated (≤60 occurrences each in deu)
        assert_eq!(map.map_symbol("z\u{0329}").unwrap(), vec!["z"]);
        assert_eq!(map.map_symbol("n\u{0329}").unwrap(), vec!["n"]);
        assert_eq!(map.map_symbol("o\u{0303}").unwrap(), vec!["o"]);
        assert_eq!(map.map_symbol("o\u{031E}").unwrap(), vec!["o"]);
        assert_eq!(map.map_symbol("t\u{032A}").unwrap(), vec!["t"]);
        assert_eq!(map.map_symbol("s\u{031D}").unwrap(), vec!["s"]);
        assert_eq!(map.map_symbol("a\u{02C0}").unwrap(), vec!["a"]);
        // rule 6, the second tie bar (U+035C, 2 occurrences in deu)
        assert_eq!(map.map_symbol("t\u{035C}s").unwrap(), vec!["t", "s"]);
        // rule 8 / unmappable: ɝ (English rhotic, the one deu loanword)
        assert!(map.map_symbol("\u{025D}").is_none());
        // memoization: repeated symbols resolve consistently
        assert_eq!(map.map_symbol("g").unwrap(), vec!["\u{0261}"]);
    }

    /// The probe sentence shape: a full word from the bundle converts.
    #[test]
    fn vocab_ladder_maps_a_bundle_word() {
        let tokens = thorsten_vocab();
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        // haus → h aʊ̯ s  ⇒  h a ʊ s
        let seq: Vec<String> = ["h", "a\u{028A}\u{032F}", "s"]
            .iter()
            .flat_map(|s| map.map_symbol(s).unwrap())
            .collect();
        assert_eq!(seq, vec!["h", "a", "\u{028A}", "s"]);
    }

    /// Stress marks absent from the vocabulary are dropped, not fatal;
    /// when the vocabulary carries them, stress-prefixed composites
    /// KEEP the mark (rule 7 — prosody survives for bundle languages
    /// that stress-prefix).
    #[test]
    fn vocab_ladder_drops_uncarried_stress_marks() {
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join("tokens.txt"), "a 0\nb 1\n").unwrap();
        let mut map = VocabPhonemeMap::for_language(&dir.join("tokens.txt")).unwrap();
        assert_eq!(map.map_symbol("\u{02C8}"), Some(Vec::new()));
        assert_eq!(map.map_symbol("\u{02C8}a"), Some(vec!["a".to_string()]));

        // vocab WITH the stress mark: bare identity, prefix kept
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join("tokens.txt"), "a 0\n\u{02C8} 1\n").unwrap();
        let mut map = VocabPhonemeMap::for_language(&dir.join("tokens.txt")).unwrap();
        assert_eq!(
            map.map_symbol("\u{02C8}"),
            Some(vec!["\u{02C8}".to_string()])
        );
        assert_eq!(
            map.map_symbol("\u{02C8}a"),
            Some(vec!["\u{02C8}".to_string(), "a".to_string()])
        );
    }

    /// Tone digits / aspiration a vocabulary does not carry degrade
    /// the symbol instead of dropping the word (#220: the vi bundle
    /// encodes tone as digit symbols and aspirates as `ʰ`; the
    /// vivos/25hours voices carry neither, vais1000 carries both).
    /// Carried symbols are untouched (identity / char-split win).
    #[test]
    fn vocab_ladder_drops_uncarried_tone_digits_and_aspiration() {
        // vivos-shaped vocabulary: no digits, no ʰ
        let tokens = write_test_tokens(&[
            "a", "t", "k", "h", "l", "i", "b", "d", "\u{0282}", "\u{0279}", "\u{02D0}",
        ]);
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        // bare tone digit → nothing (like a bare stress mark)
        assert_eq!(map.map_symbol("2"), Some(Vec::new()));
        assert_eq!(map.map_symbol("6"), Some(Vec::new()));
        // trailing tone digit on a composite → base resolves alone
        assert_eq!(map.map_symbol("a2").unwrap(), vec!["a"]);
        assert_eq!(map.map_symbol("a\u{02D0}2").unwrap(), vec!["a", "\u{02D0}"]);
        // aspiration the vocab lacks → plain consonant; lone ʰ → nothing
        assert_eq!(map.map_symbol("t\u{02B0}").unwrap(), vec!["t"]);
        assert_eq!(map.map_symbol("\u{02B0}"), Some(Vec::new()));
        // wave-4 broad-IPA folds (gu bundle → mimic3-gu vocabulary)
        assert_eq!(map.map_symbol("\u{0251}").unwrap(), vec!["a"]); // ɑ → a
        assert_eq!(map.map_symbol("\u{0266}").unwrap(), vec!["h"]); // ɦ → h
        assert_eq!(map.map_symbol("\u{026D}").unwrap(), vec!["l"]); // ɭ → l
                                                                    // mimic3-vi (#227): uncarried ʔ drops (bare and trailing);
                                                                    // ɨ → i, ɓ → b folds
        assert_eq!(map.map_symbol("\u{0294}"), Some(Vec::new()));
        assert_eq!(map.map_symbol("a\u{0294}").unwrap(), vec!["a"]);
        assert_eq!(map.map_symbol("\u{0268}").unwrap(), vec!["i"]); // ɨ → i
        assert_eq!(map.map_symbol("\u{0253}").unwrap(), vec!["b"]); // ɓ → b
        assert_eq!(map.map_symbol("\u{0290}").unwrap(), vec!["\u{0282}"]); // ʐ → ʂ
        assert_eq!(map.map_symbol("\u{0288}").unwrap(), vec!["t"]); // ʈ → t
        assert_eq!(map.map_symbol("\u{0256}").unwrap(), vec!["d"]); // ɖ → d
        assert_eq!(map.map_symbol("r").unwrap(), vec!["\u{0279}"]); // r → ɹ
                                                                    // ʒ absent but ʃ carried: d͡ʒ tie-splits to d + ʃ (degraded
                                                                    // affricate) instead of failing the word (#221)
        let tokens = write_test_tokens(&["d", "\u{0283}"]);
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        assert_eq!(
            map.map_symbol("d\u{0361}\u{0292}").unwrap(),
            vec!["d", "\u{0283}"]
        );

        // vais1000-shaped vocabulary: digits and ʰ carried → kept
        let tokens = write_test_tokens(&[
            "2", "a", "t", "r", "\u{02B0}", "\u{0251}", "\u{0294}", "\u{0261}", "\u{0279}",
        ]);
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        assert_eq!(map.map_symbol("2").unwrap(), vec!["2"]);
        assert_eq!(map.map_symbol("t\u{02B0}").unwrap(), vec!["t", "\u{02B0}"]);
        // identity beats the sound-equivalence fold
        assert_eq!(map.map_symbol("\u{0251}").unwrap(), vec!["\u{0251}"]);
        assert_eq!(map.map_symbol("\u{0294}").unwrap(), vec!["\u{0294}"]);
        assert_eq!(map.map_symbol("\u{0263}").unwrap(), vec!["\u{0261}"]); // ɣ → ɡ
                                                                           // both r and ɹ carried: identity wins over the fold
        assert_eq!(map.map_symbol("r").unwrap(), vec!["r"]);
    }

    /// A vocabulary carrying the tie-stripped whole (`pf` as a token)
    /// prefers it over the split.
    #[test]
    fn vocab_ladder_prefers_tie_stripped_whole_token() {
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join("tokens.txt"), "p 0\nf 1\npf 2\n").unwrap();
        let mut map = VocabPhonemeMap::for_language(&dir.join("tokens.txt")).unwrap();
        assert_eq!(
            map.map_symbol("p\u{0361}f").unwrap(),
            vec!["pf".to_string()]
        );
    }

    /// Empty vocabulary refuses construction (same rule as English).
    #[test]
    fn vocab_ladder_refuses_empty_vocabulary() {
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join("tokens.txt"), "\n\n").unwrap();
        assert!(VocabPhonemeMap::for_language(&dir.join("tokens.txt")).is_err());
    }

    /// Bundle lexicon conversion end-to-end on a mini file: written
    /// entries carry `word||mapped phones`, unmappable words are skipped.
    #[test]
    fn bundle_lexicon_conversion_end_to_end() {
        let tokens = thorsten_vocab();
        let dir = tokens.parent().unwrap();
        let bundle = dir.join("mini-bundle.txt");
        std::fs::write(
            &bundle,
            // word<TAB>phones — the bundle format (tab separator)
            "haus\th a\u{028A}\u{032F} s\n\
             gummi\t\u{0261} \u{028A} m i\u{02D0}\n\
             suessreserve\ts y\u{02D0} s \u{025D} e\u{02D0} v \u{0259}\n",
        )
        .unwrap();
        let out = dir.join("out-lexicon.txt");
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        let (written, skipped) = generate_lexicon_txt(&bundle, &mut map, &out).unwrap();
        assert_eq!((written, skipped), (2, 1)); // ɝ word skipped
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("haus||h a \u{028A} s"));
        assert!(!content.contains("suessreserve"));
    }

    // ── ensure_compat_lexicon (#82 Phase 2) ──

    /// Generation into a writable model dir + the already-has-lexicon
    /// no-op. Uses ensure_compat_lexicon_from with an explicit bundle
    /// path — the env-var discovery layer would race across parallel
    /// tests.
    #[test]
    fn compat_lexicon_generates_into_model_dir() {
        let tmp = tempfile::tempdir().unwrap().keep();
        let bundle = tmp.join("bundle-de.txt");
        std::fs::write(
            &bundle,
            "haus\th a\u{028A}\u{032F} s\ngummi\t\u{0261} \u{028A} m i\u{02D0}\n",
        )
        .unwrap();
        let model = tmp.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::copy(thorsten_vocab(), model.join("tokens.txt")).unwrap();

        let res = ensure_compat_lexicon_from(&model, &bundle, &tmp, "test-model")
            .unwrap()
            .expect("generated");
        assert_eq!((res.written, res.skipped), (2, 0));
        assert_eq!(res.path, model.join("lexicon.txt"));
        let content = std::fs::read_to_string(&res.path).unwrap();
        assert!(content.contains("haus||h a \u{028A} s"));
        // no temp litter
        assert!(!std::fs::read_dir(&model)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp")));
        // second call: already has a lexicon → no-op
        assert!(
            ensure_compat_lexicon_from(&model, &bundle, &tmp, "test-model")
                .unwrap()
                .is_none()
        );
    }

    /// The cache layouts resolve in preference order: flat `<key>/`
    /// (crate 0.3.0 caches BOTH archives flat) then `expanded/<key>/`.
    #[test]
    fn bundle_lexicon_candidates_prefer_flat_layout() {
        let cache = std::path::Path::new("/cache");
        let cands = bundle_lexicon_candidates(cache, "deu");
        assert_eq!(cands[0], cache.join("deu").join("lexicon.txt"));
        assert_eq!(
            cands[1],
            cache.join("expanded").join("deu").join("lexicon.txt")
        );
    }

    /// Read-only model dir → the fallback dir under the provided root,
    /// and the returned path is outside the model dir (the caller must
    /// pass it to the config). Skipped when running as root (root
    /// ignores directory permissions).
    #[cfg(unix)] // chmod-based; the Windows suite skips it
    #[test]
    fn compat_lexicon_falls_back_when_model_dir_readonly() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap().keep();
        let model = tmp.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::copy(thorsten_vocab(), model.join("tokens.txt")).unwrap();
        let bundle = tmp.join("bundle-de.txt");
        std::fs::write(&bundle, "haus\th a\u{028A}\u{032F} s\n").unwrap();

        std::fs::set_permissions(&model, std::fs::Permissions::from_mode(0o555)).unwrap();
        // root bypasses mode bits: detect and skip
        let probe = model.join(".write-probe");
        let is_root = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        let res = if is_root {
            None
        } else {
            ensure_compat_lexicon_from(&model, &bundle, &tmp, "m").unwrap()
        };
        std::fs::set_permissions(&model, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Some(res) = res else { return };
        assert!(!res.path.starts_with(&model), "must land outside");
        assert_eq!(
            res.path,
            tmp.join("lexicons-gen").join("m").join("lexicon.txt")
        );
        assert!(res.path.is_file());
    }

    /// THE iOS scenario: a read-only model dir must reuse the
    /// fallback-dir lexicon on subsequent calls — the engine re-runs
    /// this per synthesize, and re-converting 277k entries per
    /// utterance would be a multi-second tax. Skipped as root.
    #[cfg(unix)] // chmod-based; the Windows suite skips it
    #[test]
    fn compat_lexicon_reuses_fallback_on_second_call() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap().keep();
        let model = tmp.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::copy(thorsten_vocab(), model.join("tokens.txt")).unwrap();
        let bundle = tmp.join("bundle-de.txt");
        std::fs::write(&bundle, "haus\th a\u{028A}\u{032F} s\n").unwrap();

        std::fs::set_permissions(&model, std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = model.join(".write-probe");
        let is_root = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        if !is_root {
            let first = ensure_compat_lexicon_from(&model, &bundle, &tmp, "m")
                .unwrap()
                .expect("generated");
            assert!(!first.reused);
            assert_eq!(first.written, 1);

            let second = ensure_compat_lexicon_from(&model, &bundle, &tmp, "m")
                .unwrap()
                .expect("reused");
            assert!(second.reused, "must not re-convert");
            assert_eq!(second.written, 0);
            assert_eq!(second.path, first.path, "same fallback path");
        }
        std::fs::set_permissions(&model, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A bundle whose nothing converts (wrong-language) → zero-entry
    /// refusal, nothing written, temp cleaned.
    #[test]
    fn compat_lexicon_refuses_zero_entry_output() {
        let tmp = tempfile::tempdir().unwrap().keep();
        let bundle = tmp.join("bundle-wrong.txt");
        std::fs::write(&bundle, "zzz x\u{025D} y\u{025D}\n").unwrap();
        let model = tmp.join("model");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::copy(thorsten_vocab(), model.join("tokens.txt")).unwrap();

        let err = ensure_compat_lexicon_from(&model, &bundle, &tmp, "m").unwrap_err();
        assert!(err.0.contains("0 entries"), "got: {err}");
        assert!(!model.join("lexicon.txt").exists());
        assert!(!std::fs::read_dir(&model)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp")));
    }

    // ── Real-bundle coverage (the probe's rates, pinned) ──
    //
    // The macOS probe converted all 277,912 base entries; the prototype
    // ladder resolves de 277,912/0 and deu 333,944/1 (süßreserve carries
    // ɝ). These tests re-run the FULL bundles against the real thorsten
    // vocabulary:
    //
    //   cargo test --features sherpaonnx --lib -- --ignored sherpa_lexicon \
    //     SHERPA_TEST_THORSTEN_TOKENS=/path/tokens.txt \
    //     SHERPA_TEST_DE_LEXICON=.../de/lexicon.txt \
    //     SHERPA_TEST_DEU_LEXICON=.../deu/lexicon.txt
    //
    // CI provisions the files in Phase 4 (plan: both bundles + model).

    fn env_file(var: &str) -> Option<std::path::PathBuf> {
        std::env::var_os(var)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
    }

    #[test]
    #[ignore = "needs the real thorsten tokens.txt + base de bundle (env: SHERPA_TEST_THORSTEN_TOKENS, SHERPA_TEST_DE_LEXICON)"]
    fn real_coverage_base_de_bundle() {
        let (Some(tokens), Some(bundle)) = (
            env_file("SHERPA_TEST_THORSTEN_TOKENS"),
            env_file("SHERPA_TEST_DE_LEXICON"),
        ) else {
            eprintln!("skipping: env vars not set");
            return;
        };
        let out = tempfile::tempdir().unwrap().keep().join("lexicon.txt");
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        let (written, skipped) = generate_lexicon_txt(&bundle, &mut map, &out).unwrap();
        assert_eq!((written, skipped), (277_912, 0), "the probe's rate, exact");
    }

    #[test]
    #[ignore = "needs the real thorsten tokens.txt + expanded deu bundle (env: SHERPA_TEST_THORSTEN_TOKENS, SHERPA_TEST_DEU_LEXICON)"]
    fn real_coverage_expanded_deu_bundle() {
        let (Some(tokens), Some(bundle)) = (
            env_file("SHERPA_TEST_THORSTEN_TOKENS"),
            env_file("SHERPA_TEST_DEU_LEXICON"),
        ) else {
            eprintln!("skipping: env vars not set");
            return;
        };
        let out = tempfile::tempdir().unwrap().keep().join("lexicon.txt");
        let mut map = VocabPhonemeMap::for_language(&tokens).unwrap();
        let (written, skipped) = generate_lexicon_txt(&bundle, &mut map, &out).unwrap();
        // süßreserve carries ɝ — the single unmappable entry
        assert_eq!((written, skipped), (333_944, 1));
    }
}
