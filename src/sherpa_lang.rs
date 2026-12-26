//! Model-language → VoiceGarden bundle resolution: the validated-language
//! allowlist for Piper G2P under sherpa-onnx 2.x (#82, English migration
//! #92).
//!
//! sherpa-onnx 2.0 removed the espeak-ng phonemizer, so non-English
//! piper voices synthesize silence unless the caller supplies a phonetic
//! front-end (English voices degrade instead: the #66/#67 auto-lexicon
//! drops OOV/number words). The front-end (later phases, see
//! `SHERPA_NONENGLISH_G2P_PLAN.md`) is built from the published
//! voicegarden-lexicons bundles; this module is the single gate that
//! decides which model languages get one.
//!
//! Resolution reads REGISTRY METADATA (`SherpaModelInfo::language`), never
//! the model id — the id is consulted only to exclude bilingual
//! `<lang>_en` compounds (`kokoro-zh_en-*`), whose multi-language
//! front-end is not served by any single-language bundle.
//!
//! # The archive trap
//!
//! The two German bundles live in DIFFERENT manifests: `de` only in the
//! base `lexicons.json`, `deu` only in `expanded.json`. The
//! voicegarden-lexicons crate matches entries on `lang` OR `bcp47`, so
//! asking the expanded archive for `"de"` silently resolves `deu`.
//! Consumers must construct exactly the archive named in
//! [`LangBundle::archive`] AND fetch by [`LangBundle::key`], never the
//! raw lang_code — never the `expanded.or_else(base)` order
//! `floravox_engine` uses for its own purposes.
//!
//! # Lifecycle
//!
//! Every row ships with `validated: false`; Phase 4's bundle bake-off
//! picks the default row (array order is the preference order until
//! then), and Phase 5 flips `validated` on the winner to enable download
//! surfacing. `validated` gates download enablement ONLY — the G2P
//! front-end activates on row presence so it can be exercised end-to-end
//! before validation completes.

use crate::types::SherpaModelInfo;

/// Which voicegarden-lexicons manifest a bundle lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    /// The base `lexicons.json` (14 languages, gruut-derived).
    Base,
    /// The expanded `expanded.json` (distilled additions; note its
    /// distilled entries carry `distill_agreement` but no held-out
    /// audit — see the plan's bake-off table).
    Expanded,
}

/// One validated-language row: a voicegarden-lexicons bundle a model
/// language may use as its G2P source.
#[derive(Debug)]
pub struct LangBundle {
    /// Minimal BCP-47 tag ("de"); matched against the PRIMARY subtag of
    /// the model's registry `lang_code`.
    pub bcp47: &'static str,
    /// The manifest the bundle lives in — fetch must construct exactly
    /// this archive (see the module's archive trap).
    pub archive: Archive,
    /// Bundle key inside that archive ("de" | "deu" — keys differ
    /// between archives).
    pub key: &'static str,
    /// Optional region gate (#100): when set, the row only matches
    /// models whose registry country equals it (uppercased), letting
    /// variant bundles outrank the regionless default — es_MX/es_AR →
    /// `spa-LatAm`, pt_PT → `por-PT`, en_GB → `en-GB`. `None` rows are
    /// the locale-wide default.
    pub region: Option<&'static str>,
    /// Download-enablement flag; `false` until the language's bake-off
    /// and validation pass (German deu: passed). Does NOT gate
    /// front-end activation.
    pub validated: bool,
}

