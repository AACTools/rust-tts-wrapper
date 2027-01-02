#ifndef TTS_WRAPPER_H
#define TTS_WRAPPER_H

/* Auto-generated. Do not edit. */

#include <stdint.h>
#include <stdbool.h>

/**
 * The catalog schema/semantics version surfaced as `catalogVersion`
 * in `tts_get_sherpa_models_json` (#132). Bump when the readiness
 * VOCABULARY changes (a value renamed or introduced) or a release
 * flips values wholesale — consumers pin switches and tests against
 * it. History: 1 = pre-wave-3 (through 1.13.x); 2 = wave-3 flips
 * (1.14.0, 78 models `blocked:bundle-not-validated` →
 * `needs_bundle`); 3 = registry-audit batch: ku/bg/tn published
 * bundles join the set (their voices report
 * `blocked:bundle-not-validated` instead of `blocked:no-bundle`);
 * 4 = grapheme-ready carve-out (#209: five coqui grapheme voices
 * report `ready`; vi joins the published set); 5 = zipvoice reads
 * `ready` (registry 1.5.9 ships `vocos_24khz.onnx` as `extra_files`,
 * so `needs_assets:vocoder-reference` is retired).
 */
#define CATALOG_VERSION 5

/**
 * Opaque engine context returned by [`tts_create`] and consumed by
 * every other `tts_*` function. Destroy with [`tts_destroy`].
 */
typedef struct tts_ctx tts_ctx;

/**
 * C-compatible voice descriptor returned by [`tts_get_voices`](crate::tts_get_voices).
 */
typedef struct tts_voice {
  /**
   * Voice identifier (owned C string).
   */
  char *id;
  /**
   * Voice name (owned C string).
   */
  char *name;
  /**
   * Language tag (owned C string).
   */
  char *language;
  /**
   * Gender (owned C string).
   */
  char *gender;
  /**
   * Engine identifier (owned C string).
   */
  char *engine;
} tts_voice;

/**
 * Opaque context holding an engine instance and its per-instance settings.
 */
typedef void (*CAudioCb)(const uint8_t*, uintptr_t, void*);

/**
 * Word-boundary callback:
 * cb(word, byte_offset, byte_len, start_s, end_s, estimated, userdata).
 * byte_offset is a UTF-8 byte index into the spoken text, byte_len a
 * byte length — pair them to slice the text safely. An unlocatable
 * word holds the last known offset (0 if nothing matched) with
 * byte_len -1. `estimated` is 1 when the timings are proportional
 * estimates (unpatched voice, wpm model), 0 when measured (cloud
 * provider timings). Exceptions: the Windows
 * SAPI native-boundary path reports UTF-16 code-unit offsets/lengths
 * (the units ISpVoice events provide), and the Azure/Edge WebSocket
 * path passes Azure's own text.Offset/text.Length through unchanged
 * when Azure supplies them (units per Azure's documentation; the
 * wrapper's fallback arithmetic when they are absent is UTF-8 bytes).
 */
typedef void (*CBoundaryCb)(const char*, int32_t, int32_t, float, float, int32_t, void*);

/**
 * Mark/bookmark callback: cb(name, char_offset, start_s, end_s, userdata).
 * char_offset is -1 when unknown; start/end are the measured (or
 * estimated) audio position the mark fires at.
 */
typedef void (*CMarkCb)(const char*, int32_t, float, float, void*);

/**
 * Viseme callback: cb(viseme_id, audio_offset_sec, userdata).
 */
typedef void (*CVisemeCb)(int32_t, float, void*);

/**
 * Payload-free lifecycle callback (start/end): cb(userdata).
 */
typedef void (*CVoidCb)(void*);

/**
 * Error callback: cb(message_cstr, userdata). The message pointer is
 * valid only for the duration of the call.
 */
typedef void (*CErrorCb)(const char*, void*);

/**
 * C-compatible engine descriptor returned by [`tts_get_engines`](crate::tts_get_engines).
 */
