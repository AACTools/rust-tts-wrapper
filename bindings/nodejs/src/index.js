// Node.js bindings for the rust-tts-wrapper C ABI.
//
// Architecture: dlopen the shared library at runtime (koffi) and wrap the
// flat C surface in an EventEmitter-based client. No native compilation
// is required for this package — the library is built once with cargo
// (see bindings/README.md) and located at load time.
//
// Library resolution order:
//   1. TTS_WRAPPER_LIB env var (absolute or relative path)
//   2. <pkg>/runtimes/<platform>/<name>  ( packaged layout )
//   3. <repo>/target/release/<name>      ( dev layout )
//   4. <repo>/target/debug/<name>
//   5. plain name (falls back to the OS loader's search path)

"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { EventEmitter } = require("node:events");
const koffi = require("koffi");

const PLATFORM_NAMES = {
  linux: "librust_tts_wrapper.so",
  darwin: "librust_tts_wrapper.dylib",
  win32: "rust_tts_wrapper.dll",
};

/**
 * Stable error codes (GH #69) — append-only u32 values from the C ABI.
 * Frozen object (not a const enum) so `isolatedModules` consumers and
 * plain JS both work.
 */
const TtsErrorCode = Object.freeze({
  Unknown: 0,
  MissingConfiguration: 1,
  InvalidConfiguration: 2,
  CredentialsRejected: 3,
  NetworkError: 4,
  ModelNotFound: 5,
  MissingNativeDependency: 6,
  EngineNotAvailable: 7,
  LanguageNotSupported: 8,
  EngineFailure: 9,
});

/** Known setup-field kinds (GH #68); anything else degrades to "text". */
const KINDS = new Set([
  "secret",
  "filePath",
  "directoryPath",
  "url",
  "choice",
  "number",
  "text",
]);

/** Resolve the shared library path for this platform. */
function resolveLibraryPath(explicit) {
  const candidates = [];
  if (explicit) {
    // An explicit path is a contract: fail loudly, never fall through.
    if (!fs.existsSync(explicit)) {
      throw new Error(`rust_tts_wrapper library not found at ${explicit}`);
    }
    return explicit;
  }
  const base = PLATFORM_NAMES[process.platform];
  if (!base) {
    throw new Error(`unsupported platform: ${process.platform}`);
  }
  const pkgRoot = path.join(__dirname, "..");
  const repoRoot = path.join(pkgRoot, "..", "..");
  candidates.push(path.join(pkgRoot, "runtimes", `${process.platform}-${process.arch}`, base));
  candidates.push(path.join(repoRoot, "target", "release", base));
  candidates.push(path.join(repoRoot, "target", "debug", base));
  candidates.push(base);
  for (const c of candidates) {
    if (!c.includes(path.sep)) return c; // bare name → OS search path
    if (fs.existsSync(c)) return c;
  }
  throw new Error(
    `rust_tts_wrapper library not found; set TTS_WRAPPER_LIB or build with cargo (tried: ${candidates.join(", ")})`,
  );
}

// koffi's named types AND callback prototypes are process-global:
// declare them exactly once, lazily.
let koffiTypes = null;
function getKoffiTypes() {
  if (koffiTypes) return koffiTypes;
  koffiTypes = {
    TtsVoice: koffi.struct("tts_voice", {
      id: koffi.pointer("const char"),
      name: koffi.pointer("const char"),
      language: koffi.pointer("const char"),
      gender: koffi.pointer("const char"),
      engine: koffi.pointer("const char"),
    }),
    TtsEngineInfo: koffi.struct("tts_engine_info", {
      id: koffi.pointer("const char"),
      name: koffi.pointer("const char"),
      needs_credentials: koffi.types.uint8,
      credential_keys_json: koffi.pointer("const char"),
    }),
    cbProtos: {
      audio: koffi.proto("void audio_cb(const uint8_t *data, uintptr_t len, void *userdata)"),
      boundary: koffi.proto(
        "void boundary_cb(const char *word, int32_t char_offset, int32_t char_len, float start_s, float end_s, int32_t estimated, void *userdata)",
      ),
      mark: koffi.proto(
        "void mark_cb(const char *name, int32_t char_offset, float start_s, float end_s, void *userdata)",
      ),
      viseme: koffi.proto("void viseme_cb(int32_t viseme_id, float offset_s, void *userdata)"),
      start: koffi.proto("void start_cb(void *userdata)"),
      end: koffi.proto("void end_cb(void *userdata)"),
      error: koffi.proto("void error_cb(const char *message, void *userdata)"),
      installProgress: koffi.proto(
        "void install_progress_cb(double fraction, const char *stage, void *userdata)",
      ),
      installCancel: koffi.proto("bool install_cancel_cb(void *userdata)"),
    },
  };
  return koffiTypes;
}