/// The allowlist. Order is preference order: the first row matching a
/// language is the default. **German default = the expanded `deu`
/// bundle, decided by the Phase 4 bake-off** (recorded in
/// `SHERPA_NONENGLISH_G2P_PLAN.md`, runtime-path numbers): on a
/// frequency-weighted 50k-type German corpus, only 1.79% of token
/// occurrences leave the dictionary tier with deu vs 7.75% with de
/// (runtime drops are ≈0 for both — the rule fallback speaks WFST
/// misses); the fallback-share × WFST-holdout-error heuristic favors
/// deu too (0.25% vs 0.50% — a comparison signal, not a measured
/// error rate). The base `de` row stays second for comparison and as
/// a smaller-disk alternative (32.5 MB WFST vs 50.2 MB).
pub const LANG_BUNDLES: &[LangBundle] = &[
    LangBundle {
        bcp47: "de",
        archive: Archive::Expanded,
        key: "deu",
        region: None,
        validated: true, // Phase 5: bake-off + ear-check + CI passed
    },
    LangBundle {
        bcp47: "de",
        archive: Archive::Base,
        key: "de",
        region: None,
        validated: false,
    },
    // English migration to the codepoints path (#92): the eng-US
    // bundle is what the A/B + whisper round-trip validated (lexicon
    // path drops "42"/"1,000"; codepoints speaks both through the
    // dictionary). Expanded mirrors the German deu decision: the
    // distilled additions shrink the WFST-fallback share. The
    // auto-lexicon still generates (compat artifact for bare-sherpa
    // consumers) — the bundle is an upgrade, not a requirement.
    LangBundle {
        bcp47: "en",
        archive: Archive::Expanded,
        key: "eng-US",
        region: None,
        validated: true, // A/B + whisper round-trip (piper-en_US-amy-low)
    },
    // ── v0.4.0 locale flips (#92 finale): A/B + whisper round-trips
    // against the voicegarden-lexicons v0.4.0 bundles — 0 words
    // dropped on every probe; whisper-small/medium confirm the
    // numbers spoken in-language (es/ru exact, fr/it/pt number words
    // audible). The RussianNormalizer lands with these rows (comma
    // decimals, paucal agreement).
    LangBundle {
        bcp47: "fr",
        archive: Archive::Expanded,
        key: "fra",
        region: None,
        validated: true, // piper-fr_FR-siwis-medium: quarante-deux + un virgule cinq
    },
    LangBundle {
        bcp47: "es",
        archive: Archive::Expanded,
        // regionless default: Castilian phonemes for es_ES (and any es
        // voice outside the MX/AR variant rows below — #100)
        key: "spa-ES",
        region: None,
        validated: true, // piper-es_ES-sharvard-medium: "Tengo 42 casas" exact
    },
    LangBundle {
        bcp47: "pt",
        archive: Archive::Expanded,
        // regionless default: Brazilian phonemes (pt_BR and any pt
        // voice outside the PT variant row below — #100)
        key: "por-BR",
        region: None,
        validated: true, // piper-pt_BR-faber-medium: number words audible
    },
    LangBundle {
        bcp47: "it",
        archive: Archive::Expanded,
        key: "ita",
        region: None,
        validated: true, // piper-it_IT-paola-medium: "ho 42 case" (medium, exact)
    },
    LangBundle {
        bcp47: "ru",
        archive: Archive::Base,
        key: "ru",
        region: None,
        validated: true, // piper-ru_RU-dmitri-medium: "У меня 42 дома" exact
    },
    // ── batch-1 campaign flips (#92): probe 0-drop + whisper
    // round-trip + number-vocabulary audit against the v0.4.0 bundles;
    // cs/nl/pl/sk/sv emit dictionary-clean words, ca/da/sl ride the
    // WFST fallback (probe + audio validated); da/sv split the
    // one-and-twenty compounds (their dictionaries lack the closed
    // forms; documented in the normalizer tables)
    LangBundle {
        bcp47: "ca",
        archive: Archive::Base,
        key: "ca",
        region: None,
        validated: true, // piper-ca_ES-upc_pau: numbers via WFST, "42 cases" heard
    },
    LangBundle {
        bcp47: "cs",
        archive: Archive::Base,
        key: "cs",
        region: None,
        validated: true, // piper-cs_CZ-jirka: "Dobrý den, mám 40 domů" (medium, exact)
    },
    LangBundle {
        bcp47: "da",
        archive: Archive::Expanded,
        key: "dan",
        region: None,
        validated: true, // piper-da_DK-talesyntese: "jeg har fyre huse" audible
    },
    LangBundle {
        bcp47: "nl",
        archive: Archive::Expanded,
        key: "nld",
        region: None,
        validated: true, // piper-nl_NL-dii: "ik heb ... 40 huizen" (medium)
    },
    LangBundle {
        bcp47: "pl",
        archive: Archive::Expanded,
        key: "pol",
        region: None,
        validated: true, // piper-pl_PL-mc_speech: "Mam 40 domów" (medium, exact)
    },
    LangBundle {
        bcp47: "sk",
        archive: Archive::Expanded,
        key: "slk",
        region: None,
        validated: true, // piper-sk_SK-lili: number words audible
    },
    LangBundle {
        bcp47: "sl",
        archive: Archive::Expanded,
        key: "slv",
        region: None,
        validated: true, // piper-sl_SI-artur: "imam dva in štiri ..." audible
    },
    LangBundle {
        bcp47: "sv",
        archive: Archive::Expanded,
        key: "swe",
        region: None,
        validated: true, // piper-sv_SE-nst: hej/världen/två exact (single words)
    },
    // ── batch-2 locale flips (#92 wave 2, voicegarden v0.5.0–v0.6.0):
    // every locale probe-validated against its smallest voice —
    // 0 words dropped with spelled-out numbers, and each normalizer's
    // emitted words cross-checked against the bundle lexicons (words
    // the dictionary lacks ride the per-character fallback, which the
    // probes exercised). Icelandic flipped only now: the v0.5.0
    // dictionary fix landed the compound tens (þrjátíu…), previously
    // the blocker. Norwegian routes to the expanded nob bundle
    // (38,981 entries, carries førtito/hundre/millioner) — the base
    // no bundle is a 2,714-entry scrape (voicegarden-lexicons#5,
    // rust-tts-wrapper#108). hr stays out: the coqui hr voice has
    // multi-char <BOS> tokens the codepoints path cannot address.
    // vi joined the audit batch below once re-probed phoneme-class
    // and synth-verified (#215).
    LangBundle {
        bcp47: "af",
        archive: Archive::Base,
        key: "af",
        region: None,
        validated: true, // mimic3-af_ZA-google-low: "twee en veertig" 0 dropped
    },
    LangBundle {
        bcp47: "cy",
        archive: Archive::Base,
        key: "cy",
        region: None,
        validated: true, // piper-cy_GB-gwryw_gogleddol: modern decimal deg/dau ddeg
    },
    LangBundle {
        bcp47: "eu",
        archive: Archive::Base,
        key: "eu",
        region: None,
        validated: true, // piper-eu_ES-maider: berrogeita bi (0 dropped)
    },
    LangBundle {
        bcp47: "hu",
        archive: Archive::Base,
        key: "hu",
        region: None,
        validated: true, // piper-hu_HU-berta: negyvenkét házam (0 dropped)
    },
    LangBundle {
        bcp47: "is",
        archive: Archive::Expanded,
        key: "isl",
        region: None,
        validated: true, // piper-is_IS-steinn: fjörutíu og tveir — v0.5.0 compound-tens fix
    },
    LangBundle {
        bcp47: "ka",
        archive: Archive::Base,
        key: "ka",
        region: None,
        validated: true, // piper-ka_GE-natia: ორმოცდაორი (0 dropped)
    },
    LangBundle {
        bcp47: "kk",
        archive: Archive::Base,
        key: "kk",
        region: None,
        validated: true, // piper-kk_KZ-raya-low: қырық екі (0 dropped; 669-entry NOTICE bundle)
    },
    LangBundle {
        bcp47: "ko",
        archive: Archive::Base,
        key: "ko",
        region: None,
        validated: true, // mimic3-ko_KO-kss_low: 마흔두 (0 dropped)
    },
    LangBundle {
        bcp47: "lb",
        archive: Archive::Base,
        key: "lb",
        region: None,
        validated: true, // piper-lb_LU-marylux: probe sentence 0 dropped
    },
    LangBundle {
        bcp47: "lv",
        archive: Archive::Base,
        key: "lv",
        region: None,
        validated: true, // piper-lv_LV-aivars: četrdesmit divas (0 dropped)
    },
    // Kurdish (Kurmanji, Latin): bundle shipped in voicegarden-lexicons
    // v0.7.0's base manifest (2,507 entries, WikiPron kmr_latn broad +
    // kaikki fill) but absent from the published crate's langs.json —
    // provisioning reads the live manifest, so the row works today.
    // validated=false until bake-off/ear-check (front-end activation
    // keys on row presence; the download-offer gate stays closed).
    LangBundle {
        bcp47: "ku",
        archive: Archive::Base,
        key: "ku",
        region: None,
        validated: false,
    },
    // Registry-audit batch (2026-12-18), narrowed by loop review:
    // tn (mimic3-tn_ZA) rowed alongside ku — a plausible phoneme
    // voice. The audit also found live bundles for bg/et/ga/gu/lt/mt,
    // but those voices are probe-confirmed GRAPHEME voices
    // (character-token vocabularies read text natively; see the
    // wave-3 comment above + docs/engines.md) — rowing them would
    // activate the codepoints path and drop words on voices that
    // already speak. They stay rowless pending per-voice shape
    // probes. Also deliberately NOT rowed: hr (multi-char <BOS>
    // tokens panic the codepoints conversion — see sherpa_catalog),
    // zh/yue (character voices; a zh row would hijack zh-* character
    // voices with no per-voice probe).
    LangBundle {
        bcp47: "tn",
        archive: Archive::Base,
        key: "tn",
        region: None,
        validated: false,
    },
    // Vietnamese (#215): voices re-probed phoneme-class (IPA token
    // inventories) with a published base bundle (28,662 entries) —
    // rowed unvalidated so the bundle-not-validated label is
    // provisionable+installable like ku/tn, pending bake-off.
    LangBundle {
        bcp47: "vi",
        archive: Archive::Base,
        key: "vi",
        region: None,
        validated: false,
    },
    // lt/gu (#215 follow-up): published bundles, phoneme-class
    // voices (token inventories inspected), synth-verified. Rowed
    // unvalidated under the assume-working policy — provisionable +
    // installable immediately, validated flips only after
    // bake-off/ear-check evidence. Grapheme coqui-lt-cv is NOT
    // affected: the grapheme ready carve-out answers first in the
    // catalogue, and its text path never reaches phonemization.
    LangBundle {
        bcp47: "lt",
        archive: Archive::Base,
        key: "lt",
        region: None,
        validated: false,
    },
    LangBundle {
        bcp47: "gu",
        archive: Archive::Base,
        key: "gu",
        region: None,
        validated: false,
    },
    LangBundle {
        bcp47: "ml",
        archive: Archive::Base,
        key: "ml",
        region: None,
        validated: true, // piper-ml_IN-arjun: നാൽപത്തിരണ്ട് (0 dropped)
    },
    LangBundle {
        bcp47: "ne",
        archive: Archive::Base,
        key: "ne",
        region: None,
        validated: true, // piper-ne_NP-google-low: बयालीस (lexicalized compounds in dict)
    },
    LangBundle {
        bcp47: "no",
        archive: Archive::Expanded,
        key: "nob",
        region: None,
        validated: true, // piper-no_NO-talesyntese: førtito — nob (39k) over base no (2.7k)
    },
    LangBundle {
        bcp47: "sq",
        archive: Archive::Base,
        key: "sq",
        region: None,
        validated: true, // piper-sq_AL-edon: dyzet e dy (0 dropped)
    },
    LangBundle {
        bcp47: "sr",
        archive: Archive::Base,
        key: "sr",
        region: None,
        validated: true, // piper-sr_RS-serbski_institut: четрдесет и две (Cyrillic, 0 dropped)
    },
    LangBundle {
        bcp47: "uk",
        archive: Archive::Base,
        key: "uk",
        region: None,
        validated: true, // piper-uk_UA-lada-low: сорок два (0 dropped)
    },
    // ── wave-3 locale flips (#92 wave 3, voicegarden v0.6.1):
    // all probe-validated (0 words dropped) with the locale-script
    // sentences; the folds live in the vocab ladder (ʱ strip, ɽ→ɾ,
    // ᵑ→ŋ). et/ga/lt/mt/bg coqui voices are grapheme voices (see the
    // ready carve-out in sherpa_catalog); gu/piper-lt voices are
    // phoneme-class on re-inspection — NOT here pending per-voice
    // probes (vi joined the audit rows below after its re-probe;
    // hr excluded on token shape, see catalog).
    LangBundle {
        bcp47: "fa",
        // BASE-manifest key (v0.6.1: base carries `fa`, expanded
        // carries `fas` — the archive membership is not guessable,
        // checked against both release manifests)
        archive: Archive::Base,
        key: "fa",
        region: None,
        validated: true, // piper-fa_IR-ganji-medium-int8: 8 words 0 dropped
    },
    LangBundle {
        bcp47: "ar",
        archive: Archive::Expanded,
        key: "ara",
        region: None,
        validated: true, // piper-ar_JO-kareem-medium-int8: 6 words 0 dropped
    },
    LangBundle {
        bcp47: "hi",
        archive: Archive::Expanded,
        key: "hin",
        region: None,
        validated: true, // piper-hi_IN-pratham-medium-int8: 0 dropped after the ʱ fold
    },
    LangBundle {
        bcp47: "tr",
        archive: Archive::Expanded,
        key: "tur",
        region: None,
        validated: true, // piper-tr_TR-fahrettin-medium-int8: 6 words 0 dropped
    },
    LangBundle {
        bcp47: "fi",
        archive: Archive::Expanded,
        key: "fin",
        region: None,
        validated: true, // piper-fi_FI-harri-medium-int8: 6 words 0 dropped
    },
    LangBundle {
        bcp47: "el",
        archive: Archive::Expanded,
        key: "ell",
        region: None,
        validated: true, // piper-el_GR-rapunzelina-low-int8: 7 words 0 dropped
    },
    LangBundle {
        bcp47: "ro",
        archive: Archive::Expanded,
        key: "ron",
        region: None,
        validated: true, // piper-ro_RO-mihai-medium-int8: 8 words 0 dropped
    },
    LangBundle {
        bcp47: "id",
        archive: Archive::Expanded,
        key: "ind",
        region: None,
        validated: true, // piper-id_ID-news_tts-medium-int8: 8 words 0 dropped
    },
    LangBundle {
        bcp47: "ur",
        archive: Archive::Expanded,
        key: "urd",
        region: None,
        validated: true, // piper-ur_PK-fasih-medium-int8: 0 dropped after the ʱ fold
    },
    LangBundle {
        bcp47: "bn",
        archive: Archive::Expanded,
        key: "ben-Rarh",
        region: None,
        validated: true, // mimic3-bn-multi_low: 0 dropped after the ɽ→ɾ fold
    },
    LangBundle {
        bcp47: "sw",
        // BASE-manifest key (v0.6.1 base carries `sw`; the expanded
        // manifest has no Swahili entry)
        archive: Archive::Base,
        key: "sw",
        region: None,
        validated: true, // piper-sw_CD-lanfrica-medium-int8: 0 dropped after the ᵑ→ŋ fold
    },
    // ── variant bundles (#100, voicegarden v0.6.1): region-gated rows
    // that outrank the regionless default for their locale — a voice's
    // registry country picks the phoneme variant it actually speaks.
    // All probe-validated (0 words dropped) against the smallest
    // registry voice per variant.
    LangBundle {
        bcp47: "es",
        archive: Archive::Expanded,
        key: "spa-LatAm",
        region: Some("MX"),
        validated: true, // piper-es_MX-claude-high: cuarenta y dos (0 dropped)
    },
    LangBundle {
        bcp47: "es",
        archive: Archive::Expanded,
        key: "spa-LatAm",
        region: Some("AR"),
        validated: true, // piper-es_AR-daniela-high: cuarenta y dos (0 dropped)
    },
    LangBundle {
        bcp47: "pt",
        archive: Archive::Expanded,
        key: "por-PT",
        region: Some("PT"),
        validated: true, // piper-pt_PT-dii-high: quarenta e duas (0 dropped)
    },
    LangBundle {
        bcp47: "en",
        archive: Archive::Base,
        key: "en-GB",
        region: Some("GB"),
        validated: true, // piper-en_GB-cori-medium: forty two (0 dropped)
    },
];