typedef struct tts_engine_info {
  /**
   * Engine identifier (owned C string).
   */
  char *id;
  /**
   * Engine name (owned C string).
   */
  char *name;
  /**
   * Whether credentials are required.
   */
  bool needs_credentials;
  /**
   * JSON array of credential key names (owned C string).
   */
  char *credential_keys_json;
} tts_engine_info;

/**
 * Install progress callback: overall fraction 0.0..=1.0, a stage name
 * (`download`, `verify`, `extract`, `post-install`, `done`), and the
 * caller's userdata pointer. Fires on the installing thread.
 *
 * `stage` is a NUL-terminated UTF-8 C string (`download`, `verify`,
 * `extract`, `post-install` or `done`) valid only for the duration of
 * the call — read it with a strlen-based decoder (`strlen`,
 * `Marshal.PtrToStringUTF8`, `String(cString:)`, ctypes `c_char_p`,
 * koffi `const char *`); no length is supplied.
 */
typedef void (*CInstallProgress)(double, const char*, void*);

/**
 * Cancellation probe; called between chunks/entries on the
 * installing thread. True aborts the install.
 */
typedef bool (*CInstallCancelled)(void*);

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

/**
 * Create a new TTS engine instance.
 *
 * Returns an opaque context pointer on success, or null on failure.
 * Call [`tts_get_last_error`] to retrieve the error message on failure.
 *
 * # Safety
 *
 * `engine_id` must be a valid null-terminated C string.
 * `credentials_json` may be null or a valid null-terminated JSON string.
 */
struct tts_ctx *tts_create(const char *engine_id, const char *credentials_json);

/**
 * Destroy a TTS context and free all associated resources.
 *
 * Attempts to stop any in-progress speech before dropping the engine so the
 * underlying resources (speech-dispatcher connection, COM objects, etc.) get
 * a chance to clean up
 *
 * # Safety
 *
 * `ctx` must be a pointer previously returned by [`tts_create`],
 * or null (no-op).
 */
void tts_destroy(struct tts_ctx *ctx);

/**
 * Speak `text` asynchronously using the engine in `ctx`.
 *
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 *
 * `ctx` must be a valid pointer from [`tts_create`].
 * `text` must be a valid null-terminated C string.
 */
int32_t tts_speak(struct tts_ctx *ctx, const char *text);

/**
 * Speak pre-built SSML using the engine in `ctx`.
 *
 * The SSML bypasses rate/pitch/volume wrapping; callers are
 * responsible for embedding all prosody in the SSML. Engines that
 * parse SSML receive it directly; engines that do not (ElevenLabs)
 * get it translated via SpeechMarkdown into their model-matched
 * prompt dialect.
 *
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 *
 * `ctx` must be a valid pointer from [`tts_create`].
 * `ssml` must be a valid null-terminated C string.
 */
int32_t tts_speak_ssml(struct tts_ctx *ctx, const char *ssml);

/**
 * Speak `text` synchronously (blocks until complete).
 *
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 *
 * `ctx` must be a valid pointer from [`tts_create`].
 * `text` must be a valid null-terminated C string.
 */
int32_t tts_speak_sync(struct tts_ctx *ctx, const char *text);

/**
 * Stop any in-progress speech.
 *
 * # Safety
 *
 * `ctx` must be a valid pointer from [`tts_create`].
 */
void tts_stop(struct tts_ctx *ctx);

/**
 * Retrieve the list of available voices for the engine.
 *
 * On success, writes a heap-allocated array to `*out_voices` and its length
 * to `*out_count`. Caller must free with [`tts_free_voices`].
 *
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 *
 * `ctx` must be valid. `out_voices` and `out_count` must be non-null.
 */
int32_t tts_get_voices(struct tts_ctx *ctx, struct tts_voice **out_voices, int32_t *out_count);