/** Load the C ABI. Exposed for tests and advanced embedding. */
function loadLibrary(explicitPath) {
  const libPath = resolveLibraryPath(explicitPath ?? process.env.TTS_WRAPPER_LIB);
  const lib = koffi.load(libPath);
  const { TtsVoice, TtsEngineInfo, cbProtos } = getKoffiTypes();

  const protos = {
    tts_create: lib.func("void *tts_create(const char *engine_id, const char *credentials_json)"),
    tts_destroy: lib.func("void tts_destroy(void *ctx)"),
    tts_speak: lib.func("int32_t tts_speak(void *ctx, const char *text)"),
    tts_speak_ssml: lib.func("int32_t tts_speak_ssml(void *ctx, const char *ssml)"),
    tts_speak_sync: lib.func("int32_t tts_speak_sync(void *ctx, const char *text)"),
    tts_stop: lib.func("void tts_stop(void *ctx)"),
    tts_pause: lib.func("void tts_pause(void *ctx)"),
    tts_resume: lib.func("void tts_resume(void *ctx)"),
    tts_synth_to_bytes: lib.func(
      "int32_t tts_synth_to_bytes(void *ctx, const char *text, _Out_ uint8_t **out_bytes, _Out_ uintptr_t *out_len)",
    ),
    tts_free_bytes: lib.func("void tts_free_bytes(uint8_t *bytes, uintptr_t len)"),
    tts_set_voice: lib.func("void tts_set_voice(void *ctx, const char *voice_id)"),
    tts_set_rate: lib.func("void tts_set_rate(void *ctx, float rate)"),
    tts_set_pitch: lib.func("void tts_set_pitch(void *ctx, float pitch)"),
    tts_engine_streams: lib.func("int32_t tts_engine_streams(void *ctx, float rate, float pitch)"),
    tts_get_sample_rate: lib.func("int32_t tts_get_sample_rate(void *ctx)"),
    tts_set_volume: lib.func("void tts_set_volume(void *ctx, float volume)"),
    tts_get_voices: lib.func(
      "int32_t tts_get_voices(void *ctx, _Out_ tts_voice **out_voices, _Out_ int32_t *out_count)",
    ),
    tts_free_voices: lib.func("void tts_free_voices(tts_voice *voices, int32_t count)"),
    tts_get_engine_count: lib.func("int32_t tts_get_engine_count()"),
    tts_get_engines: lib.func(
      "int32_t tts_get_engines(_Out_ tts_engine_info **out_engines, _Out_ int32_t *out_count)",
    ),
    tts_free_engines: lib.func("void tts_free_engines(tts_engine_info *engines, int32_t count)"),
    tts_get_last_error: lib.func("const char *tts_get_last_error(void *ctx)"),
  };

  const setters = {
    audio: lib.func("void tts_set_on_audio(void *ctx, audio_cb *cb, void *userdata)"),
    boundary: lib.func("void tts_set_on_boundary(void *ctx, boundary_cb *cb, void *userdata)"),
    mark: lib.func("void tts_set_on_mark(void *ctx, mark_cb *cb, void *userdata)"),
    viseme: lib.func("void tts_set_on_viseme(void *ctx, viseme_cb *cb, void *userdata)"),
    start: lib.func("void tts_set_on_start(void *ctx, start_cb *cb, void *userdata)"),
    end: lib.func("void tts_set_on_end(void *ctx, end_cb *cb, void *userdata)"),
    error: lib.func("void tts_set_on_error(void *ctx, error_cb *cb, void *userdata)"),
  };

  // The GH #68/#69 symbols are additive: an older native build (pre
  // PR #72) does not export them. Probe instead of letting the first
  // koffi lookup fail cryptically, and give the methods a clear error.
  const PARITY_PRECEDES = "native rust_tts_wrapper predates the GH #68/#69 ABI (PR #72); rebuild the library";
  const optional = (decl) => {
    try {
      return lib.func(decl);
    } catch {
      return null;
    }
  };
  // The #102 model-management symbols are additive (PR #103): probe
  // like the parity set so an older native build gets a clear error.
  const MODELS_PRECEDES =
    "native rust_tts_wrapper predates the #102 model-management ABI (PR #103); rebuild the library";
  const modelsFns = {
    tts_models_json: optional("void *tts_models_json(const char *engine_id)"),
    tts_model_info_json: optional(
      "void *tts_model_info_json(const char *engine_id, const char *model_id)",
    ),
    tts_model_install: optional(
      "bool tts_model_install(const char *engine_id, const char *model_id, install_progress_cb *progress, install_cancel_cb *cancelled, void *userdata)",
    ),
    tts_model_uninstall: optional(
      "bool tts_model_uninstall(const char *engine_id, const char *model_id)",
    ),
    tts_models_dir: optional("void *tts_models_dir(const char *engine_id)"),
    tts_search_models_json: optional(
      "void *tts_search_models_json(const char *query, int32_t limit)",
    ),
    tts_installed_voice_catalog_json: optional(
      "void *tts_installed_voice_catalog_json()",
    ),
    tts_model_adopt: optional(
      "bool tts_model_adopt(const char *engine_id, const char *model_id)",
    ),
    tts_create_for_model: optional(
      "void *tts_create_for_model(const char *engine_id, const char *model_id)",
    ),
  };
  const needModels = (name) => {
    if (!modelsFns[name]) throw new Error(MODELS_PRECEDES);
    return modelsFns[name];
  };
  const parity = {
    tts_get_last_error_code: optional("uint32_t tts_get_last_error_code(void *ctx)"),
    tts_get_last_error_detail_json: optional(
      "void *tts_get_last_error_detail_json(void *ctx)",
    ),
    tts_free_string: optional("void tts_free_string(void *s)"),
    tts_get_engine_setups_json: optional("void *tts_get_engine_setups_json()"),
    tts_check_credentials: optional("int32_t tts_check_credentials(void *ctx)"),
    // #179: the full language array per voice (the scalar struct carries
    // only the first). Optional so an older library still loads.
    tts_get_voices_json: optional("void *tts_get_voices_json(void *ctx)"),
  };
  const needParity = (name) => {
    if (!parity[name]) throw new Error(PARITY_PRECEDES);
    return parity[name];
  };
  // Voice-cloning symbols (tts_clone_*): additive like the sets above —
  // probe so an older native build gets a clear error.
  const CLONE_PRECEDES =
    "native rust_tts_wrapper predates the voice-cloning ABI (tts_clone_*); rebuild the library with the `cloning` feature";
  const cloneFns = {
    tts_cloning_engines: optional("void *tts_cloning_engines()"),
    tts_clone_consent_spec: optional(
      "void *tts_clone_consent_spec(const char *engine_id, const char *credentials_json)",
    ),
    tts_clone_voice: optional(
      "void *tts_clone_voice(const char *engine_id, const char *credentials_json, const char *request_json)",
    ),
    tts_poll_clone: optional(
      "void *tts_poll_clone(const char *engine_id, const char *credentials_json, const char *job_id)",
    ),
    tts_delete_clone: optional(
      "void *tts_delete_clone(const char *engine_id, const char *credentials_json, const char *handle_json)",
    ),
  };
  const needClone = (name) => {
    if (!cloneFns[name]) throw new Error(CLONE_PRECEDES);
    return cloneFns[name];
  };

  return {
    lib,
    libPath,
    protos,
    cbProtos,
    setters,
    parity: { fns: parity, needParity },
    models: { fns: modelsFns, needModels },
    clone: { fns: cloneFns, needClone },
    TtsVoice,
    TtsEngineInfo,
  };
}

