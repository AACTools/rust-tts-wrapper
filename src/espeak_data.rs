//! eSpeak NG base-data provisioning + voicegarden-lexicon dictionary
//! overlay for the native engine (feature `espeak-ng`).
//!
//! Two halves:
//!
//! 1. **Base data** ([`provision_base_data`]): the upstream
//!    espeak-ng-rs release ships per-file checksummed data
//!    (`manifest.json` + `SHA256SUMS` + `espeak-ng-data.tar.gz`).
//!    We download the full set, verify it against the release
//!    `SHA256SUMS`, and extract it under the lexicon cache
//!    (`<cache>/espeak-ng-data/`). The data is GPL-3.0-or-later and
//!    is *loaded separately* — never linked into the binary, so the
//!    MIT OR Apache-2.0 library posture is unchanged.
//!
//! 2. **Lexicon overlay** ([`ensure_lexicon_dict_overlay`]): when a
//!    provisioned voicegarden-lexicons bundle ships an
//!    `<key>_list` dictsource wordlist (voicegarden-lexicons#19),
//!    compile it against the base data's phoneme table
//!    (`dictionary::compile_dictionary`, the same entry the CLI's
//!    `--compile` uses) and register the resulting `<code>_dict`
//!    bytes with `espeak_ng::vfs` ahead of the on-disk dictionary.
//!    Compiled bytes are cached in the bundle dir, keyed by a stamp
//!    over (list, rules, phondata, phontab, phonindex). Any failure
//!    logs once (throttled retries) and leaves synthesis on the
//!    upstream dictionary — never breaks synthesis. Once an overlay
//!    has registered in a process it stays in effect for that
//!    process (VFS registrations are append-only).

