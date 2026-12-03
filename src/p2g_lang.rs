//! BCP-47 → ByT5 model tag resolution for the P2G respeller (#109).
//!
//! The ByT5 models use internal tags (ISO 639-3 with variety suffixes:
//! `eng-US`, `eng-UK`, `deu`, `fra`, … — 264 tags). The wrapper's
//! engines and voices carry BCP-47 tags. This module maps between
//! them, so the factory can pass the right orthography to the model.
//!
//! The authoritative mapping is voicegarden-lexicons `langs.json`
//! (264 tags). This table embeds the mappings for the locales the
//! wrapper's engines actually serve; the full table can be loaded at
//! runtime from a `p2gLangMap` credential when the voicegarden
//! manifest is available. Unknown locales fall back to the ISO 639-3
//! code derived from the BCP-47 primary subtag.

/// Map a BCP-47 tag to the ByT5 model's internal tag.
///
/// The model's tags are ISO 639-3 codes with optional variety
/// suffixes (`eng-US`, `eng-UK`, `spa-LatAm`, `por-BR`, …). The
/// mapping handles:
/// - direct table entries (the common cases, embedded from langs.json)
/// - BCP-47 → ISO 639-3 via the primary subtag (the fallback)
/// - region varieties (`en-GB` → `eng-UK`, `pt-BR` → `por-BR`, …)
#[must_use]
pub fn bcp47_to_model_tag(bcp47: &str) -> String {
    let tag = bcp47.trim();
    if tag.is_empty() {
        return String::new();
    }
    // Direct table lookups (the common wrapper locales)
    if let Some(mapped) = direct_map(tag) {
        return mapped.to_string();
    }
    // Region handling: try lang-REGION → variety tag
    let parts: Vec<&str> = tag.split('-').collect();
    let lang = parts[0].to_lowercase();
    if parts.len() >= 2 {
        let region = parts[1].to_uppercase();
        if let Some(mapped) = region_map(&lang, &region) {
            return mapped.to_string();
        }
    }
    // Fallback: BCP-47 primary → ISO 639-3 (the 1:1 cases)
    if let Some(iso) = iso639_1_to_3(&lang) {
        return iso.to_string();
    }
    // The tag might already be ISO 639-3
    if (3..=4).contains(&lang.len()) && lang.chars().all(char::is_alphabetic) {
        return lang;
    }
    String::new()
}

/// Direct mappings for the wrapper's most-served locales.
fn direct_map(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "en" | "en-US" => "eng-US",
        "en-GB" | "en-UK" => "eng-UK",
        "en-AU" => "eng-AU",
        "en-CA" => "eng-CA",
        "en-IN" => "eng-IN",
        "en-IE" => "eng-IE",
        "en-NZ" => "eng-NZ",
        "en-SG" => "eng-SG",
        "en-ZA" => "eng-ZA",
        "en-Scotland" => "eng-Scotland",
        "de" | "de-DE" | "de-AT" | "de-CH" => "deu",
        "fr" | "fr-FR" | "fr-CA" => "fra",
        "es" | "es-ES" => "spa-ES",
        "es-MX" | "es-AR" | "es-419" => "spa-LatAm",
        "it" | "it-IT" => "ita",
        "pt" | "pt-PT" => "por-PT",
        "pt-BR" => "por-BR",
        "ru" | "ru-RU" => "rus",
        "ja" | "ja-JP" => "jpn",
        "zh" | "zh-CN" | "zh-Hans" => "cmn",
        "zh-TW" | "zh-Hant" => "nan", // Min Nan for traditional; cmn is the default
        "yue" | "zh-HK" | "zh-yue" => "yue",
        "ko" | "ko-KR" => "kor",
        "hi" | "hi-IN" => "hin",
        "nl" | "nl-NL" => "nld",
        "pl" | "pl-PL" => "pol",
        "sv" | "sv-SE" => "swe",
        "tr" | "tr-TR" => "tur",
        "vi" | "vi-VN" => "vie",
        "ar" | "ar-SA" => "ara",
        "cs" | "cs-CZ" => "ces",
        "da" | "da-DK" => "dan",
        "el" | "el-GR" => "ell",
        "fi" | "fi-FI" => "fin",
        "he" | "he-IL" => "heb",
        "hu" | "hu-HU" => "hun",
        "id" | "id-ID" => "ind",
        "no" | "nb" | "nb-NO" => "nob",
        "nn" | "nn-NO" => "nno",
        "ro" | "ro-RO" => "ron",
        "sk" | "sk-SK" => "slk",
        "sl" | "sl-SI" => "slv",
        "uk" | "uk-UA" => "ukr",
        "bg" | "bg-BG" => "bul",
        "ca" | "ca-ES" => "cat",
        "is" | "is-IS" => "isl",
        "lv" | "lv-LV" => "lav",
        "lt" | "lt-LT" => "lit",
        "et" | "et-EE" => "est",
        "fa" | "fa-IR" => "fas",
        "th" | "th-TH" => "tha",
        "sw" | "sw-KE" => "swa",
        "tn-ZA" => "tsn",
        "ne" | "ne-NP" => "nep",
        "kk" | "kk-KZ" => "kaz",
        "ku" | "ku-TR" => "kur",
        _ => return None,
    })
}