// koffi auto-converts `const char *` return values and struct fields to
// JS strings (null when the pointer is null).
function cstr(s) {
  return s ?? "";
}

/**
 * Structured error with a stable code (GH #69). `code` mirrors the
 * C ABI's append-only u32; `fieldKey` names the offending settings row
 * for MissingConfiguration; `displayMessage` is safe to show (the raw
 * message is secret-redacted by the native layer).
 */
class TtsError extends Error {
  /**
   * @param {string} message fallback message (used when no structured
   *   detail is available)
   * @param {import("./index.d.ts").TtsErrorDetail|null} detail
   */
  constructor(message, detail) {
    super(detail && detail.message ? detail.message : message);
    this.name = "TtsError";
    this.code = detail ? detail.code : 0;
    this.codeName = detail ? detail.codeName : "Unknown";
    this.fieldKey = detail ? detail.fieldKey : "";
    this.engineId = detail ? detail.engineId : "";
    this.displayMessage =
      detail && detail.displayMessage && detail.displayMessage.length > 0
        ? detail.displayMessage
        : null;
  }
}

/**
 * Decode the NUL-terminated bytes behind the raw ABI pointer and free it.
 * The char array form stops at NUL without dereferencing a char ** or
 * reading a fixed-size block beyond the end of the allocation.
 */
function readOwnedCString(abi, ptr) {
  if (!ptr) return "";
  const freeString = abi.parity.needParity("tts_free_string");
  try {
    return koffi.decode(ptr, "char", -1);
  } finally {
    freeString(ptr);
  }
}

/**
 * Read an OWNED JSON string from the ABI and parse it (null on empty
 * or malformed — forward compatible).
 */
function readOwnedJson(abi, ptr) {
  const s = readOwnedCString(abi, ptr);
  if (!s.length) return null;
  try {
    return JSON.parse(s);
  } catch {
    return null;
  }
}

/**
 * Normalise one #102 catalogue entry: tolerant of missing properties
 * (forward compatible with newer natives).
 */
function normalizeModel(m) {
  return {
    engine: cstr(m.engine),
    id: cstr(m.id),
    name: cstr(m.name),
    modelType: cstr(m.model_type),
    quality: cstr(m.quality),
    languages: (Array.isArray(m.languages) ? m.languages : []).map((l) => ({
      code: cstr(l.code),
      name: cstr(l.name),
    })),
    numSpeakers: typeof m.num_speakers === "number" ? m.num_speakers : 1,
    sampleRate: typeof m.sample_rate === "number" ? m.sample_rate : 0,
    filesizeMb: typeof m.filesize_mb === "number" ? m.filesize_mb : 0,
    license: cstr(m.license),
    installed: m.installed === true,
    updateAvailable: m.update_available === true,
    experimental: m.experimental === true,
    availability: cstr(m.availability),
    missing: Array.isArray(m.missing) ? m.missing.map(cstr) : undefined,
    reason: typeof m.reason === "string" ? m.reason : undefined,
  };
}

/**
 * Read and parse an owned DETAIL JSON string, mapping the native shape
 * (`{"code","name","message",…}`) onto the public one (`codeName`) —
 * the one place the key differs (GH #73 review).
 */