/// Primary language subtag of a lang code, lowercased: `"de"` from
/// `"de"`, `"de-DE"`, or `"de_DE"`. Empty for empty/blank input.
fn primary_subtag(lang_code: &str) -> String {
    lang_code
        .trim()
        .split(['-', '_'])
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// All allowlist rows for a language, in preference order (default
/// first). Empty when the language has no bundle (any locale outside
/// de/en/fr/es/pt/it/ru — pl has a published-but-unvalidated bundle,
/// Hungarian has none at all).
#[must_use]
pub fn bundles_for_language(lang_code: &str) -> Vec<&'static LangBundle> {
    let primary = primary_subtag(lang_code);
    LANG_BUNDLES.iter().filter(|b| b.bcp47 == primary).collect()
}

/// Bundle rows for registry-declared `g2p_bundle` keys (#231):
/// models whose archive ships no text front-end opt into a named
/// bundle explicitly in the registry (sherpa-onnx-models), instead
/// of locale-wide matching — a `zh` row in [`LANG_BUNDLES`] would
/// hijack the six self-sufficient piper-zh_CN character voices.
/// Rows here are per-key statics the registry field can name.
pub(crate) const REGISTRY_BUNDLE_ROWS: &[LangBundle] = &[LangBundle {
    bcp47: "zh",
    archive: Archive::Base,
    key: "zh",
    region: None,
    validated: false,
}];

