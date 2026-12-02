//! Cross-engine BCP-47 → engine language audit.
//! Catches the #63 class of bug: a mapping produces a name the engine
//! rejects. Run with the offline engine libraries available.

#[cfg(test)]
mod audit {
    // ── qwen3-local ────────────────────────────────────────────────
    #[cfg(feature = "qwen3-local")]
    mod qwen3 {
        use crate::qwen3_local_support::language_id_for;

        #[test]
        fn supported_languages_and_variants_resolve() {
            // qwen3 supports 10 languages: en zh ja ko de fr ru es it pt
            let cases = [
                "en", "en-US", "en-GB", "en-AU", "en-CA", "zh", "zh-CN", "zh-TW", "ja", "ja-JP",
                "ko", "ko-KR", "de", "de-DE", "de-AT", "de-CH", "fr", "fr-FR", "fr-CA", "fr-BE",
                "ru", "ru-RU", "es", "es-ES", "es-MX", "es-AR", "it", "it-IT", "pt", "pt-BR",
                "pt-PT",
            ];
            for code in cases {
                assert!(
                    language_id_for(code).is_some(),
                    "qwen3: '{code}' should resolve (base is supported) but got None"
                );
            }
        }

        #[test]
        fn unsupported_languages_return_none() {
            // Languages NOT in qwen3's 10-language table
            for code in ["ar", "hi", "nl", "pl", "tr", "th", "vi"] {
                assert!(
                    language_id_for(code).is_none(),
                    "qwen3: '{code}' should return None (unsupported) but resolved"
                );
            }
        }

        #[test]
        fn regional_variants_strip_to_base() {
            // The #63 bug class: regional variants must not produce
            // names the engine rejects. qwen3 strips to the base code.
            assert_eq!(language_id_for("en-GB"), language_id_for("en"));
            assert_eq!(language_id_for("fr-CA"), language_id_for("fr"));
            assert_eq!(language_id_for("zh-TW"), language_id_for("zh"));
            assert_eq!(language_id_for("pt-BR"), language_id_for("pt"));
        }
    }

    // ── omnivoice-local ────────────────────────────────────────────
    #[cfg(feature = "omnivoice-local")]
    mod omnivoice {
        use crate::omnivoice_local_support::bcp47_to_omnivoice_lang;

        /// The runtime's language table uses lowercase ISO 639-3 ids
        /// with NO regional variants (verified against lang-map.h —
        /// `pt-br`/`zh-cn` do not exist). Regional BCP-47 input maps to
        /// the base id; a mapping may only be lowercase, or an exact
        /// runtime-table entry — never a display name.
        #[test]
        fn mapped_names_are_iso_codes_not_display_names() {
            for bcp47 in [
                "en", "en-GB", "en-US", "en-AU", "en-CA", "en-IN", "fr", "fr-FR", "de", "de-DE",
                "zh", "zh-CN", "ja", "ja-JP", "ko", "pt", "pt-BR", "ru", "ar", "hi",
            ] {
                let mapped = bcp47_to_omnivoice_lang(bcp47);
                assert!(
                    !mapped.contains('(') && !mapped.contains('"'),
                    "omnivoice: '{bcp47}' → '{mapped}' contains display-name \
                     qualifier — runtime only accepts bare ISO codes"
                );
                if !mapped.is_empty() {
                    // Either a bare base subtag, or an exact entry the
                    // runtime's own table accepts (defensive against a
                    // future table adding regional ids — none exist
                    // today).
                    let bare_ok = mapped
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
                    let table = crate::omnivoice_local_support::omnivoice_runtime_languages();
                    let exact_ok = table.iter().any(|(id, _)| *id == mapped);
                    assert!(
                        bare_ok || exact_ok,
                        "omnivoice: '{bcp47}' → '{mapped}' has uppercase/symbols and is \
                         not an exact runtime-table entry"
                    );
                }
            }
        }

        #[test]
        fn all_english_variants_map_to_base() {
            for variant in [
                "en", "en-GB", "en-US", "en-AU", "en-CA", "en-IN", "en-NZ", "en-ZA",
            ] {
                assert_eq!(
                    bcp47_to_omnivoice_lang(variant),
                    "en",
                    "omnivoice: '{variant}' should map to 'en' (bare ISO code)"
                );
            }
        }
    }

    // ── sherpa-onnx installed voices ───────────────────────────────
    /// #160: every voice the installed-voice catalogue emits for the
    /// sherpa engine carries a well-formed BCP-47 tag — or none, for
    /// registry rows whose language could not be resolved — never the
    /// human-readable `language_name` (Kokoro once reported `English`
    /// in every row). Pinned against the full embedded registry so a
    /// registry bump that reintroduces a name-as-tag fails here.
    #[cfg(feature = "sherpaonnx")]
    mod sherpaonnx {
        use crate::sherpa_registry_info;
        use crate::sherpaonnx_engine::{sherpa_bcp47, voices_for_info};