function readOwnedDetail(abi, ptr) {
  const parsed = readOwnedJson(abi, ptr);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  return {
    code: typeof parsed.code === "number" ? parsed.code : 0,
    codeName: typeof parsed.name === "string" ? parsed.name : "Unknown",
    message: typeof parsed.message === "string" ? parsed.message : "",
    displayMessage:
      typeof parsed.displayMessage === "string" ? parsed.displayMessage : "",
    engineId: typeof parsed.engineId === "string" ? parsed.engineId : "",
    fieldKey: typeof parsed.fieldKey === "string" ? parsed.fieldKey : "",
  };
}

/**
 * Event-emitting client over one engine instance (a `tts_ctx`).
 *
 * Events: "audio" (Buffer), "boundary" ({word, charOffset, charLen,
 * startSec, endSec, estimated}), "mark" ({name, charOffset, startSec,
 * endSec}), "viseme" ({id, offsetSec}), "start", "end", "error" (string).
 */
class TtsClient extends EventEmitter {
  /**
   * @param {object} [options]
   * @param {string} [options.engineId="system"]
   * @param {Record<string, string>} [options.credentials]
   * @param {object} [options.library] preloaded ABI (from loadLibrary)
   */
  constructor({ engineId = "system", credentials = {}, library } = {}) {
    super();
    this._abi = library ?? loadLibrary();
    this._ctx = this._abi.protos.tts_create(
      engineId,
      JSON.stringify(credentials ?? {}),
    );
    if (!this._ctx) {
      // Global (create-time) error: attach the structured detail when
      // the native build provides it (GH #69).
      const detail = TtsClient.globalLastErrorDetail(this._abi);
      const fallback = `tts_create(${engineId}) failed: ${
        TtsClient.globalLastError(this._abi) ?? "unknown"
      }`;
      throw new TtsError(fallback, detail);
    }
    this._registered = []; // koffi callback handles kept alive
    this._closed = false;
    this._registerAllEvents();
  }

  // --- synthesis ---------------------------------------------------------

  speak(text) {
    this._throwIfClosed();
    const rc = this._abi.protos.tts_speak(this._ctx, text);
    if (rc !== 0) throw this._structuredError("tts_speak failed");
  }

  speakSsml(ssml) {
    this._throwIfClosed();
    const rc = this._abi.protos.tts_speak_ssml(this._ctx, ssml);
    if (rc !== 0) throw this._structuredError("tts_speak_ssml failed");
  }

  speakSync(text) {
    this._throwIfClosed();
    const rc = this._abi.protos.tts_speak_sync(this._ctx, text);
    if (rc !== 0) throw this._structuredError("tts_speak_sync failed");
  }

  /** Synthesise to a Buffer. Returns an empty Buffer on zero audio. */
  synthToBytes(text) {
    this._throwIfClosed();
    const out = [null];
    const outLen = [0n];
    const rc = this._abi.protos.tts_synth_to_bytes(this._ctx, text, out, outLen);
    if (rc !== 0) throw this._structuredError("tts_synth_to_bytes failed");
    const len = Number(outLen[0]);
    const ptr = out[0];
    if (!ptr || len === 0) return Buffer.alloc(0);
    try {
      return Buffer.from(koffi.decode(ptr, "uint8_t", Number(len)));
    } finally {
      this._abi.protos.tts_free_bytes(ptr, BigInt(len));
    }
  }

  // --- playback control --------------------------------------------------

  stop() {
    this._throwIfClosed();
    this._abi.protos.tts_stop(this._ctx);
  }
  pause() {
    this._throwIfClosed();
    this._abi.protos.tts_pause(this._ctx);
  }
  resume() {
    this._throwIfClosed();
    this._abi.protos.tts_resume(this._ctx);
  }

  // --- settings ----------------------------------------------------------

  setVoice(voiceId) {
    this._throwIfClosed();
    this._abi.protos.tts_set_voice(this._ctx, voiceId ?? "");
  }
  setRate(rate) {
    this._throwIfClosed();
    this._abi.protos.tts_set_rate(this._ctx, rate);
  }
  setPitch(pitch) {
    this._throwIfClosed();
    this._abi.protos.tts_set_pitch(this._ctx, pitch);
  }
  setVolume(volume) {
    this._throwIfClosed();
    this._abi.protos.tts_set_volume(this._ctx, volume);
  }
  /**
   * Whether this engine hands audio over live at this rate/pitch (#237).
   * False means it finishes (or buffers) the whole utterance first, so a
   * no-audio watchdog should split the text.
   */
  engineStreams(rate = 1.0, pitch = 1.0) {
    this._throwIfClosed();
    return this._abi.protos.tts_engine_streams(this._ctx, rate, pitch) !== 0;
  }

  /**
   * Sample rate (Hz) of the PCM16 mono audio this client's engine delivers
   * (`synthToBytes`, the audio callback): for a local model the model's own
   * rate (sherpa-onnx: the loaded model's rate once loaded, its registry
   * value before that), so an output converter can be sized before the first
   * request (#244). 0 when the engine cannot say in advance (cloud engines)
   * or no model is selected — then take the rate from the WAV `synthToWav`
   * returns.
   */
  get sampleRate() {
    this._throwIfClosed();
    return this._abi.protos.tts_get_sample_rate(this._ctx);
  }