/// The default bundle row for a model: the first allowlist row for the
/// model's language. `None` for languages without a bundle, bilingual
/// `<lang>_en` compounds (checked on the id, the only
/// id-based decision here), models with no language metadata, and
/// MULTI-language models: resolution requires every language entry to
/// share one primary subtag. A 31-language supertonic voice or a zh_en
/// compound must not get a German-only (or any single-language)
/// front-end — that silence is the wrong-bundle failure class this
/// module exists to prevent.
#[must_use]
pub fn default_bundle_for_model(model: &SherpaModelInfo) -> Option<&'static LangBundle> {
    // Registry-declared bundle (#231) outranks locale matching:
    // the archive has no front-end of its own, so this bundle IS
    // its front-end (piper-zh_CN-huayan-medium → zh).
    if let Some(key) = &model.g2p_bundle {
        return REGISTRY_BUNDLE_ROWS
            .iter()
            .find(|row| row.key == key.as_str());
    }
    Some(&LANG_BUNDLES[default_row_in(LANG_BUNDLES, model)?])
}

/// The bundle row a caller may provision on request (#206): row
/// presence, validated or published-but-unvalidated. Provisioning is
/// deliberately more permissive than the download-offer gate
/// ([`g2p_enabled_for`]): the caller labels the voice unverified.
#[must_use]
pub fn provisionable_bundle_for_model(model: &SherpaModelInfo) -> Option<&'static LangBundle> {
    default_bundle_for_model(model)
}