/// Region variety mappings the direct table doesn't carry.
fn region_map(lang: &str, region: &str) -> Option<&'static str> {
    Some(match (lang, region) {
        ("en", "GB" | "UK") => "eng-UK",
        ("en", "AU") => "eng-AU",
        ("en", "CA") => "eng-CA",
        ("en", "IN") => "eng-IN",
        ("en", "IE") => "eng-IE",
        ("en", "NZ") => "eng-NZ",
        ("en", "SG") => "eng-SG",
        ("en", "ZA") => "eng-ZA",
        ("es", "MX" | "AR" | "419") => "spa-LatAm",
        ("pt", "BR") => "por-BR",
        ("zh", "TW" | "HK") => "nan",
        _ => return None,
    })
}

/// ISO 639-1 (2-letter) → ISO 639-3 for the common locales.
fn iso639_1_to_3(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "en" => "eng",
        "de" => "deu",
        "fr" => "fra",
        "es" => "spa",
        "it" => "ita",
        "pt" => "por",
        "ru" => "rus",
        "ja" => "jpn",
        "zh" => "cmn",
        "ko" => "kor",
        "hi" => "hin",
        "nl" => "nld",
        "pl" => "pol",
        "sv" => "swe",
        "tr" => "tur",
        "vi" => "vie",
        "ar" => "ara",
        "cs" => "ces",
        "da" => "dan",
        "el" => "ell",
        "fi" => "fin",
        "he" => "heb",
        "hu" => "hun",
        "id" => "ind",
        "no" => "nor",
        "ro" => "ron",
        "sk" => "slk",
        "uk" => "ukr",
        "bg" => "bul",
        "ca" => "cat",
        "is" => "isl",
        "lv" => "lav",
        "lt" => "lit",
        "et" => "est",
        "fa" => "fas",
        "th" => "tha",
        "sw" => "swa",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_locales_map() {
        assert_eq!(bcp47_to_model_tag("en"), "eng-US");
        assert_eq!(bcp47_to_model_tag("en-US"), "eng-US");
        assert_eq!(bcp47_to_model_tag("en-GB"), "eng-UK");
        assert_eq!(bcp47_to_model_tag("de"), "deu");
        assert_eq!(bcp47_to_model_tag("fr-FR"), "fra");
        assert_eq!(bcp47_to_model_tag("zh"), "cmn");
        assert_eq!(bcp47_to_model_tag("zh-TW"), "nan");
        assert_eq!(bcp47_to_model_tag("yue"), "yue");
        assert_eq!(bcp47_to_model_tag("pt-BR"), "por-BR");
        assert_eq!(bcp47_to_model_tag("es-MX"), "spa-LatAm");
    }

    #[test]
    fn iso639_3_passthrough() {
        assert_eq!(bcp47_to_model_tag("deu"), "deu");
        assert_eq!(bcp47_to_model_tag("eng"), "eng"); // not a direct-map key; passes through as ISO 639-3
        assert_eq!(bcp47_to_model_tag("zzz"), "zzz"); // unknown 3-letter passes through
    }

    #[test]
    fn empty_and_invalid() {
        assert_eq!(bcp47_to_model_tag(""), "");
        assert_eq!(bcp47_to_model_tag("x"), "");
    }
}