  // --- enumeration -------------------------------------------------------

  /** The voices JSON (or null when the library predates it). */
  _voicesJson() {
    const fn = this._abi.parity.fns.tts_get_voices_json;
    if (!fn || !this._abi.parity.fns.tts_free_string) return null;
    const ptr = fn(this._ctx);
    if (!ptr) return null;
    try {
      // readOwnedCString decodes and frees the pointer.
      return JSON.parse(readOwnedCString(this._abi, ptr));
    } catch {
      return null;
    }
  }

  /** @returns {{id:string,name:string,language:string,gender:string,engine:string,defaultLanguage?:string,languages?:{bcp47:string,iso639_3:string,display:string}[]}[]} */
  getVoices() {
    this._throwIfClosed();
    const out = [null];
    const outCount = [0];
    const rc = this._abi.protos.tts_get_voices(this._ctx, out, outCount);
    if (rc !== 0) throw this._structuredError("tts_get_voices failed");
    const count = outCount[0];
    const arr = out[0];
    if (!arr || count <= 0) return [];
    try {
      const voices = koffi.decode(arr, this._abi.TtsVoice, count);
      const scalar = voices.map((v) => ({
        id: cstr(v.id),
        name: cstr(v.name),
        language: cstr(v.language),
        gender: cstr(v.gender),
        engine: cstr(v.engine),
      }));
      // #179: attach the full language array + default locale when the
      // native library exposes it (same order/identity as the scalar list).
      const jsonVoices = this._voicesJson();
      if (jsonVoices) {
        for (let i = 0; i < scalar.length && i < jsonVoices.length; i++) {
          scalar[i].defaultLanguage = jsonVoices[i].defaultLanguage;
          scalar[i].languages = jsonVoices[i].languages;
        }
      }
      return scalar;
    } finally {
      this._abi.protos.tts_free_voices(arr, count);
    }
  }

  /** @returns {{id:string,name:string,needsCredentials:boolean,credentialKeys:string[]}[]} */
  // --- engine-agnostic local-model management (#102) ------------------

  /**
   * The local-model catalogue. `engineId` null/undefined = every
   * compiled-in local engine. Returns normalised entries; an empty
   * array is success (no local engines in this build).
   * @param {string|null} [engineId]
   * @param {object} [library] preloaded ABI
   * @returns {Array<object>}
   */
  static localModels(engineId, library) {
    const a = library ?? loadLibrary();
    const ptr = a.models.needModels("tts_models_json")(engineId ?? null);
    const parsed = readOwnedJson(a, ptr);
    if (!Array.isArray(parsed)) {
      throw new TtsError("tts_models_json returned unparseable JSON");
    }
    return parsed.map(normalizeModel);
  }

  /**
   * One catalogue entry, or null when the id is unknown.
   * @param {string|null} engineId
   * @param {string} modelId
   * @param {object} [library]
   * @returns {object|null}
   */
  static localModel(engineId, modelId, library) {
    const a = library ?? loadLibrary();
    const ptr = a.models.needModels("tts_model_info_json")(engineId ?? null, modelId);
    const parsed = readOwnedJson(a, ptr);
    return parsed ? normalizeModel(parsed) : null;
  }

  /**
   * Case-insensitive substring search over every compiled-in catalogue.
   * @param {string} query
   * @param {number} [limit=50]
   * @param {object} [library]
   * @returns {Array<object>}
   */
  static searchModels(query, limit = 50, library) {
    const a = library ?? loadLibrary();
    const ptr = a.models.needModels("tts_search_models_json")(query, limit);
    const parsed = readOwnedJson(a, ptr);
    if (!Array.isArray(parsed)) {
      throw new TtsError("tts_search_models_json returned unparseable JSON");
    }
    return parsed.map(normalizeModel);
  }

  /**
   * The engine's models directory (TTS_MODELS_DIR honored), or null
   * when the engine has no model source in this build.
   * @param {string} engineId
   * @param {object} [library]
   * @returns {string|null}
   */
  static modelsDir(engineId, library) {
    const a = library ?? loadLibrary();
    const ptr = a.models.needModels("tts_models_dir")(engineId);
    const s = readOwnedCString(a, ptr);
    return s.length ? s : null;
  }

  /**
   * The ctx-free installed-voice catalogue (no credentials payload).
   * @param {object} [library]
   * @returns {Array<object>}
   */
  static installedVoices(library) {
    const a = library ?? loadLibrary();
    const ptr = a.models.needModels("tts_installed_voice_catalog_json")();
    const parsed = readOwnedJson(a, ptr);
    if (!Array.isArray(parsed)) {
      throw new TtsError("tts_installed_voice_catalog_json returned unparseable JSON");
    }
    return parsed.map((v) => ({
      engine: cstr(v.engine),
      model: cstr(v.model),
      voice: cstr(v.voice),
      name: cstr(v.name),
      languages: (Array.isArray(v.languages) ? v.languages : []).map((l) => ({
        bcp47: cstr(l.bcp47),
        display: cstr(l.display),
      })),
    }));
  }