/// The index of the default row for `model` in `rows` — the shared
/// resolution shared by [`default_bundle_for_model`] and the
/// [`g2p_enabled_with`] seam (tests pin the `validated` half with
/// synthetic rows; the ku row is the shipped unvalidated DEFAULT —
/// sole row for its locale — so the live table can exercise it, see
/// `ku_row_resolves_unvalidated`). Returns an index so callers can
/// bridge lifetimes however they need.
fn default_row_in(rows: &[LangBundle], model: &SherpaModelInfo) -> Option<usize> {
    if crate::sherpaonnx_engine::is_bilingual_en_compound(&model.id.to_ascii_lowercase()) {
        return None;
    }
    let first = model.language.first()?;
    let primary = primary_subtag(&first.lang_code);
    if model
        .language
        .iter()
        .any(|l| primary_subtag(&l.lang_code) != primary)
    {
        return None; // genuinely multi-language
    }
    // variant bundles first (#100): an exact (language, region) row
    // outranks the regionless default — es_MX voices read LatAm
    // phonemes, pt_PT European, en_GB British. A multi-entry model
    // with the same primary but conflicting regions stays on the
    // default rather than guessing.
    let mut countries: Vec<String> = model
        .language
        .iter()
        .map(|l| l.country.trim().to_ascii_uppercase())
        .filter(|c| !c.is_empty())
        .collect();
    countries.sort_unstable();
    countries.dedup();
    // duplicate same-country entries ([es/MX, es/MX]) are one country;
    // conflicting ones ([es/MX, es/AR]) fall through to the default
    if let [country] = &countries[..] {
        if let Some(i) = rows
            .iter()
            .position(|b| b.bcp47 == primary && b.region.is_some_and(|r| r == country))
        {
            return Some(i);
        }
    }
    rows.iter()
        .position(|b| b.bcp47 == primary && b.region.is_none())
}

/// May a downloader offer this model for G2P-backed synthesis? True
/// when the model's language resolves to an allowlist row that has
/// PASSED validation — the Phase 5 download-enablement gate. This is
/// the one call downstream download surfaces should make (rather than
/// reaching into `LANG_BUNDLES`): front-end ACTIVATION still keys on
/// row presence, so a validated bundle also speaks when installed.
#[must_use]
pub fn g2p_enabled_for(model: &SherpaModelInfo) -> bool {
    g2p_enabled_with(LANG_BUNDLES, model)
}

/// [`g2p_enabled_for`] against an explicit allowlist — the seam that
/// pins the `validated` half of the gate. (The shipped table's ku row
/// is an unvalidated default, exercised live by
/// `ku_row_resolves_unvalidated`; the synthetic rows here pin the
/// ordering half: a validated row behind an unvalidated default must
/// not enable downloads.)
#[must_use]
pub fn g2p_enabled_with(rows: &[LangBundle], model: &SherpaModelInfo) -> bool {
    validated_bundle_in(rows, model).is_some()
}

#[cfg(feature = "sherpa-g2p")]
pub(crate) fn validated_bundle_for_model(model: &SherpaModelInfo) -> Option<&'static LangBundle> {
    validated_bundle_in(LANG_BUNDLES, model)
}

fn validated_bundle_in<'a>(
    rows: &'a [LangBundle],
    model: &SherpaModelInfo,
) -> Option<&'a LangBundle> {
    Some(&rows[default_row_in(rows, model)?]).filter(|row| row.validated)
}

#[cfg(test)]
mod tests {
    /// Pin: review deliberately on registry bumps (batch-1 flips).
    /// batch-2 (#92 wave 2): 417 → 505. wave-3: 505 → 582 (fa ar hi
    /// tr fi el ro id ur bn sw fleets). Registry 1.5.8: 582 → 579
    /// (upstream deleted the three piper-pl bass archives).
    const EXPECTED_ENABLED_SINGLE: usize = 579;

    /// The validated-fleet languages the registry resolution test
    /// pins (mirror of the allowlist rows' bcp47s, batch-1 + batch-2).
    const VALIDATED_FLEET: &[&str] = &[
        "de", "en", "fr", "es", "pt", "it", "ru", "ca", "cs", "da", "nl", "pl", "sk", "sl", "sv",
        "af", "cy", "eu", "hu", "is", "ka", "kk", "ko", "lb", "lv", "ml", "ne", "no", "sq", "sr",
        "uk", "fa", "ar", "hi", "tr", "fi", "el", "ro", "id", "ur", "bn", "sw",
    ];

    use super::*;
    use crate::types::SherpaLanguage;

    /// A registry-shaped model entry. Real registry shapes only: bare
    /// `lang_code`s (`"de"`) with the country as a separate field — the
    /// pinned registry has zero underscore-form lang_codes.
    fn model(id: &str, lang_code: &str, country: &str) -> SherpaModelInfo {
        SherpaModelInfo {
            id: id.to_string(),
            model_type: "vits".to_string(),
            engines: "sherpa-onnx".to_string(),
            name: id.to_string(),
            language: vec![SherpaLanguage {
                lang_code: lang_code.to_string(),
                language_name: lang_code.to_string(),
                country: country.to_string(),
            }],
            sample_rate: 22_050,
            num_speakers: 1,
            quality: "medium".to_string(),
            url: String::new(),
            compression: true,
            filesize_mb: 64.1,
            license: "MIT".to_string(),
            license_url: String::new(),
            voice_names: std::collections::BTreeMap::default(),
            g2p_bundle: None,
        }
    }

    /// Positive pin for the ku row: it resolves as the default for
    /// ku models (front-end activation) with the exact Base/"ku"
    /// pairing, stays unvalidated, and does NOT pass the download
    /// gate. Deleting or typo'ing the row fails here.
    #[test]
    fn ku_row_resolves_unvalidated() {
        let info = model("piper-ku_TR-berfin_renas-medium", "ku", "TR");
        let row = default_bundle_for_model(&info).expect("ku resolves to its bundle row");
        assert_eq!(row.bcp47, "ku");
        assert_eq!(row.key, "ku");
        assert!(matches!(row.archive, Archive::Base));
        assert!(row.region.is_none());
        assert!(!row.validated, "ku is pre-bake-off: validated stays false");
        assert!(
            !g2p_enabled_for(&info),
            "unvalidated ku must not pass the download gate"
        );
    }