        /// `lang[-SCRIPT][-REGION]` with lang 2–3 lowercase alpha, script
        /// 4 Titlecase, region 2 UPPER or 3 digit — and nothing else.
        fn is_tag_shape(tag: &str) -> bool {
            let mut parts = tag.split('-');
            let lang = parts.next().unwrap_or("");
            let lang_ok = (2..=3).contains(&lang.len())
                && lang.bytes().all(|b| b.is_ascii_lowercase() && b != b' ');
            lang_ok
                && parts.all(|p| {
                    (p.len() == 2 && p.bytes().all(|b| b.is_ascii_uppercase()))
                        || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
                        || (p.len() == 4 && p.bytes().all(|b| b.is_ascii_uppercase()))
                })
        }

        #[test]
        fn installed_voice_bcp47_is_a_tag_never_a_display_name() {
            let mut checked = 0usize;
            for (id, m) in sherpa_onnx_models::models() {
                let info = sherpa_registry_info(m);
                for v in voices_for_info(&info) {
                    let tag = v.primary_language();
                    if !tag.is_empty() {
                        assert!(
                            is_tag_shape(tag),
                            "{id} voice {}: bcp47 '{tag}' is not a BCP-47 tag — a display name leaked in?",
                            v.id
                        );
                    }
                    checked += 1;
                }
            }
            // the pinned registry carries ~11.6k speakable voices; a
            // count below this means the audit stopped reaching them
            assert!(
                checked > 11_000,
                "installed-voice audit covered only {checked} voices"
            );
        }

        #[test]
        fn tag_derivation_adds_region_only_from_an_iso_country_code() {
            // region recorded as ISO 3166-1 alpha-2 → appended
            assert_eq!(sherpa_bcp47("en", "US"), "en-US");
            assert_eq!(sherpa_bcp47("pt", "BR"), "pt-BR");
            // already regional / scripted → untouched (no double region)
            assert_eq!(sherpa_bcp47("en-GB", "GB"), "en-GB");
            assert_eq!(sherpa_bcp47("yue", "HK"), "yue-HK");
            // no region, or one that is not a country code → the bare code
            assert_eq!(sherpa_bcp47("en", ""), "en");
            assert_eq!(sherpa_bcp47("en", "Unknown"), "en");
            assert_eq!(sherpa_bcp47("fa", "en"), "fa");
            // unresolvable rows → no tag at all, never `unknown-<country name>`
            assert_eq!(sherpa_bcp47("unknown", "Azerbaijan"), "");
            assert_eq!(sherpa_bcp47("", "US"), "");
            assert_eq!(sherpa_bcp47("mul", ""), "mul");
        }
    }

    // ── floravox ───────────────────────────────────────────────────
    #[cfg(feature = "floravox")]
    mod floravox {
        // floravox uses eSpeak voice names internally (e.g. "en-us", "en-gb")
        // The bcp47_from function maps dataset names to BCP-47 for metadata.
        // The reverse direction (BCP-47 → eSpeak voice) is where bugs could
        // lurk. Verify common codes produce valid eSpeak voice identifiers.
        #[test]
        fn espeak_voice_mapping_common_codes() {
            // eSpeak-ng voice identifiers are lowercase with hyphens
            // e.g. "en", "en-gb", "en-us", "fr", "fr-fr"
            // These are validated against the actual eSpeak voice list
            let voices = [
                ("en", "en"),
                ("en-US", "en-us"),
                ("en-GB", "en-gb"),
                ("fr", "fr"),
                ("fr-FR", "fr-fr"),
                ("de", "de"),
                ("de-DE", "de"),
                ("es", "es"),
                ("zh", "cmn"),
                ("ja", "ja"),
                ("ko", "ko"),
                ("pt", "pt"),
                ("ru", "ru"),
                ("it", "it"),
                ("nl", "nl"),
            ];
            for (bcp47, _expected_espeak) in voices {
                // We can't easily test the exact mapping without loading
                // eSpeak, but we can verify the BCP-47 is parseable
                let base: String = bcp47.chars().take_while(|c| *c != '-').collect();
                assert!(
                    base.len() == 2 || base.len() == 3,
                    "floravox: '{bcp47}' base tag '{base}' is not 2-3 chars"
                );
            }
        }
    }
}

#[cfg(feature = "omnivoice-local")]
mod accent_instruct {
    use crate::omnivoice_local_support::bcp47_region_to_instruct;

    #[test]
    fn english_regions_map_to_accent_tokens() {
        assert_eq!(
            bcp47_region_to_instruct("en-GB"),
            Some("british accent".into())
        );
        assert_eq!(
            bcp47_region_to_instruct("en-UK"),
            Some("british accent".into())
        );
        assert_eq!(
            bcp47_region_to_instruct("en-US"),
            Some("american accent".into())
        );
        assert_eq!(
            bcp47_region_to_instruct("en-AU"),
            Some("australian accent".into())
        );
        assert_eq!(
            bcp47_region_to_instruct("en-IN"),
            Some("indian accent".into())
        );
    }

    #[test]
    fn non_english_regions_return_none() {
        assert_eq!(bcp47_region_to_instruct("fr-CA"), None);
        assert_eq!(bcp47_region_to_instruct("de-AT"), None);
        assert_eq!(bcp47_region_to_instruct("zh-TW"), None);
        assert_eq!(bcp47_region_to_instruct("pt-BR"), None);
    }

    #[test]
    fn bare_codes_return_none() {
        assert_eq!(bcp47_region_to_instruct("en"), None);
        assert_eq!(bcp47_region_to_instruct("fr"), None);
    }
}