  /**
   * Install a model. SYNCHRONOUS on the caller's thread; `onProgress`
   * (fraction, stage) and `cancelled` fire on that same thread.
   * Throws TtsError (network / checksum / insufficient disk /
   * install-in-progress / cancelled) with the structured detail.
   * @param {string} engineId
   * @param {string} modelId
   * @param {object} [options]
   * @param {(fraction: number, stage: string) => void} [options.onProgress]
   * @param {() => boolean} [options.cancelled]
   * @param {object} [options.library]
   */
  static installModel(engineId, modelId, { onProgress, cancelled, library } = {}) {
    const a = library ?? loadLibrary();
    const progressCb = onProgress
      ? a.cbProtos.installProgress((fraction, stage) => onProgress(fraction, cstr(stage)))
      : null;
    const cancelCb = cancelled ? a.cbProtos.installCancel(() => !!cancelled()) : null;
    const ok = a.models.needModels("tts_model_install")(
      engineId,
      modelId,
      progressCb,
      cancelCb,
      null,
    );
    if (!ok) {
      const detail = TtsClient.globalLastErrorDetail(a);
      throw new TtsError(
        `installing '${modelId}' failed: ${detail?.message ?? "unknown error"}`,
        detail,
      );
    }
  }

  /**
   * Adopt an EXISTING model directory at the engine's
   * `models_dir/<modelId>` as an installed model (#106): validates the
   * files and writes the neutral manifest. For migrating an app's own
   * model layout.
   * @param {string} engineId
   * @param {string} modelId
   * @param {object} [library]
   */
  static adoptModel(engineId, modelId, library) {
    const a = library ?? loadLibrary();
    const ok = a.models.needModels("tts_model_adopt")(engineId, modelId);
    if (!ok) {
      const detail = TtsClient.globalLastErrorDetail(a);
      throw new TtsError(
        `adopting '${modelId}' failed: ${detail?.message ?? "unknown error"}`,
        detail,
      );
    }
  }

  /**
   * Remove an installed model (files + neutral `.installed` manifest).
   * @param {string} engineId
   * @param {string} modelId
   * @param {object} [library]
   */
  static uninstallModel(engineId, modelId, library) {
    const a = library ?? loadLibrary();
    const ok = a.models.needModels("tts_model_uninstall")(engineId, modelId);
    if (!ok) {
      const detail = TtsClient.globalLastErrorDetail(a);
      throw new TtsError(
        `uninstalling '${modelId}' failed: ${detail?.message ?? "unknown error"}`,
        detail,
      );
    }
  }

  /**
   * Create a client for a catalogued model — the credentials format
   * stays private to the native layer (#102 F5).
   * @param {string} engineId
   * @param {string} modelId
   * @param {object} [library]
   * @returns {TtsClient}
   */
  static forModel(engineId, modelId, library) {
    const a = library ?? loadLibrary();
    const ctx = a.models.needModels("tts_create_for_model")(engineId, modelId);
    if (!ctx) {
      const detail = TtsClient.globalLastErrorDetail(a);
      throw new TtsError(
        `tts_create_for_model(${engineId}, ${modelId}) failed: ${
          TtsClient.globalLastError(a) ?? "unknown"
        }`,
        detail,
      );
    }
    const client = Object.create(TtsClient.prototype);
    EventEmitter.call(client);
    client._abi = a;
    client._ctx = ctx;
    client._registered = [];
    client._closed = false;
    client._registerAllEvents();
    return client;
  }

  static listEngines(abi) {
    const a = abi ?? loadLibrary();
    const out = [null];
    const outCount = [0];
    const rc = a.protos.tts_get_engines(out, outCount);
    if (rc !== 0) {
      throw new Error(TtsClient.globalLastError(a) ?? "tts_get_engines failed");
    }
    const count = outCount[0];
    const arr = out[0];
    if (!arr || count <= 0) return [];
    try {
      const engines = koffi.decode(arr, a.TtsEngineInfo, count);
      return engines.map((e) => ({
        id: cstr(e.id),
        name: cstr(e.name),
        needsCredentials: e.needs_credentials !== 0,
        credentialKeys: JSON.parse(cstr(e.credential_keys_json) || "[]"),
      }));
    } finally {
      a.protos.tts_free_engines(arr, count);
    }
  }

  static engineCount(abi) {
    return (abi ?? loadLibrary()).protos.tts_get_engine_count();
  }