    /// #206 pin: provisionable resolution is row-presence based —
    /// ku resolves unvalidated (and stays download-gated), grapheme
    /// locales without a row stay unprovisionable, validated fleet
    /// rows resolve validated. Reverting the provision path to
    /// validated-only fails the ku arm in CI.
    #[test]
    fn provisionable_resolves_unvalidated_rows_only() {
        let ku = model("piper-ku_TR-berfin_renas-medium", "ku", "TR");
        let row = provisionable_bundle_for_model(&ku).expect("ku is provisionable");
        assert!(!row.validated);
        assert!(!g2p_enabled_for(&ku));
        assert!(
            provisionable_bundle_for_model(&model("coqui-et-cv", "et", "ET")).is_none(),
            "grapheme locale without a row stays unprovisionable"
        );
        let fr = model("piper-fr_FR-siwis-medium", "fr", "FR");
        assert!(
            provisionable_bundle_for_model(&fr)
                .expect("fr provisionable")
                .validated
        );
    }

    #[test]
    fn download_enablement_gates_on_validation() {
        let m = model("piper-de_DE-thorsten-medium", "de", "DE");
        assert!(g2p_enabled_for(&m));
        assert!(g2p_enabled_for(&model("piper-en_US-amy-low", "en", "US")));
        // pl flipped with the batch-1 campaign (#92)
        assert!(g2p_enabled_for(&model(
            "piper-pl_PL-gosia-medium",
            "pl",
            "PL"
        )));
        // batch-2 flips (#92 wave 2): one per structural family —
        // nob-routed Norwegian, expanded Icelandic, base Georgian
        assert!(g2p_enabled_for(&model(
            "piper-no_NO-talesyntese-medium",
            "no",
            "NO"
        )));
        assert!(g2p_enabled_for(&model(
            "piper-is_IS-steinn-medium",
            "is",
            "IS"
        )));
        assert!(g2p_enabled_for(&model(
            "piper-ka_GE-natia-medium",
            "ka",
            "GE"
        )));
        assert!(!g2p_enabled_for(&model("melo-zh_en-melo-tts", "zh", "CN")));

        // the seam: a synthetic UNVALIDATED default row must disable —
        // the shipped ku row exercises the live version of this state
        // (ku_row_resolves_unvalidated); this synthetic pins the
        // ordering half (a validated row BEHIND an unvalidated
        // default must not enable downloads)
        let unvalidated = [LangBundle {
            bcp47: "de",
            archive: Archive::Expanded,
            key: "deu",
            region: None,
            validated: false,
        }];
        assert!(!g2p_enabled_with(&unvalidated, &m));
        assert!(validated_bundle_in(&unvalidated, &m).is_none());
        let validated = [LangBundle {
            bcp47: "de",
            archive: Archive::Expanded,
            key: "deu",
            region: None,
            validated: true,
        }];
        assert!(g2p_enabled_with(&validated, &m));
        assert_eq!(validated_bundle_in(&validated, &m).unwrap().key, "deu");
    }

    #[test]
    fn thorsten_resolves_to_default_expanded_row() {
        // registry spelling: piper ids embed de_DE, lang_code is bare "de";
        // the Phase 4 bake-off made deu (expanded) the default
        let m = model("piper-de_DE-thorsten-medium", "de", "DE");
        let b = default_bundle_for_model(&m).expect("thorsten resolves");
        assert_eq!((b.bcp47, b.key), ("de", "deu"));
        assert_eq!(b.archive, Archive::Expanded);
    }

    #[test]
    fn german_rows_preference_order_deu_validated() {
        let rows = bundles_for_language("de");
        assert_eq!(rows.len(), 2, "both German rows ship");
        assert_eq!((rows[0].key, rows[0].archive), ("deu", Archive::Expanded));
        assert_eq!((rows[1].key, rows[1].archive), ("de", Archive::Base));
        assert!(rows[0].validated, "deu validated: Phase 5");
        assert!(
            !rows[1].validated,
            "base de stays the unvalidated alternative"
        );
    }

    #[test]
    fn bilingual_compounds_are_excluded_by_id() {
        // real registry ids; these are also excluded by the metadata
        // guard (they list lang+en) — regression coverage for the shape
        let m = model("melo-zh_en-melo-tts", "zh", "CN");
        assert!(default_bundle_for_model(&m).is_none());
        let m = model("kokoro-zh_en-multi-lang", "zh", "CN");
        assert!(default_bundle_for_model(&m).is_none());
        // the real matcha-fa_en-khadijah lists fa+en; the synthetic
        // single-fa shape below isolates the ID check: no fa rows exist,
        // so without the id check this would still be None — it is the
        // de_en case underneath that makes the id branch decisive
        let m = model("matcha-fa_en-khadijah", "fa", "IR");
        assert!(default_bundle_for_model(&m).is_none());
        // DECISIVE id-check case: compound id + single language that HAS
        // rows — only is_bilingual_en_compound excludes this. If this
        // assertion is removed, delete the id check in
        // default_bundle_for_model and the suite stays green (mutation
        // hole); this fixture is what pins the branch.
        let m = model("piper-de_en-hybrid", "de", "DE");
        assert!(default_bundle_for_model(&m).is_none());
        // no false positive: `_en` followed by a letter is not a compound
        // (mms_eng's registry lang_code is "eng", ISO 639-2/B — which
        // also must NOT alias to a hypothetical "en" row: primary-subtag
        // matching is exact, not prefix)
        let m = model("mms_eng", "eng", "US");
        assert!(default_bundle_for_model(&m).is_none());
        assert!(bundles_for_language("eng").is_empty());
    }