/**
 * The voice catalog as JSON, carrying each voice's FULL language array
 * (the `tts_voice` struct exposes only the first) and its default locale.
 *
 * Shape: an array of objects
 * `{"id","name","gender","engine","defaultLanguage",
 *   "languages":[{"bcp47","iso639_3","display"}, ...]}`.
 * `defaultLanguage` is the voice's primary (first) BCP-47 tag. The
 * array order and identity match `tts_get_voices` for the same ctx.
 *
 * Caller must free the returned string with [`tts_free_string`].
 * Returns null when `ctx` is null or the engine fails (see
 * `tts_get_last_error`).
 */
char *tts_get_voices_json(struct tts_ctx *ctx);

/**
 * Free a voice array previously returned by [`tts_get_voices`].
 *
 * # Safety
 *
 * `voices` must be a pointer from `tts_get_voices` with the matching `count`.
 */
void tts_free_voices(struct tts_voice *voices, int32_t count);

/**
 * Set the voice for subsequent speak calls.
 *
 * # Safety
 *
 * `ctx` must be valid. `voice_id` must be a valid null-terminated C string.
 */
void tts_set_voice(struct tts_ctx *ctx, const char *voice_id);

/**
 * Set the speech rate (1.0 = normal).
 *
 * # Safety
 *
 * `ctx` must be valid.
 */
void tts_set_rate(struct tts_ctx *ctx, float rate);

/**
 * Whether the engine will hand audio to this context's `on_audio`
 * callback during a request at `rate`/`pitch` (#237), i.e. before the
 * whole utterance is finished.
 *
 * Returns `1` when audio is delivered as it is synthesised, `0` when
 * the engine must finish (or buffer) the whole utterance first —
 * because it applies rate or pitch to the finished audio, delivers
 * one buffer at the end, answers with a single JSON document, or (the
 * OS-playback engines: system, SAPI, AVSpeech) never invokes
 * `on_audio` at all. Register `on_audio` (and any boundary callback)
 * before asking: engines track what is registered. A host with a
 * no-audio watchdog (macOS kills a speech request that has produced
 * no audio for ten seconds) can split its text when the answer is `0`
 * without knowing each engine's rule. The request's text is not
 * visible here: shapes an engine batches anyway (qwen3-local SSML
 * with `<break>`) are not reflected.
 *
 * A null `ctx` returns `0` and sets the global error message.
 *
 * # Safety
 *
 * `ctx` must be valid.
 */
int32_t tts_engine_streams(struct tts_ctx *ctx, float rate, float pitch);

/**
 * Sample rate in Hz of the PCM16 mono audio this client's engine
 * delivers through `on_audio` and `tts_synth_to_bytes` — for a local
 * model, the model's own rate, so a host can size its output converter
 * or its audio unit's input bus before the first request (#244: hosts
 * that sized theirs from a catalogue value played 22.05 kHz voices as
 * 16 kHz). For sherpa-onnx it is the loaded model's rate once the model
 * is loaded and its registry value before that.
 *
 * Returns 0 when the engine cannot say in advance — cloud engines
 * deliver whatever the provider returns — or when no model is selected
 * (or a model given by path is not in the registry and not yet loaded);
 * the WAV from `tts_synth_to_wav` then carries the authoritative rate
 * in its header. A null `ctx` returns 0 and sets the global error
 * message.
 *
 * # Safety
 *
 * `ctx` must be valid.
 */
int32_t tts_get_sample_rate(struct tts_ctx *ctx);

/**
 * Set the speech pitch (1.0 = normal).
 *
 * # Safety
 *
 * `ctx` must be valid.
 */
void tts_set_pitch(struct tts_ctx *ctx, float pitch);

/**
 * Set the speech volume (1.0 = normal).
 *
 * # Safety
 *
 * `ctx` must be valid.
 */
void tts_set_volume(struct tts_ctx *ctx, float volume);