use crate::local_models::install::{extract_into, fetch_or_reuse, HttpFetch, UreqFetcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const RELEASE_BASE: &str = "https://github.com/eugenehp/espeak-ng-rs/releases/latest/download";
const FULL_ARCHIVE: &str = "espeak-ng-data.tar.gz";
const SUMS_NAME: &str = "SHA256SUMS";
const META_MANIFEST_NAME: &str = "manifest.json";
const STAMP_NAME: &str = ".provision.json";
const DATA_DIR_NAME: &str = "espeak-ng-data";

/// The voicegarden lexicon cache root — same resolution as the
/// sherpa path (`VOICEGARDEN_LEXICON_DIR`, then the platform cache
/// dir, then a cwd-relative fallback), so bundles provisioned for
/// sherpa voices are found here too.
/// (Duplicated rather than shared: `sherpa_lexicon` is gated on the
/// `sherpaonnx` feature, this module must work in espeak-only builds.
/// Keep the iOS branch in sync with it — see #138: the iOS
/// data-container root rejects the `.voicegarden` dot-directory on
/// hardware, so `Library/Caches/voicegarden-lexicons` is the default
/// there, and both features must agree on one cache root.)
#[must_use]
pub fn lexicon_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("VOICEGARDEN_LEXICON_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match home {
        Some(h) => {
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

/// The provisioned base-data dir, when present and shaped like a
/// data directory (has `phondata`).
#[must_use]
pub fn provisioned_base_dir() -> Option<PathBuf> {
    let dir = lexicon_cache_dir().join(DATA_DIR_NAME);
    dir.join("phondata").is_file().then_some(dir)
}

/// Resolve the eSpeak NG data directory to load.
///
/// Precedence: an explicit `explicit` path, then the `ESPEAK_DATA_PATH`
/// environment override honoured by the `espeak-ng` crate, then the
/// base data provisioned by [`provision_base_data`], then the
/// `espeak-ng` crate's default search. If the chosen path contains an
/// `espeak-ng-data/` subdirectory instead of `lang/`, the subdirectory
/// is used.
#[must_use]
pub fn resolve_data_dir(explicit: Option<&Path>) -> PathBuf {
    let mut dir = if let Some(path) = explicit {
        path.to_path_buf()
    } else if std::env::var_os("ESPEAK_DATA_PATH").is_some() {
        PathBuf::from(espeak_ng::translate::default_data_dir())
    } else {
        provisioned_base_dir()
            .unwrap_or_else(|| PathBuf::from(espeak_ng::translate::default_data_dir()))
    };
    if !dir.join("lang").is_dir() && dir.join("espeak-ng-data/lang").is_dir() {
        dir.push("espeak-ng-data");
    }
    dir
}

fn noop_progress(_: f64, _: &str) {}
fn never_cancel() -> bool {
    false
}

/// Small-text GET (manifests, sums) through the shared fetcher.
fn fetch_text(url: &str) -> Result<String, String> {
    let mut buf: Vec<u8> = Vec::new();
    UreqFetcher
        .get_range(url, 0, &mut |chunk| {
            buf.extend_from_slice(chunk);
            Ok(())
        })
        .map_err(|e| format!("GET {url}: {e}"))?;
    String::from_utf8(buf).map_err(|e| format!("{url} is not UTF-8: {e}"))
}

/// Content-Length via HEAD (progress hint only; 0 = unknown).
/// 60 s idle timeout like the shared installer agent — a dead peer
/// must not hang provisioning before the download even starts.
fn content_length(url: &str) -> u64 {
    ureq::AgentBuilder::new()
        .timeout_read(std::time::Duration::from_secs(60))
        .build()
        .head(url)
        .set("User-Agent", crate::local_models::install::HTTP_USER_AGENT)
        .call()
        .ok()
        .and_then(|r| {
            r.header("Content-Length")
                .and_then(|v| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

/// The expected sha256 for `name` from a `SHA256SUMS` body.
fn sums_lookup(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let (hash, file) = (parts.next()?, parts.next()?);
        (file == name).then(|| hash.to_string())
    })
}

/// Read the provision stamp (`{version, archive_sha256}`), if any.
fn read_stamp(base: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(base.join(STAMP_NAME)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        value.get("version")?.as_str()?.to_string(),
        value.get("archive_sha256")?.as_str()?.to_string(),
    ))
}

fn stamp_matches(base: &Path, version: &str, archive_sha256: &str) -> bool {
    base.join("phondata").is_file()
        && read_stamp(base).is_some_and(|(v, s)| v == version && s == archive_sha256)
}

/// Does the provisioned base dir carry a parseable provision stamp
/// (the offline `tts_espeak_data_provisioned` predicate — no
/// network comparison against the current release)? Hand-placed
/// data without a stamp is usable by the engine but does not count
/// as provisioned.
pub(crate) fn base_data_stamp_present() -> bool {
    provisioned_base_dir().is_some_and(|dir| read_stamp(&dir).is_some())
}

/// Provision the upstream eSpeak NG base data into the lexicon
/// cache and return its directory. A stamp-verified copy already
/// present is reused without downloading the archive again (the
/// small manifest/sums are re-fetched each call to notice updates).
/// Serialized with the model installers' process-wide lock, and
/// swapped in atomically — a failed or interrupted provision never
/// destroys a previously-good copy.
///
/// # Errors
/// One-line message (network, checksum, extract, layout, busy).
pub fn provision_base_data() -> Result<PathBuf, String> {
    crate::local_models::install::with_install_lock(provision_locked).map_err(|e| format!("{e}"))?
}

fn provision_locked() -> Result<PathBuf, String> {
    let cache = lexicon_cache_dir();
    let base = cache.join(DATA_DIR_NAME);

    let sums = fetch_text(&format!("{RELEASE_BASE}/{SUMS_NAME}"))?;
    let archive_sha = sums_lookup(&sums, FULL_ARCHIVE)
        .ok_or_else(|| format!("{SUMS_NAME} has no {FULL_ARCHIVE}"))?;
    let manifest_text = fetch_text(&format!("{RELEASE_BASE}/{META_MANIFEST_NAME}"))?;
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).map_err(|e| format!("manifest: {e}"))?;
    let version = manifest
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    if stamp_matches(&base, &version, &archive_sha) {
        return Ok(base);
    }

    std::fs::create_dir_all(&cache).map_err(|e| format!("create {}: {e}", cache.display()))?;
    let fetcher = UreqFetcher;
    let archive_url = format!("{RELEASE_BASE}/{FULL_ARCHIVE}");
    let part = cache.join(format!(".{FULL_ARCHIVE}.part"));
    let staging_file = cache.join(FULL_ARCHIVE);
    fetch_or_reuse(
        &fetcher,
        &archive_url,
        &archive_sha,
        &part,
        &staging_file,
        content_length(&archive_url),
        &noop_progress,
        &never_cancel,
    )
    .map_err(|e| format!("download {FULL_ARCHIVE}: {e}"))?;

    // Extract beside the destination, stamp it, then atomically
    // swap it in (old copy set aside + restored on swap failure) —
    // a crash or error mid-provision never leaves a half-populated
    // or missing base dir, and the staging tree is always cleaned.
    let tmp = cache.join(format!(".{DATA_DIR_NAME}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let swapped = (|| {
        let kind = crate::local_models::install::archive_kind(&staging_file)
            .map_err(|e| format!("archive kind: {e}"))?;
        extract_into(&staging_file, kind, "", &tmp, &noop_progress, &never_cancel)
            .map_err(|e| format!("extract {FULL_ARCHIVE}: {e}"))?;
        if !tmp.join("phondata").is_file() {
            return Err(format!(
                "extracted {FULL_ARCHIVE} has no phondata — unexpected layout"
            ));
        }
        let stamp = serde_json::json!({
            "version": version,
            "archive_sha256": archive_sha,
        });
        std::fs::write(tmp.join(STAMP_NAME), stamp.to_string().as_bytes())
            .map_err(|e| format!("write stamp: {e}"))?;
        crate::local_models::install::atomic_swap(&tmp, &base)
            .map_err(|e| format!("install data dir: {e}"))
    })();
    if swapped.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    swapped?;
    Ok(base)
}

// ──────────────────────────────────────────────────────────────────
// Lexicon dict overlay
// ──────────────────────────────────────────────────────────────────

/// Overlay registrations applied this process: vfs path → stamp.
static OVERLAYS: std::sync::LazyLock<Mutex<HashMap<PathBuf, String>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
/// Languages whose overlay failed, with the last failure instant
/// (log once per language; retry at most every
/// [`RETRY_AFTER`] so a permanently-broken bundle does not re-run
/// the phondata load + compile attempt on every utterance).
static FAILED: std::sync::LazyLock<Mutex<HashMap<String, std::time::Instant>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

fn overlays() -> std::sync::MutexGuard<'static, HashMap<PathBuf, String>> {
    OVERLAYS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn failed_set() -> std::sync::MutexGuard<'static, HashMap<String, std::time::Instant>> {
    FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `espeak_code` memo: (cache dir + key) → (manifest meta, result).
/// `overlay_inner` runs per utterance; re-reading + re-parsing both
/// manifests every call would tax every synth. The meta key (file
/// len+mtime) invalidates the memo when a manifest changes.
type CodeCache = HashMap<String, (String, Option<String>)>;
static CODE_CACHE: std::sync::LazyLock<Mutex<CodeCache>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// Primary language subtag, lowercased (`en-GB` → `en`): the
/// eSpeak dictionary code for a voice language tag.
fn primary_subtag(language: &str) -> String {
    language
        .split('-')
        .next()
        .unwrap_or(language)
        .to_ascii_lowercase()
}

/// ISO-639-3 code for bundle primaries that use corpus tags in the
/// expanded manifest (`eng-US`, `deu`, …). Only codes with
/// published expanded bundles need entries; missing ones simply
/// yield no extra candidate.
fn iso3_of(primary: &str) -> Option<&'static str> {
    Some(match primary {
        "en" => "eng",
        "de" => "deu",
        "fr" => "fra",
        "es" => "spa",
        "it" => "ita",
        "pt" => "por",
        "nl" => "nld",
        "pl" => "pol",
        "ru" => "rus",
        "uk" => "ukr",
        "cs" => "ces",
        "sk" => "slk",
        "sl" => "slv",
        "da" => "dan",
        "fi" => "fin",
        "sv" => "swe",
        "nb" => "nob",
        "ro" => "ron",
        "hr" => "hrv",
        "et" => "est",
        "lv" => "lav",
        "lt" => "lit",
        "id" => "ind",
        "he" => "heb",
        "el" => "ell",
        "ca" => "cat",
        "ar" => "ara",
        "hi" => "hin",
        "bn" => "ben",
        "ur" => "urd",
        "fa" => "fas",
        "tr" => "tur",
        "ja" => "jpn",
        "ko" => "kor",
        "zh" => "zho",
        "gu" => "guj",
        "ku" => "kur",
        "tn" => "tsn",
        "vi" => "vie",
        "yue" => "yue",
        "th" => "tha",
        "sw" => "swa",
        "hu" => "hun",
        "bg" => "bul",
        "sr" => "srp",
        "mk" => "mkd",
        "sq" => "sqi",
        "ga" => "gle",
        "cy" => "cym",
        "eu" => "eus",
        "gl" => "glg",
        "af" => "afr",
        "ms" => "msa",
        _ => return None,
    })
}

/// Bundle-key candidates for a voice language tag, most specific
/// first (longest-prefix, like dictionary resolution): title-region
/// full tag (`en-GB`), its ISO-639-3 form (`eng-US`), the raw
/// lowercased tag, the primary subtag (base bundles: `en`, `gu`),
/// and the bare ISO-639-3 code (`deu`).
fn bundle_key_candidates(language: &str) -> Vec<String> {
    let lower = language.to_ascii_lowercase();
    let primary = primary_subtag(&lower);
    let titled: Vec<String> = lower
        .split('-')
        .enumerate()
        .map(|(i, part)| {
            if i == 1 && part.len() == 2 {
                part.to_ascii_uppercase()
            } else {
                part.to_string()
            }
        })
        .collect();
    let titled = titled.join("-");
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    push(titled.clone());
    if let Some(iso3) = iso3_of(&primary) {
        push(format!("{iso3}{}", &titled[primary.len()..]));
    }
    push(lower);
    push(primary.clone());
    if let Some(iso3) = iso3_of(&primary) {
        push(iso3.to_string());
    }
    out
}

/// The bundle dir + key providing `<key>_list` for this voice
/// language, when a provisioned bundle carries one.
fn find_list_bundle(cache: &Path, language: &str) -> Option<(String, PathBuf)> {
    bundle_key_candidates(language)
        .into_iter()
        .filter(|key| safe_token(key))
        .find_map(|key| {
            let dir = cache.join(&key);
            dir.join(format!("{key}_list"))
                .is_file()
                .then_some((key, dir))
        })
}

/// `espeak_code` for `key` from a cached lexicon manifest, when the
/// lexicons build recorded one (voicegarden-lexicons#19). Memoized
/// per (cache, key) against the manifests' metadata identity —
/// this runs on the synthesis path, manifests are not re-parsed
/// per utterance.
fn manifest_espeak_code(cache: &Path, key: &str) -> Option<String> {
    let meta = meta_key(&[&cache.join("lexicons.json"), &cache.join("expanded.json")]);
    let cache_key = format!("{}|{key}", cache.display());
    {
        let memo = CODE_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((m, v)) = memo.get(&cache_key) {
            if *m == meta {
                return v.clone();
            }
        }
    }
    let value = manifest_espeak_code_uncached(cache, key);
    CODE_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(cache_key, (meta, value.clone()));
    value
}

fn manifest_espeak_code_uncached(cache: &Path, key: &str) -> Option<String> {
    for name in ["lexicons.json", "expanded.json"] {
        let Ok(text) = std::fs::read_to_string(cache.join(name)) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(entries) = value.get("languages").and_then(serde_json::Value::as_array) else {
            continue;
        };
        for entry in entries {
            if entry.get("lang").and_then(serde_json::Value::as_str) == Some(key) {
                if let Some(code) = entry.get("espeak_code").and_then(serde_json::Value::as_str) {
                    return Some(code.to_string());
                }
            }
        }
    }
    None
}

/// FNV-1a (64-bit) over the given byte slices, hex-encoded — the
/// compiled-dict cache stamp (not a security hash: change detection
/// for (list, rules, phondata) triples only).
fn stamp_of(parts: &[&[u8]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &byte in *part {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Dictsource tags to try for upstream `<code>_rules`, best first:
/// the provisioned data's version when it looks like a C eSpeak NG
/// tag (the espeak-ng-rs data version `0.4.0` will 404 there and
/// fall through), then the current C release. Rules DSL compat
/// across these is high; a 404 simply moves to the next candidate.
fn rules_tag_candidates(stamp_version: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(v) = stamp_version {
        out.push(v.to_string());
    }
    if !out.iter().any(|t| t == FALLBACK_RULES_TAG) {
        out.push(FALLBACK_RULES_TAG.to_string());
    }
    out
}

const FALLBACK_RULES_TAG: &str = "1.52.0";

/// Where obtained rules bytes came from — anything but `Bundled`
/// is a cache/download copy that gets evicted if a compile fails
/// on it, so a transient bad download cannot poison the feature
/// permanently.
#[derive(Debug, PartialEq, Eq)]
enum RulesSource {
    Bundled,
    Persisted,
    Cached,
    Downloaded,
}

/// Is this plausibly a dictsource rules body (vs an empty body or
/// an HTML error page served with HTTP 200 by a proxy/captive
/// portal)? Rules files are text DSL starting with comments or
/// directives — never `<`.
fn plausible_rules(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b != b'<')
}

/// A token safe to splice into URLs and cache paths: short ASCII
/// alphanumerics, hyphens, and dots (version tags like `1.52.0`),
/// never starting with a dot and never containing `..`. Voice
/// languages, manifest `espeak_code`s, and stamp versions are
/// data-file content — an authority (or accident) containing
/// `../` must not traverse.
fn safe_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && !s.starts_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// Bytes for `<code>_rules`, required for any overlay compile:
/// a list-only dictionary makes eSpeak letter-spell every
/// out-of-list word (measured: repeated fallback phonemes, ~3×
/// duration — voicegarden-lexicons#19 Q1). Sources, in order:
/// bundle-provided `<key>_rules` (future-proofing; lexicons does
/// not ship GPL rules), the copy persisted beside the compiled
/// dict cache in the bundle dir, the cache beside the base data
/// (`<data_dir>/<code>_rules`), or a fresh download of the
/// upstream dictsource file pinned by tag. Implausible bodies
/// (empty/HTML) are rejected and cache copies evicted. Any
/// failure fails the overlay — upstream dictionary stays.
fn obtain_rules_bytes(
    bundle_dir: &Path,
    key: &str,
    data_dir: &Path,
    code: &str,
) -> Result<(Vec<u8>, RulesSource), String> {
    let bundled = bundle_dir.join(format!("{key}_rules"));
    if let Ok(bytes) = std::fs::read(&bundled) {
        if plausible_rules(&bytes) {
            return Ok((bytes, RulesSource::Bundled));
        }
    }
    let persisted = bundle_dir.join(format!("{code}_rules.downloaded"));
    if let Ok(bytes) = std::fs::read(&persisted) {
        if plausible_rules(&bytes) {
            return Ok((bytes, RulesSource::Persisted));
        }
        std::fs::remove_file(&persisted).ok();
    }
    let cache_file = data_dir.join(format!("{code}_rules"));
    if let Ok(bytes) = std::fs::read(&cache_file) {
        if plausible_rules(&bytes) {
            return Ok((bytes, RulesSource::Cached));
        }
        std::fs::remove_file(&cache_file).ok();
    }
    let stamp_version = read_stamp(data_dir).map(|(v, _)| v);
    let mut last_err = String::new();
    for tag in rules_tag_candidates(stamp_version.as_deref()) {
        if !safe_token(&tag) {
            last_err = format!("unsafe tag '{tag}'");
            continue;
        }
        let url = format!(
            "https://raw.githubusercontent.com/espeak-ng/espeak-ng/{tag}/dictsource/{code}_rules"
        );
        match fetch_bytes(&url) {
            Ok(bytes) if plausible_rules(&bytes) => {
                let _ = write_atomic(&cache_file, &bytes);
                let _ = write_atomic(&persisted, &bytes);
                return Ok((bytes, RulesSource::Downloaded));
            }
            Ok(_) => last_err = format!("{url}: empty/implausible body"),
            Err(e) => last_err = e,
        }
    }
    Err(format!(
        "no rules available for '{code}' (download failed: {last_err})"
    ))
}

/// Evict non-bundle rules caches (data-dir + bundle-persisted) so
/// the next attempt re-downloads instead of re-trusting a body a
/// compile just choked on.
fn evict_rules_caches(bundle_dir: &Path, data_dir: &Path, code: &str) {
    let _ = std::fs::remove_file(data_dir.join(format!("{code}_rules")));
    let _ = std::fs::remove_file(bundle_dir.join(format!("{code}_rules.downloaded")));
}

/// Whole-body GET into memory (rules files are ≤ a few hundred KB).
fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut buf: Vec<u8> = Vec::new();
    UreqFetcher
        .get_range(url, 0, &mut |chunk| {
            buf.extend_from_slice(chunk);
            Ok(())
        })
        .map_err(|e| format!("GET {url}: {e}"))?;
    Ok(buf)
}

/// Compile `<code>_list` + `rules_bytes` from `bundle_dir` against
/// the base data at `data_dir`. Staging copies rename the bundle's
/// `<key>_list` to the eSpeak dictionary code when they differ
/// (`en-GB` bundle → `en` dict).
fn compile_lexicon_dict(
    data_dir: &Path,
    bundle_dir: &Path,
    key: &str,
    code: &str,
    rules_bytes: &[u8],
) -> Result<Vec<u8>, String> {
    use espeak_ng::dictionary::compile::compile_dictionary;
    use espeak_ng::dictionary::transpose::TransposeConfig;
    use espeak_ng::phoneme::load::PhonemeData;

    // Per-call unique staging dir: concurrent first-uses for the
    // same language must not stage into (and delete) each other's
    // copies.
    static STAGING_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = STAGING_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("rust-tts-espeak-dict-{code}-{}-{seq}", std::process::id());
    // Prefer the cache root: on Android app sandboxes `temp_dir()` is
    // usually unwritable (unless TMPDIR is set), which would make the
    // overlay fail silently. Fall back to temp_dir for a read-only
    // pre-seeded cache.
    let mut staging = lexicon_cache_dir().join(&name);
    if std::fs::create_dir_all(&staging).is_err() {
        staging = std::env::temp_dir().join(&name);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| format!("staging dir: {e}"))?;
    }
    let staged = |from: &Path, to: &str| -> Result<(), String> {
        std::fs::copy(from, staging.join(to)).map_err(|e| format!("stage {to}: {e}"))?;
        Ok(())
    };
    let result = (|| {
        staged(
            &bundle_dir.join(format!("{key}_list")),
            &format!("{code}_list"),
        )?;
        std::fs::write(staging.join(format!("{code}_rules")), rules_bytes)
            .map_err(|e| format!("stage rules: {e}"))?;
        let mut phdata =
            PhonemeData::load(data_dir).map_err(|e| format!("load phoneme data: {e}"))?;
        // No table for this language → fail the overlay (the upstream
        // dictionary stays). Unlike the CLI's --compile we must NOT
        // fall back to the English table: that would compile the
        // wordlist against the wrong mnemonics and overlay garbage.
        let table = espeak_ng::translate::resolve_phoneme_table(data_dir, code);
        if phdata.select_table_by_name(&table).is_err()
            && phdata.select_table_by_name(code).is_err()
        {
            return Err(format!("no phoneme table for '{code}'"));
        }
        let transpose = TransposeConfig::for_lang(code);
        compile_dictionary(&staging, code, &phdata, &transpose)
            .map_err(|e| format!("compile {code}_dict: {e}"))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Ensure the lexicon-compiled dictionary for `voice_language` (if
/// a provisioned bundle provides one) is registered in the eSpeak
/// VFS ahead of the base data at `data_dir`. Cheap after the first
/// call per language; failures log once and leave synthesis on the
/// upstream dictionary.
pub fn ensure_lexicon_dict_overlay(data_dir: &Path, voice_language: &str) {
    let code = primary_subtag(voice_language);
    if !safe_token(&code) {
        return; // unusable as a dict code / path component: no overlay
    }
    {
        let failed = failed_set();
        if let Some(at) = failed.get(&code) {
            if at.elapsed() < RETRY_AFTER {
                return; // recently failed: don't re-run load+compile per utterance
            }
        }
    }
    match overlay_inner(data_dir, voice_language, &code) {
        Ok(()) => {
            failed_set().remove(&code);
        }
        Err(e) => {
            use std::collections::hash_map::Entry;
            let mut failed = failed_set();
            match failed.entry(code.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(std::time::Instant::now());
                    drop(failed);
                    eprintln!(
                        "sherpa: espeak lexicon dict for '{code}' unavailable ({e}); \
                         using the bundled dictionary"
                    );
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(std::time::Instant::now());
                }
            }
        }
    }
}

fn overlay_inner(data_dir: &Path, voice_language: &str, code: &str) -> Result<(), String> {
    let cache = lexicon_cache_dir();
    let Some((key, bundle_dir)) = find_list_bundle(&cache, voice_language) else {
        return Ok(()); // no lexicon dictsource provisioned: upstream dict
    };
    let espeak_code = manifest_espeak_code(&cache, &key)
        .filter(|c| safe_token(c))
        .unwrap_or_else(|| code.to_string());
    let vfs_path = data_dir.join(format!("{espeak_code}_dict"));

    // Fast path: files unchanged since this process registered the
    // overlay (metadata-only check — no phondata re-read per call).
    // The meta key covers every input that can change the compiled
    // dict: bundle list + bundle rules, cached/downloaded rules,
    // phondata.
    let list_path = bundle_dir.join(format!("{key}_list"));
    let rules_path = bundle_dir.join(format!("{key}_rules"));
    let cached_rules_path = data_dir.join(format!("{espeak_code}_rules"));
    let persisted_rules_path = bundle_dir.join(format!("{espeak_code}_rules.downloaded"));
    let phondata_path = data_dir.join("phondata");
    let meta = meta_key(&[
        &list_path,
        &rules_path,
        &cached_rules_path,
        &persisted_rules_path,
        &phondata_path,
    ]);
    {
        let overlays = overlays();
        if overlays.get(&vfs_path) == Some(&meta) {
            return Ok(());
        }
    }

    let list_bytes = std::fs::read(&list_path).map_err(|e| format!("read list: {e}"))?;
    // Rules are mandatory (see obtain_rules_bytes): no rules, no
    // overlay — a list-only dict destroys OOV pronunciation.
    let (rules_bytes, rules_source) =
        obtain_rules_bytes(&bundle_dir, &key, data_dir, &espeak_code)?;
    let phondata = std::fs::read(&phondata_path).map_err(|e| format!("read phondata: {e}"))?;
    // phontab/phonindex join the stamp: PhonemeData::load reads them
    // too, and a base-data swap touching only them must not reuse a
    // dictionary compiled against the old table.
    let phontab = std::fs::read(data_dir.join("phontab")).unwrap_or_default();
    let phonindex = std::fs::read(data_dir.join("phonindex")).unwrap_or_default();
    let stamp = stamp_of(&[
        &list_bytes,
        &rules_bytes,
        &phondata,
        &phontab,
        &phonindex,
        espeak_code.as_bytes(),
    ]);

    let dict_cache = bundle_dir.join(format!("{espeak_code}_dict"));
    let stamp_cache = bundle_dir.join(format!("{espeak_code}_dict.stamp"));
    let cached = std::fs::read_to_string(&stamp_cache)
        .ok()
        .filter(|s| s.trim() == stamp);
    // A compile failure on non-bundle rules evicts the rules
    // caches (never bundle-provided files), so the next attempt
    // re-downloads instead of re-trusting a poisoned body.
    let compile = |espeak_code: &str| {
        let result = compile_lexicon_dict(data_dir, &bundle_dir, &key, espeak_code, &rules_bytes);
        if result.is_err() && rules_source != RulesSource::Bundled {
            evict_rules_caches(&bundle_dir, data_dir, espeak_code);
        }
        result
    };
    let bytes = if cached.is_some() {
        match std::fs::read(&dict_cache) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            _ => compile(&espeak_code)?,
        }
    } else {
        let bytes = compile(&espeak_code)?;
        // Cache for the next process via tmp+rename: a concurrent
        // reader sees the old file or the new one, never a torn
        // write. A failed write only costs a recompile next time.
        let _ = write_atomic(&dict_cache, &bytes);
        let _ = write_atomic(&stamp_cache, format!("{stamp}\n").as_bytes());
        bytes
    };

    espeak_ng::vfs::add_file(vfs_path.clone(), std::borrow::Cow::Owned(bytes));
    overlays().insert(vfs_path, meta);
    Ok(())
}

/// Write via a sibling temp file + rename (atomic on the same
/// filesystem), cleaning the temp up on failure.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = PathBuf::from(format!(
        "{}.tmp-{}-{seq}",
        path.display(),
        std::process::id()
    ));
    let result = std::fs::write(&tmp, bytes)
        .map_err(|e| format!("write {}: {e}", tmp.display()))
        .and_then(|()| {
            std::fs::rename(&tmp, path).map_err(|e| format!("rename into {}: {e}", path.display()))
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Metadata identity of a file set (len + mtime per file, `absent`
/// for missing) — the in-process "already registered" key. Content
/// hashing (the on-disk cache stamp) only runs when this changes.
fn meta_key(paths: &[&Path]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for path in paths {
        match std::fs::metadata(path) {
            Ok(m) => {
                let nanos = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                let _ = write!(out, "{}:{nanos};", m.len());
            }
            Err(_) => out.push_str("absent;"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_subtag_splits_and_lowercases() {
        assert_eq!(primary_subtag("en-GB"), "en");
        assert_eq!(primary_subtag("GU"), "gu");
        assert_eq!(primary_subtag("yue"), "yue");
    }

    #[test]
    fn bundle_candidates_cover_base_and_expanded_keys() {
        // Most specific first: titled full tag, ISO-639-3 form, raw
        // tag, primary, bare ISO-639-3 (deduped, order preserved).
        assert_eq!(bundle_key_candidates("gu"), vec!["gu", "guj"]);
        assert_eq!(
            bundle_key_candidates("en-us"),
            vec!["en-US", "eng-US", "en-us", "en", "eng"]
        );
        assert_eq!(
            bundle_key_candidates("en-GB-x-rp"),
            vec!["en-GB-x-rp", "eng-GB-x-rp", "en-gb-x-rp", "en", "eng"]
        );
        assert_eq!(bundle_key_candidates("de"), vec!["de", "deu"]);
    }

    #[test]
    fn rules_tag_candidates_fall_back_to_current_c_release() {
        assert_eq!(
            rules_tag_candidates(None),
            vec![FALLBACK_RULES_TAG.to_string()]
        );
        assert_eq!(
            rules_tag_candidates(Some("1.52.0")),
            vec!["1.52.0".to_string()]
        );
        // An espeak-ng-rs-style data version tries first (404s, then
        // the caller falls through to the C tag).
        assert_eq!(
            rules_tag_candidates(Some("0.4.0")),
            vec!["0.4.0".to_string(), FALLBACK_RULES_TAG.to_string()]
        );
    }

    #[test]
    fn plausible_rules_rejects_empty_and_html() {
        assert!(!plausible_rules(b""));
        assert!(!plausible_rules(b"  \n\t "));
        assert!(!plausible_rules(b"<html>404</html>"));
        assert!(!plausible_rules(b"  <!DOCTYPE html>"));
        assert!(plausible_rules(b"// comment\n.group foo\n"));
        assert!(plausible_rules(b".L a\n"));
    }

    #[test]
    fn safe_token_rejects_path_bytes() {
        assert!(safe_token("en"));
        assert!(safe_token("en-gb"));
        assert!(safe_token("1.52.0"));
        assert!(!safe_token(""));
        assert!(!safe_token("../en"));
        assert!(!safe_token(".."));
        assert!(!safe_token(".en"));
        assert!(!safe_token("en..gb"));
        assert!(!safe_token("en/rules"));
        assert!(!safe_token("en rules"));
        assert!(!safe_token(&"x".repeat(33)));
    }

    #[test]
    fn obtain_rules_prefers_bundle_then_caches_without_network() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("bundle");
        let data = root.path().join("data");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        // Data-dir cache only → Cached.
        std::fs::write(data.join("en_rules"), b".L cached\n").unwrap();
        let (bytes, source) = obtain_rules_bytes(&bundle, "en", &data, "en").unwrap();
        assert_eq!(bytes, b".L cached\n");
        assert_eq!(source, RulesSource::Cached);
        // Bundle rules win over both caches.
        std::fs::write(bundle.join("en_rules"), b".L bundled\n").unwrap();
        let (bytes, source) = obtain_rules_bytes(&bundle, "en", &data, "en").unwrap();
        assert_eq!(bytes, b".L bundled\n");
        assert_eq!(source, RulesSource::Bundled);
        // Implausible bundle body is skipped for the persisted copy.
        std::fs::write(bundle.join("en_rules"), b"<html>nope</html>").unwrap();
        std::fs::write(bundle.join("en_rules.downloaded"), b".L persisted\n").unwrap();
        let (bytes, source) = obtain_rules_bytes(&bundle, "en", &data, "en").unwrap();
        assert_eq!(bytes, b".L persisted\n");
        assert_eq!(source, RulesSource::Persisted);
    }

    #[test]
    fn stamp_changes_with_any_input() {
        let a = stamp_of(&[b"list", b"", b"phondata", b"en"]);
        assert_eq!(a, stamp_of(&[b"list", b"", b"phondata", b"en"]));
        assert_ne!(a, stamp_of(&[b"list2", b"", b"phondata", b"en"]));
        assert_ne!(a, stamp_of(&[b"list", b"rules", b"phondata", b"en"]));
        assert_ne!(a, stamp_of(&[b"list", b"", b"phondata2", b"en"]));
    }

    #[test]
    fn sums_lookup_matches_exact_filename() {
        let sums = "abc123  espeak-ng-data.tar.gz\ndef456  other.zip\n";
        assert_eq!(
            sums_lookup(sums, "espeak-ng-data.tar.gz").as_deref(),
            Some("abc123")
        );
        assert_eq!(sums_lookup(sums, "espeak-ng-data.zip"), None);
    }

    #[test]
    fn manifest_espeak_code_override_reads_cached_manifest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("expanded.json"),
            r#"{"languages":[{"lang":"en-GB","espeak_code":"en"},{"lang":"gu"}]}"#,
        )
        .unwrap();
        assert_eq!(
            manifest_espeak_code(dir.path(), "en-GB").as_deref(),
            Some("en")
        );
        assert_eq!(manifest_espeak_code(dir.path(), "gu"), None);
        assert_eq!(manifest_espeak_code(dir.path(), "missing"), None);
    }

    #[test]
    fn stamp_matches_requires_phondata_and_both_fields() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!stamp_matches(dir.path(), "0.4.0", "deadbeef"));
        std::fs::write(dir.path().join("phondata"), b"x").unwrap();
        assert!(!stamp_matches(dir.path(), "0.4.0", "deadbeef"));
        std::fs::write(
            dir.path().join(STAMP_NAME),
            r#"{"version":"0.4.0","archive_sha256":"deadbeef"}"#,
        )
        .unwrap();
        assert!(stamp_matches(dir.path(), "0.4.0", "deadbeef"));
        assert!(!stamp_matches(dir.path(), "0.4.0", "other"));
        assert!(!stamp_matches(dir.path(), "9.9.9", "deadbeef"));
    }

    #[test]
    fn meta_key_tracks_missing_and_present_files() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("present");
        let missing = dir.path().join("missing");
        assert_eq!(meta_key(&[&missing]), "absent;");
        let before = meta_key(&[&present]);
        std::fs::write(&present, b"x").unwrap();
        let after = meta_key(&[&present]);
        assert_ne!(before, after);
        assert_eq!(after, meta_key(&[&present]));
    }

    #[test]
    fn find_list_bundle_prefers_most_specific_key() {
        let cache = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(cache.path().join("en")).unwrap();
        std::fs::write(cache.path().join("en/en_list"), "word aI\n").unwrap();
        std::fs::create_dir_all(cache.path().join("en-US")).unwrap();
        std::fs::write(cache.path().join("en-US/en-US_list"), "word aI\n").unwrap();
        // Longest-prefix wins when both are provisioned…
        assert_eq!(
            find_list_bundle(cache.path(), "en-US")
                .map(|(k, _)| k)
                .as_deref(),
            Some("en-US")
        );
        // …and the primary key still resolves other tags.
        assert_eq!(
            find_list_bundle(cache.path(), "en-GB")
                .map(|(k, _)| k)
                .as_deref(),
            Some("en")
        );
        assert_eq!(find_list_bundle(cache.path(), "de"), None);
    }
}