  /**
   * Typed setup schema for every engine compiled into this build
   * (GH #68): fields with kinds (secret / filePath / directoryPath /
   * url / choice / number / text) + capability flags, so a settings UI
   * renders engine rows without a provider switch.
   */
  static engineSetups(abi) {
    const a = abi ?? loadLibrary();
    const ptr = a.parity.needParity("tts_get_engine_setups_json")();
    const parsed = readOwnedJson(a, ptr);
    if (!Array.isArray(parsed)) {
      throw new TtsError("tts_get_engine_setups_json returned unparseable JSON");
    }
    // Tolerant normalisation: unknown kinds degrade to "text", missing
    // properties get defaults (forward compatible with newer natives).
    return parsed.map((s) => ({
      id: cstr(s.id),
      name: cstr(s.name),
      needsCredentials: s.needsCredentials === true,
      fields: (Array.isArray(s.fields) ? s.fields : []).map((f) => ({
        key: cstr(f.key),
        label: cstr(f.label),
        kind: KINDS.has(f.kind) ? f.kind : "text",
        required: f.required === true,
        defaultValue: typeof f.defaultValue === "string" ? f.defaultValue : undefined,
        choices: Array.isArray(f.choices) ? f.choices.map(cstr) : [],
        placeholder: typeof f.placeholder === "string" ? f.placeholder : undefined,
        helpText: typeof f.helpText === "string" ? f.helpText : undefined,
      })),
      capabilities: {
        supportsRate: s.capabilities?.supportsRate === true,
        supportsPitch: s.capabilities?.supportsPitch === true,
        supportsVolume: s.capabilities?.supportsVolume === true,
        supportsWordTiming: s.capabilities?.supportsWordTiming === true,
        supportsSsml: s.capabilities?.supportsSsml === true,
        supportsStreaming: s.capabilities?.supportsStreaming === true,
        requiresInternet: s.capabilities?.requiresInternet === true,
        staticVoiceCatalog: s.capabilities?.staticVoiceCatalog === true,
        notes: typeof s.capabilities?.notes === "string" ? s.capabilities.notes : undefined,
      },
      requiredAny: Array.isArray(s.requiredAny)
        ? s.requiredAny.map((g) => (Array.isArray(g) ? g.map(cstr) : []))
        : [],
    }));
  }

  /** The setup schema for one engine id, or null when unknown (GH #68). */
  static engineSetup(engineId, abi) {
    return TtsClient.engineSetups(abi).find((s) => s.id === engineId) ?? null;
  }

  // --- errors / lifecycle ------------------------------------------------

  lastError() {
    return this._lastError();
  }

  /** Stable classification of the last error (0 = none, GH #69). */
  lastErrorCode() {
    this._throwIfClosed();
    return this._abi.parity.needParity("tts_get_last_error_code")(this._ctx);
  }

  /** Structured detail of the last error, or null (GH #69). */
  lastErrorDetail() {
    this._throwIfClosed();
    const ptr = this._abi.parity.needParity("tts_get_last_error_detail_json")(this._ctx);
    return readOwnedDetail(this._abi, ptr);
  }

  /**
   * Tri-state credential check (GH #69): "verified" | "rejected" |
   * "unverified" | { status: "error", error }. Static catalogs answer
   * "unverified" — enumerating them proves nothing about the key.
   */
  checkCredentials() {
    this._throwIfClosed();
    const rc = this._abi.parity.needParity("tts_check_credentials")(this._ctx);
    switch (rc) {
      case 1:
        return { status: "verified" };
      case 0:
        return { status: "rejected" };
      case 2:
        return { status: "unverified" };
      default:
        return { status: "error", error: this.lastErrorDetail() };
    }
  }

  static globalLastError(abi) {
    const p = (abi ?? loadLibrary()).protos.tts_get_last_error(null);
    const s = cstr(p);
    return s.length ? s : null;
  }

  /** Stable code of the global (create-time) error, 0 = none (GH #69). */
  static globalLastErrorCode(abi) {
    return (abi ?? loadLibrary()).parity.needParity("tts_get_last_error_code")(null);
  }

  /** Structured detail of the global error, or null (GH #69). */
  static globalLastErrorDetail(abi) {
    const a = abi ?? loadLibrary();
    const ptr = a.parity.needParity("tts_get_last_error_detail_json")(null);
    return readOwnedDetail(a, ptr);
  }

  close() {
    if (this._closed) return;
    this._closed = true;
    // Clear every callback so no dangling trampoline fires after destroy.
    for (const key of Object.keys(this._abi.setters)) {
      try {
        this._abi.setters[key](this._ctx, null, null);
      } catch {
        /* best effort */
      }
    }
    for (const handle of this._registered) {
      try {
        koffi.unregister(handle);
      } catch {
        /* best effort */
      }
    }
    this._registered = [];
    this._abi.protos.tts_destroy(this._ctx);
    this._ctx = null;
  }

  [Symbol.dispose]() {
    this.close();
  }

  // --- internal ----------------------------------------------------------

  _lastError() {
    const p = this._abi.protos.tts_get_last_error(this._ctx);
    const s = cstr(p);
    return s.length ? s : null;
  }

  /** Build a TtsError carrying the structured detail (GH #69). */
  _structuredError(fallback) {
    return new TtsError(`${this._lastError() ?? fallback}`, this.lastErrorDetail());
  }

  _throwIfClosed() {
    if (this._closed) throw new Error("TtsClient is closed");
  }

  _registerAllEvents() {
    const { cbProtos, setters } = this._abi;

    const reg = (key, fn) => {
      const handle = koffi.register(fn, koffi.pointer(cbProtos[key]));
      this._registered.push(handle);
      setters[key](this._ctx, handle, null);
    };

    reg("audio", (data, len) => {
      const n = Number(len);
      this.emit("audio", n > 0 && data ? Buffer.from(data.subarray(0, n)) : Buffer.alloc(0));
    });
    reg("boundary", (word, charOffset, charLen, startS, endS, estimated) => {
      this.emit("boundary", {
        word: cstr(word),
        charOffset,
        charLen,
        startSec: startS,
        endSec: endS,
        estimated: estimated !== 0,
      });
    });
    reg("mark", (name, charOffset, startS, endS) => {
      this.emit("mark", {
        name: cstr(name),
        charOffset,
        startSec: startS,
        endSec: endS,
      });
    });
    reg("viseme", (id, offsetS) => {
      this.emit("viseme", { id, offsetSec: offsetS });
    });
    reg("start", () => this.emit("start"));
    reg("end", () => this.emit("end"));
    reg("error", (msg) => this.emit("error", cstr(msg)));
  }
}