    #[test]
    fn multilingual_non_compound_models_resolve_none() {
        // supertonic-3-multilingual lists 31 languages; with German first
        // it must STILL resolve None — a German-only front-end on a
        // 31-language voice is the wrong-bundle failure this module
        // exists to prevent
        let mut m = model("supertonic-3-multilingual", "de", "DE");
        m.language.push(SherpaLanguage {
            lang_code: "en".to_string(),
            language_name: "English".to_string(),
            country: "US".to_string(),
        });
        assert!(default_bundle_for_model(&m).is_none());
    }

    #[test]
    fn english_and_unknown_languages_resolve_correctly() {
        // English now has a validated row (the codepoints migration)
        let m = model("piper-en_US-amy-low", "en", "US");
        let b = default_bundle_for_model(&m).expect("english resolves");
        assert_eq!((b.key, b.archive), ("eng-US", Archive::Expanded));
        // Polish resolves since the batch-1 flips
        let m = model("piper-pl_PL-gosia-medium", "pl", "PL");
        let b = default_bundle_for_model(&m).expect("polish resolves");
        assert_eq!((b.key, b.archive), ("pol", Archive::Expanded));
        // Hungarian flipped in batch-2 (closed-compound normalizer)
        let m = model("piper-hu_HU-berta-medium", "hu", "HU");
        let b = default_bundle_for_model(&m).expect("hungarian resolves");
        assert_eq!((b.key, b.archive), ("hu", Archive::Base));
        // Norwegian routes to the expanded nob bundle (not base no)
        let m = model("piper-no_NO-talesyntese-medium", "no", "NO");
        let b = default_bundle_for_model(&m).expect("norwegian resolves");
        assert_eq!((b.key, b.archive), ("nob", Archive::Expanded));
        // #100 variant routing: the registry country picks the
        // phoneme variant the voice actually speaks
        let m = model("piper-es_MX-claude-high", "es", "MX");
        let b = default_bundle_for_model(&m).expect("es_MX resolves");
        assert_eq!((b.key, b.region), ("spa-LatAm", Some("MX")));
        let m = model("piper-es_AR-daniela-high", "es", "AR");
        let b = default_bundle_for_model(&m).expect("es_AR resolves");
        assert_eq!((b.key, b.region), ("spa-LatAm", Some("AR")));
        let m = model("piper-es_ES-sharvard-medium", "es", "ES");
        let b = default_bundle_for_model(&m).expect("es_ES resolves");
        assert_eq!((b.key, b.region), ("spa-ES", None));
        let m = model("piper-pt_PT-dii-high", "pt", "PT");
        let b = default_bundle_for_model(&m).expect("pt_PT resolves");
        assert_eq!((b.key, b.region), ("por-PT", Some("PT")));
        let m = model("piper-pt_BR-faber-medium", "pt", "BR");
        let b = default_bundle_for_model(&m).expect("pt_BR resolves");
        assert_eq!((b.key, b.region), ("por-BR", None));
        let m = model("piper-en_GB-cori-medium", "en", "GB");
        let b = default_bundle_for_model(&m).expect("en_GB resolves");
        assert_eq!((b.key, b.region), ("en-GB", Some("GB")));
        let m = model("piper-en_US-amy-low", "en", "US");
        let b = default_bundle_for_model(&m).expect("en_US resolves");
        assert_eq!((b.key, b.region), ("eng-US", None));
        // an empty/missing country falls back to the regionless default
        let m = model("piper-es-claude-high", "es", "");
        let b = default_bundle_for_model(&m).expect("regionless es resolves");
        assert_eq!(b.key, "spa-ES");
        // country normalization: whitespace + case
        let m = model("piper-es-claude-high", "es", " mx ");
        let b = default_bundle_for_model(&m).expect("messy es_MX resolves");
        assert_eq!(b.key, "spa-LatAm");
        // duplicate same-country entries are one country, not a conflict
        let mut m = model("some-es-multi", "es", "");
        m.language.push(SherpaLanguage {
            lang_code: "es".into(),
            language_name: "es".into(),
            country: "MX".into(),
        });
        m.language[0].country = "MX".into();
        let b = default_bundle_for_model(&m).expect("same-country multi-entry resolves");
        assert_eq!(b.key, "spa-LatAm");
        // Croatian stays out (multi-char <BOS> tokens, #108)
        let m = model("coqui-hr-cv", "hr", "HR");
        assert!(default_bundle_for_model(&m).is_none());
        // a locale with no bundle anywhere (fake code: every real
        // single-language vits locale in the registry has data now)
        let m = model("some-zz_ZZ-voice", "zz", "ZZ");
        assert!(default_bundle_for_model(&m).is_none());
    }

    #[test]
    fn no_language_metadata_resolves_none() {
        let mut m = model("piper-de_DE-thorsten-medium", "de", "DE");
        m.language.clear();
        assert!(default_bundle_for_model(&m).is_none());
    }

    #[test]
    fn primary_subtag_matching_is_tolerant() {
        // bare code (registry), region form, underscore form, casing
        for code in ["de", "de-DE", "de_DE", "DE"] {
            assert_eq!(
                bundles_for_language(code).len(),
                2,
                "lang_code {code:?} should resolve to the German rows"
            );
        }
        // primary subtag only: a pt-BR voice must not match a "pt" row
        // (none ships yet — the assertion documents the semantics)
        assert_eq!(primary_subtag("pt-BR"), "pt");
        assert_eq!(primary_subtag(""), "");
        // whitespace-only codes resolve nothing
        assert!(bundles_for_language("   ").is_empty());
    }