/**
 * Set the callback for streaming audio chunks.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_audio(struct tts_ctx *ctx, CAudioCb cb, void *userdata);

/**
 * Set the word-boundary callback:
 * cb(word, byte_offset, byte_len, start_s, end_s, estimated, userdata).
 * byte_offset/byte_len are UTF-8 bytes into the spoken text; an
 * unlocatable word holds the last known offset with byte_len -1 (see
 * CBoundaryCb for the full contract and the SAPI UTF-16 exception).
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_boundary(struct tts_ctx *ctx, CBoundaryCb cb, void *userdata);

/**
 * Set the mark/bookmark callback: cb(name, char_offset, start_s, end_s, userdata).
 * Fires for `<mark>`/`<bookmark>` SSML tags at their measured audio
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_mark(struct tts_ctx *ctx, CMarkCb cb, void *userdata);

/**
 * Viseme callback for lip-sync / facial animation.
 * cb(viseme_id, audio_offset_sec, userdata)
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_viseme(struct tts_ctx *ctx, CVisemeCb cb, void *userdata);

/**
 * Set the callback fired when speech starts.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_start(struct tts_ctx *ctx, CVoidCb cb, void *userdata);

/**
 * Set the callback fired when speech completes successfully.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_end(struct tts_ctx *ctx, CVoidCb cb, void *userdata);

/**
 * Set the callback fired when speech fails.
 *
 * The error message is a null-terminated C string valid for the duration
 * of the callback only.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_set_on_error(struct tts_ctx *ctx, CErrorCb cb, void *userdata);

/**
 * Point the user pronunciation overrides (#125) at an explicit
 * file (see `include/tts_wrapper.h`). Empty/NULL resets to the
 * default resolution. Returns 1 on success.
 *
 * # Safety
 *
 * `path` must be a valid null-terminated C string when non-null.
 */
int32_t tts_set_pronunciations_file(const char *path);

/**
 * The Sherpa catalog schema/semantics version (#132): bumped when
 * the readiness vocabulary changes or a release flips values
 * wholesale. Consumers gate their readiness switches on it; the
 * models JSON itself keeps its array shape byte-for-byte (embedding
 * the version there would break every existing decoder — the exact
 * silent-breakage class #132 files).
 */
int32_t tts_get_sherpa_catalog_version(void);

/**
 * Are user pronunciation overrides (#125) active? 1 when a file
 * resolved and carries at least one entry, 0 otherwise (no file,
 * unreadable, or empty). Frontends badge their editor with this —
 * a bindings pin older than the feature silently ignores the file
 * (#131).
 */
int32_t tts_pronunciations_active(void);

/**
 * Dry-run the text-form pronunciation overrides (#131): returns the
 * text after respell substitutions — what a plain-text engine will
 * speak, for editor previews and frontend self-tests. Phoneme-form
 * entries are NOT substituted (only a phoneme front-end uses them).
 * With no active file the input is returned unchanged.
 *
 * Caller must free with [`tts_free_string`]. Never returns null on
 * non-null input.
 *
 * # Safety
 *
 * `text` must be a valid null-terminated C string.
 */
char *tts_apply_pronunciations(const char *text);

/**
 * Stats for the active pronunciation file (#131): writes the entry
 * count and the malformed-line count from the last successful load
 * to `out_entries` / `out_skipped` (either may be null to skip).
 * Returns 1 when a file is loaded, 0 when none (outputs zeroed).
 */
int32_t tts_pronunciations_stats(int32_t *out_entries, int32_t *out_skipped);

/**
 * Return the number of registered engines.
 */
int32_t tts_get_engine_count(void);

/**
 * Get the list of available engine descriptors.
 *
 * On success, writes a heap-allocated array to `*out_engines` and its length
 * to `*out_count`. Caller must free with [`tts_free_engines`].
 *
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 *
 * `out_engines` and `out_count` must be non-null.
 */
int32_t tts_get_engines(struct tts_engine_info **out_engines, int32_t *out_count);