/**
 * Read an owned clone-ABI JSON string: a `{"error": …}` envelope becomes
 * a TtsError (including builds without the `cloning` feature, which
 * answer every clone call that way). Returns the parsed value (which may
 * legitimately be null for the consent-spec answer).
 */
function readCloneJson(abi, ptr, fnName) {
  if (!ptr) throw new TtsError(`${fnName} returned null`);
  const parsed = readOwnedJson(abi, ptr);
  if (parsed && typeof parsed === "object" && typeof parsed.error === "string") {
    throw new TtsError(parsed.error);
  }
  return parsed;
}

/** Normalise a clone outcome: `{handle}` or `{jobId}` (exactly one set). */
function normalizeCloneOutcome(parsed, fnName) {
  if (parsed && typeof parsed === "object") {
    if (parsed.handle && typeof parsed.handle === "object") {
      const h = parsed.handle;
      return {
        handle: {
          engine: cstr(h.engine),
          voiceId: cstr(h.voice_id),
          model: typeof h.model === "string" ? h.model : null,
        },
      };
    }
    if (typeof parsed.jobId === "string") {
      return { jobId: parsed.jobId };
    }
  }
  throw new TtsError(`${fnName}: unexpected response shape`);
}

/**
 * Voice enrolment over the tts_clone_* ABI: bank a voice once with a
 * cloning-capable engine, then speak with it through TtsClient using the
 * returned handle's voiceId. All methods throw TtsError on failure and
 * accept an optional preloaded ABI as the last argument.
 */
class VoiceCloner {
  /** Engine ids whose cloners this native build compiled in. */
  static cloningEngines(abi) {
    const a = abi ?? loadLibrary();
    const parsed = readCloneJson(a, a.clone.needClone("tts_cloning_engines")(), "tts_cloning_engines");
    if (!Array.isArray(parsed)) {
      throw new TtsError("tts_cloning_engines returned unparseable JSON");
    }
    return parsed.map(cstr);
  }

  /**
   * The consent script `engineId` needs recorded before enrolment
   * (Google/Azure), or null when it enrolls instantly. Ask before
   * recording anything.
   */
  static cloneConsentSpec(engineId, credentials, abi) {
    const a = abi ?? loadLibrary();
    const parsed = readCloneJson(
      a,
      a.clone.needClone("tts_clone_consent_spec")(
        engineId,
        JSON.stringify(credentials ?? {}),
      ),
      "tts_clone_consent_spec",
    );
    if (parsed === null) return null;
    if (typeof parsed !== "object") {
      throw new TtsError("tts_clone_consent_spec returned unparseable JSON");
    }
    return {
      script: cstr(parsed.script),
      locale: cstr(parsed.locale),
      metadataKeys: Array.isArray(parsed.metadataKeys) ? parsed.metadataKeys.map(cstr) : [],
    };
  }

  /**
   * Enroll a voice. `request`: {name, source (audio path or Personal
   * Voice zip), language?, transcript?, consentFile?, consentMetadata?}.
   * Returns {handle} or {jobId} (poll later).
   */
  static cloneVoice(engineId, credentials, request, abi) {
    const a = abi ?? loadLibrary();
    const parsed = readCloneJson(
      a,
      a.clone.needClone("tts_clone_voice")(
        engineId,
        JSON.stringify(credentials ?? {}),
        JSON.stringify(request ?? {}),
      ),
      "tts_clone_voice",
    );
    return normalizeCloneOutcome(parsed, "tts_clone_voice");
  }

  /** Poll an async enrolment (e.g. Azure) until it resolves. */
  static pollClone(engineId, credentials, jobId, abi) {
    const a = abi ?? loadLibrary();
    const parsed = readCloneJson(
      a,
      a.clone.needClone("tts_poll_clone")(
        engineId,
        JSON.stringify(credentials ?? {}),
        jobId,
      ),
      "tts_poll_clone",
    );
    return normalizeCloneOutcome(parsed, "tts_poll_clone");
  }

  /** Delete an enrolled voice at the provider (quota hygiene). */
  static deleteClone(engineId, credentials, handle, abi) {
    const a = abi ?? loadLibrary();
    readCloneJson(
      a,
      a.clone.needClone("tts_delete_clone")(
        engineId,
        JSON.stringify(credentials ?? {}),
        JSON.stringify({
          engine: handle?.engine ?? "",
          voice_id: handle?.voiceId ?? "",
          model: handle?.model ?? null,
        }),
      ),
      "tts_delete_clone",
    );
  }
}

module.exports = { TtsClient, VoiceCloner, TtsError, TtsErrorCode, loadLibrary, resolveLibraryPath };