    /// The full pinned registry, the same convention as
    /// `test_lexicon_gate_against_full_registry`: pins the resolution
    /// contract against the real corpus (1780 models) so a registry bump
    /// that introduces a multilingual German voice (or a new compound
    /// spelling) fails here instead of surprising a user.
    #[test]
    fn resolution_against_full_registry() {
        // English vits models now resolve to the en bundle row
        let mut de_single = 0;
        for (id, m) in sherpa_onnx_models::models() {
            let info = registry_info(id, m);
            let resolved = default_bundle_for_model(&info);
            let single_enabled = info.language.len() == 1
                && VALIDATED_FLEET.contains(&primary_subtag(&info.language[0].lang_code).as_str())
                && !crate::sherpaonnx_engine::is_bilingual_en_compound(&id.to_ascii_lowercase());
            if single_enabled {
                de_single += 1;
                assert_resolved_row(
                    resolved.expect("single-language enabled model resolves"),
                    id,
                );
            } else if let Some(row) = resolved {
                // Unvalidated rows (ku, pre-bake-off) resolve for
                // front-end activation by presence, but must neither
                // count as validated fleet nor pass the download gate.
                assert!(
                    !row.validated,
                    "id {id} resolved to a validated row outside the fleet"
                );
                assert!(
                    !g2p_enabled_for(&info),
                    "id {id}: unvalidated row passed the download gate"
                );
            }
        }
        // the validated-locale fleets (batch-1 flips added
        // ca/cs/da/nl/pl/sk/sl/sv; batch-2 added af cy eu hu is ka
        // kk ko lb lv ml ne no sq sr uk). Resolution is NOT
        // family-gated — the engine's compat-lexicon pin covers the
        // vits-family subset separately. Review on registry bumps.
        assert_eq!(
            de_single, EXPECTED_ENABLED_SINGLE,
            "validated-locale single-language model count moved"
        );
    }

    /// A registry model shaped as a [`SherpaModelInfo`] for
    /// resolution tests.
    fn registry_info(id: &str, m: &sherpa_onnx_models::ModelInfo) -> SherpaModelInfo {
        SherpaModelInfo {
            id: id.to_string(),
            model_type: m.model_type.clone(),
            engines: String::new(),
            name: String::new(),
            language: m
                .language
                .iter()
                .map(|l| SherpaLanguage {
                    lang_code: l.lang_code.clone(),
                    language_name: l.language_name.clone(),
                    country: l.country.clone(),
                })
                .collect(),
            sample_rate: m.sample_rate,
            num_speakers: m.num_speakers,
            quality: String::new(),
            url: String::new(),
            compression: false,
            filesize_mb: 0.0,
            license: String::new(),
            license_url: String::new(),
            voice_names: std::collections::BTreeMap::default(),
            g2p_bundle: m.g2p_bundle.clone(),
        }
    }

    /// Assert a resolved default row pairs each archive with a key
    /// that belongs to it (the archive trap, stated per-row).
    fn assert_resolved_row(b: &LangBundle, id: &str) {
        assert!(
            matches!(
                (b.key, b.archive),
                (
                    "deu"
                        | "eng-US"
                        | "fra"
                        | "spa-ES"
                        | "por-BR"
                        | "ita"
                        | "dan"
                        | "nld"
                        | "pol"
                        | "slk"
                        | "slv"
                        | "swe"
                        | "isl"
                        | "nob"
                        | "spa-LatAm"
                        | "por-PT"
                        | "ara"
                        | "hin"
                        | "tur"
                        | "fin"
                        | "ell"
                        | "ron"
                        | "ind"
                        | "urd"
                        | "ben-Rarh",
                    Archive::Expanded
                ) | (
                    "ru" | "ca"
                        | "cs"
                        | "af"
                        | "cy"
                        | "eu"
                        | "hu"
                        | "ka"
                        | "kk"
                        | "ko"
                        | "lb"
                        | "lv"
                        | "ml"
                        | "ne"
                        | "sq"
                        | "sr"
                        | "uk"
                        | "en-GB"
                        | "fa"
                        | "sw",
                    Archive::Base
                )
            ),
            "id {id}"
        );
    }

    #[test]
    fn allowlist_rows_match_their_archive_key_pairs() {
        // the archive trap, stated as data: each key must belong to its
        // named archive (de↔base, deu/eng-US↔expanded). If a row ever
        // pairs a key with the wrong archive, fetch would silently
        // resolve the other bundle via bcp47 matching.
        for b in LANG_BUNDLES {
            match b.archive {
                Archive::Base => {
                    assert!(
                        matches!(
                            b.key,
                            "de" | "ru"
                                | "ca"
                                | "cs"
                                | "af"
                                | "cy"
                                | "eu"
                                | "hu"
                                | "ka"
                                | "kk"
                                | "ko"
                                | "lb"
                                | "lv"
                                | "ku"
                                | "tn"
                                | "vi"
                                | "lt"
                                | "gu"
                                | "ml"
                                | "ne"
                                | "sq"
                                | "sr"
                                | "uk"
                                | "en-GB"
                                | "fa"
                                | "sw"
                        ),
                        "{}",
                        b.key
                    );
                }
                Archive::Expanded => assert!(
                    matches!(
                        b.key,
                        "deu"
                            | "eng-US"
                            | "fra"
                            | "spa-ES"
                            | "por-BR"
                            | "ita"
                            | "dan"
                            | "nld"
                            | "pol"
                            | "slk"
                            | "slv"
                            | "swe"
                            | "isl"
                            | "nob"
                            | "spa-LatAm"
                            | "por-PT"
                            | "ara"
                            | "hin"
                            | "tur"
                            | "fin"
                            | "ell"
                            | "ron"
                            | "ind"
                            | "urd"
                            | "ben-Rarh"
                    ),
                    "{}",
                    b.key
                ),
            }
            assert_eq!(primary_subtag(b.bcp47), b.bcp47, "rows use minimal tags");
        }
    }
}