/**
 * Free an engine info array previously returned by [`tts_get_engines`].
 *
 * # Safety
 *
 * `engines` must be a pointer from `tts_get_engines` with the matching `count`.
 */
void tts_free_engines(struct tts_engine_info *engines, int32_t count);

/**
 * Return the last error message as a C string, or null if none.
 *
 * If ctx is provided, returns the per-context error. If ctx is null,
 * returns the global error (for tts_create failures).
 *
 * The returned pointer is valid until the next call to any TTS function.
 *
 * # Safety
 *
 * `ctx` may be null (returns global error), or a valid context pointer.
 */
const char *tts_get_last_error(struct tts_ctx *ctx);

/**
 * Stable classification of the last error (GH #69).
 *
 * Returns the [`TtsErrorCode`] value as a u32 (0 = no error recorded).
 * Per-context when `ctx` is provided; the global record (create
 * failures) when null. The mapping is part of the ABI: see
 * `src/error_codes.rs` and the header docs.
 *
 * # Safety
 *
 * `ctx` may be null (global error) or a valid context pointer.
 */
uint32_t tts_get_last_error_code(struct tts_ctx *ctx);

/**
 * Full structured error detail as a JSON string (GH #69):
 *
 * `{"code":1,"name":"MissingConfiguration","message":"…",`
 * `"displayMessage":"…","engineId":"azure","fieldKey":"subscriptionKey"}`
 *
 * `message` is the engine message with obvious secrets redacted;
 * `displayMessage` is a safe, display-ready hint (never contains
 * message content). `engineId`/`fieldKey` are empty strings when not
 * applicable. Caller must free with [`tts_free_string`]. Returns null
 * when no error is recorded.
 *
 * # Safety
 *
 * `ctx` may be null (global error) or a valid context pointer.
 */
char *tts_get_last_error_detail_json(struct tts_ctx *ctx);

/**
 * Free a string returned by [`tts_get_last_error_detail_json`],
 * [`tts_get_engine_setups_json`], or [`tts_get_sherpa_models_json`].
 *
 * # Safety
 *
 * `s` must be null or a pointer from those functions, freed once.
 */
void tts_free_string(char *s);

/**
 * The typed engine setup schema for every engine compiled into this
 * build, as a JSON array (GH #68). See `src/engine_schema.rs` for the
 * shape: per-engine `fields` (canonical key, label, kind, required,
 * default, choices) and `capabilities` (rate/pitch/volume/timing/
 * ssml/streaming/internet/static-catalog + notes).
 *
 * Caller must free with [`tts_free_string`]. Never returns null on
 * success; returns `"[]"` when no engines are compiled in.
 */
char *tts_get_engine_setups_json(void);

/**
 * Return the embedded Sherpa-ONNX model registry as a JSON object keyed by model ID.
 *
 * **Deprecated (kept as a compatibility shim):** the engine-agnostic
 * [`tts_models_json`] serves the same catalogue for every local
 * engine, with the unified `availability` field subsuming this
 * surface's `readiness` (the legacy string remains derivable
 * byte-for-byte: `needs_assets` + `missing: ["vocoder"]` →
 * `"needs_assets:vocoder"`). Prefer the generic surface in new code;
 * this one is removed at the next major or when both Dashers
 * migrate, whichever is first (#102).
 *
 * This uses the build's bundled registry snapshot and requires no engine or network
 * connection. Caller must free the returned string with [`tts_free_string`].
 * Returns null on failure, including builds without the `sherpaonnx` feature.
 * Read the global error with [`tts_get_last_error_detail_json`] and a null context.
 */
char *tts_get_sherpa_models_json(void);

/**
 * Provision (fetch when not cached, sha-verify) the VoiceGarden G2P
 * bundle for a Sherpa-ONNX model's language (#82), so installers can
 * make a non-English piper voice speak offline on first use. Returns
 * true when the bundle is present in the cache afterwards.
 *
 * Requires the `sherpa-g2p` feature (false with an EngineNotAvailable
 * detail otherwise) and a model whose language has an allowlist row
 * — validated or published-but-unvalidated (false with a
 * ModelNotFound detail, plus a log line, otherwise). Unvalidated
 * rows provision on request (#206): the caller decides how to label
 * the voice; the download-offer gate (`g2pEnabled` in the catalogue)
 * stays validation-based. The cache honors
 * `VOICEGARDEN_LEXICON_DIR`; a cache miss downloads the bundle and
 * verifies the manifest sha256.
 */
bool tts_provision_sherpa_g2p_bundle(const char *model_id);

/**
 * Read-only query (#215): can [`tts_provision_sherpa_g2p_bundle`]
 * provision a bundle for this model? True when the model's language
 * has a provisionable allowlist row (validated or
 * published-but-unvalidated). No network, no state change — lets
 * installers tell provisionable locales (ku/tn/vi) from rowless
 * ones (et/ga/…) before offering a download.
 *
 * # Safety
 *
 * `model_id` must be a valid null-terminated C string or null.
 */
bool tts_can_provision_sherpa_g2p_bundle(const char *model_id);

/**
 * Provision the upstream eSpeak NG base data (voice dictionaries
 * and phoneme tables) into the lexicon cache, verified against the
 * release SHA256SUMS. The data is GPL-3.0-or-later and loaded
 * separately — never embedded in the binary. After this returns
 * true, the native `espeak-ng` engine works without a `dataPath`
 * credential. Idempotent: a stamp-verified copy is reused.
 *
 * # Safety
 * No pointers; safe to call from any thread (network + disk I/O).
 */
bool tts_provision_espeak_data(void);

/**
 * Is eSpeak base data with a provision stamp already present in
 * the lexicon cache? No network, no state change. (Hand-placed
 * data without a stamp is usable by the engine but does not count
 * as provisioned.)
 */
bool tts_espeak_data_provisioned(void);

/**
 * Provision a voicegarden-lexicons bundle by its exact bundle key
 * (`"en"`, `"gu"`, `"eng-US"`, …), trying the base manifest then
 * the expanded one. For consumers (e.g. the native eSpeak engine's
 * lexicon-dict overlay) that need a bundle without a sherpa model
 * to key off. Downloads and sha256-verifies on a cache miss.
 *
 * # Safety
 *
 * `key` must be a valid null-terminated C string or null.
 */
bool tts_provision_lexicon_bundle(const char *key);

/**
 * The local-model catalogue as a JSON array (entries carry install
 * state + unified `availability`; `engine_id` null = every compiled-in
 * local engine). Caller frees with [`tts_free_string`]. An empty
 * array (no local engines compiled in, or an engine with an empty
 * catalogue) is SUCCESS, not an error.
 *
 * # Safety
 * `engine_id` must be a valid null-terminated C string, or NULL.
 */
char *tts_models_json(const char *engine_id);

/**
 * One catalogue entry as a JSON object, or NULL (+ error detail) when
 * the id is unknown to the given engine / any compiled-in engine.
 *
 * # Safety
 * Both pointers must be valid null-terminated C strings (`engine_id`
 * may be NULL to search every compiled-in engine).
 */
char *tts_model_info_json(const char *engine_id, const char *model_id);

/**
 * Install a model: verify → fetch (resumable `.part`, sha256, magic
 * bytes, size floor) → extract → engine post-install (e.g. the G2P
 * bundle) → atomic swap → neutral `.installed` manifest.
 *
 * Synchronous on the CALLER'S thread; progress/cancel callbacks fire
 * on that same thread; ONE install per process (a concurrent call
 * fails fast). `TTS_MODELS_DIR` relocates the models directory.
 *
 * # Safety
 * All pointers must be valid null-terminated C strings; the callbacks
 * (optional) must be sound for the duration of the call; `userdata`
 * is passed through untouched. The progress callback's stage pointer
 * is a NUL-terminated string valid only for the duration of that
 * callback invocation.
 */
bool tts_model_install(const char *engine_id,
                       const char *model_id,
                       CInstallProgress progress,
                       CInstallCancelled cancelled,
                       void *userdata);

/**
 * Adopt an EXISTING model directory at the engine's
 * `models_dir/<model_id>` as an installed model (#106): the engine
 * validates the files it needs to load the model and writes the
 * neutral `.installed` manifest from the registry digest. For apps
 * migrating their own model layouts (the app moves its verified
 * files into place first; its own verification markers stay the
 * app's). Model ids are preserved, so saved voice selections keep
 * resolving.
 *
 * # Safety
 * Both pointers must be valid null-terminated C strings.
 */
bool tts_model_adopt(const char *engine_id, const char *model_id);

/**
 * Remove an installed model (files + neutral `.installed` manifest).
 * On Windows a live engine holding the files fails with an `InUse`
 * detail rather than corrupting anything.
 *
 * # Safety
 * Both pointers must be valid null-terminated C strings.
 */
bool tts_model_uninstall(const char *engine_id, const char *model_id);

/**
 * The engine's models directory as a filesystem path string (UTF-8;
 * `TTS_MODELS_DIR` override honored). NULL + error detail when the
 * engine is not compiled in.
 *
 * # Safety
 * `engine_id` must be a valid null-terminated C string.
 */
char *tts_models_dir(const char *engine_id);

/**
 * Case-insensitive substring search over every compiled-in catalogue
 * (id, name, language codes and names). `limit` <= 0 means 50.
 *
 * # Safety
 * `query` must be a valid null-terminated C string.
 */
char *tts_search_models_json(const char *query, int32_t limit);

/**
 * The ctx-free installed-voice catalogue: every INSTALLED local
 * model flattened into speakable voices — `engine`, `model`,
 * `voice`, `name`, `languages`. No credentials in the payload; pair
 * with [`tts_create_for_model`]. A UI's whole flow: list → pick →
 * create → set voice → speak.
 */
char *tts_installed_voice_catalog_json(void);

/**
 * Create an engine context for a catalogued model — the credentials
 * format stays private to the wrapper (#102 F5). The model must be
 * installed (or the engine's default lookup applies, same as
 * `tts_create` with `{"modelId": ...}`).
 *
 * # Safety
 * Both pointers must be valid null-terminated C strings.
 */
struct tts_ctx *tts_create_for_model(const char *engine_id, const char *model_id);

/**
 * Verify the context's credentials with an explicit "unverified"
 * state (GH #69).
 *
 * Returns:
 * - `1` — **Verified**: an authenticated check (or validated local
 *   setup) succeeded.
 * - `0` — **Rejected**: the provider refused the credentials.
 * - `2` — **Unverified**: no authenticated check is possible (static
 *   voice catalog, zero-credential engine, offline engine).
 *   Enumerating voices alone never turns this into Verified.
 * - `-1` — the check itself failed (e.g. required field missing,
 *   network unreachable); the detail is available from
 *   [`tts_get_last_error_detail_json`] with a stable code —
 *   `MissingConfiguration` carries the offending `fieldKey`.
 *
 * # Safety
 *
 * `ctx` must be a valid pointer from [`tts_create`].
 */
int32_t tts_check_credentials(struct tts_ctx *ctx);

/**
 * Pause in-progress speech.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_pause(struct tts_ctx *ctx);

/**
 * Resume paused speech.
 *
 * # Safety
 * `ctx` must be valid.
 */
void tts_resume(struct tts_ctx *ctx);

/**
 * Synthesize text to audio bytes without playback.
 * Writes a heap-allocated buffer to `*out_bytes` and its length to `*out_len`.
 * Caller must free with [`tts_free_bytes`].
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 * `ctx` must be valid. `out_bytes` and `out_len` must be non-null.
 */
int32_t tts_synth_to_bytes(struct tts_ctx *ctx,
                           const char *text,
                           uint8_t **out_bytes,
                           uintptr_t *out_len);

/**
 * Synthesize text to a playable WAV file without starting playback.
 * Supported by cloud and Sherpa-ONNX engines. Writes a heap-allocated
 * buffer to `*out_bytes` and its length to `*out_len`.
 * Caller must free with [`tts_free_bytes`].
 * Returns 0 on success, -1 on failure.
 *
 * # Safety
 * `ctx` must be valid. `out_bytes` and `out_len` must be non-null.
 */
int32_t tts_synth_to_wav(struct tts_ctx *ctx,
                         const char *text,
                         uint8_t **out_bytes,
                         uintptr_t *out_len);

/**
 * Free a buffer returned by [`tts_synth_to_bytes`] or [`tts_synth_to_wav`].
 *
 * # Safety
 * `bytes` must be from one of these functions with the matching `len`.
 */
void tts_free_bytes(uint8_t *bytes, uintptr_t len);

extern void *avsynth_create(void);

extern void avsynth_destroy(void *handle);

extern void avsynth_speak(void *handle,
                          const char *text,
                          const char *voice_id,
                          float rate,
                          float pitch,
                          float volume);

extern void avsynth_stop(void *handle);

extern void avsynth_pause(void *handle);

extern void avsynth_resume(void *handle);

extern int32_t avsynth_voice_count(void *handle);

extern int32_t avsynth_get_voice(void *handle,
                                 int32_t index,
                                 char *id_buf,
                                 int32_t id_buf_len,
                                 char *name_buf,
                                 int32_t name_buf_len,
                                 char *lang_buf,
                                 int32_t lang_buf_len);

/**
 * Engine ids whose cloners this build compiled in, as a JSON array —
 * `["qwen","elevenlabs","google","azure"]` plus `"qwen3-local"` when that
 * feature is on.
 *
 * Caller frees with [`crate::tts_free_string`].
 */
char *tts_cloning_engines(void);

/**
 * The consent script a gated engine (Google, Azure) needs recorded before
 * enrolment can start, as `{"script","locale","metadataKeys"}`, or JSON
 * `null` when the engine enrolls instantly. Ask this before recording so
 * the user reads the exact words.
 *
 * `credentials_json` is the engine's credentials object (same shape
 * `tts_create` takes). Caller frees with [`crate::tts_free_string`].
 */
char *tts_clone_consent_spec(const char *engine_id, const char *credentials_json);

/**
 * Enroll a voice with a cloning engine.
 *
 * `request_json` (camelCase): `name` (required), `source` (required —
 * path to an audio file, or an Apple Personal Voice "Recordings" zip),
 * `language` (BCP-47 hint), `transcript` (exact words of `source`; some
 * engines require it), `consentFile` + `consentMetadata` (required when
 * [`tts_clone_consent_spec`] returns a spec).
 *
 * Returns `{"handle": {...}}` or `{"jobId": "..."}`; poll the latter with
 * [`tts_poll_clone`]. The handle's `voice_id` is an ordinary voice string:
 * pass it to `tts_set_voice` (via the engine's normal credentials) to
 * speak with the cloned voice.
 *
 * Caller frees with [`crate::tts_free_string`].
 */
char *tts_clone_voice(const char *engine_id,
                      const char *credentials_json,
                      const char *request_json);

/**
 * Poll an asynchronous enrolment (Azure Personal Voice) started by
 * [`tts_clone_voice`] until it yields a handle or a terminal error.
 *
 * Caller frees with [`crate::tts_free_string`].
 */
char *tts_poll_clone(const char *engine_id, const char *credentials_json, const char *job_id);

/**
 * Delete an enrolled voice at the provider (quota hygiene). `handle_json`
 * is the `{"engine","voice_id","model"}` object a ready outcome returned.
 *
 * Caller frees with [`crate::tts_free_string`].
 */
char *tts_delete_clone(const char *engine_id,
                       const char *credentials_json,
                       const char *handle_json);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* TTS_WRAPPER_H */
