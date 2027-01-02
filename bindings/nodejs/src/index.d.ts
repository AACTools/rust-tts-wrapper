/**
 * Node.js bindings for the rust-tts-wrapper C ABI.
 * See bindings/README.md for the library-loading conventions.
 */

export interface TtsVoice {
  id: string;
  name: string;
  language: string;
  gender: string;
  engine: string;
}

export interface TtsEngineInfo {
  id: string;
  name: string;
  needsCredentials: boolean;
  credentialKeys: string[];
}

export interface WordBoundaryEvent {
  word: string;
  charOffset: number;
  charLen: number;
  startSec: number;
  endSec: number;
  /** true = proportional estimate, false = measured timings */
  estimated: boolean;
}

export interface MarkEvent {
  name: string;
  charOffset: number;
  startSec: number;
  endSec: number;
}

export interface VisemeEvent {
  id: number;
  offsetSec: number;
}

export interface TtsClientOptions {
  engineId?: string;
  credentials?: Record<string, string>;
}

/**
 * Stable error codes (GH #69) — append-only u32 values from the C ABI.
 * Runtime export is a frozen object (a const enum would break under
 * `isolatedModules`); compare with `===` against these values.
 */
export const TtsErrorCode: {
  readonly Unknown: 0;
  readonly MissingConfiguration: 1;
  readonly InvalidConfiguration: 2;
  readonly CredentialsRejected: 3;
  readonly NetworkError: 4;
  readonly ModelNotFound: 5;
  readonly MissingNativeDependency: 6;
  readonly EngineNotAvailable: 7;
  readonly LanguageNotSupported: 8;
  readonly EngineFailure: 9;
};

/** Structured error detail (GH #69): message is secret-redacted. */
export interface TtsErrorDetail {
  code: TtsErrorCode;
  codeName: string;
  message: string;
  displayMessage: string;
  engineId: string;
  /** Offending credential field (e.g. "subscriptionKey"), "" when n/a. */
  fieldKey: string;
}

/** Outcome of the tri-state credential check (GH #69). */
export type CredentialCheck =
  | { status: "verified" }
  | { status: "rejected" }
  | { status: "unverified" }
  | { status: "error"; error: TtsErrorDetail };

/** Control kind for a setup field (GH #68). */
export type SetupFieldKind =
  | "secret"
  | "filePath"
  | "directoryPath"
  | "url"
  | "choice"
  | "number"
  | "text";

/** One typed setup/credential field (GH #68). */
export interface TtsSetupField {
  key: string;
  label: string;
  kind: SetupFieldKind;
  required: boolean;
  defaultValue?: string;
  choices: string[];
  placeholder?: string;
  helpText?: string;
}

/** Engine capability flags (GH #68). */
export interface TtsEngineCapabilities {
  supportsRate: boolean;
  supportsPitch: boolean;
  supportsVolume: boolean;
  supportsWordTiming: boolean;
  supportsSsml: boolean;
  supportsStreaming: boolean;
  requiresInternet: boolean;
  /** Voice enumeration succeeds without authentication — listing
   * alone is not credential validation. */
  staticVoiceCatalog: boolean;
  notes?: string;
}

/** Full setup schema for one engine (GH #68). */
export interface TtsEngineSetup {
  id: string;
  name: string;
  needsCredentials: boolean;
  fields: TtsSetupField[];
  capabilities: TtsEngineCapabilities;
  /** Either/or groups: at least one field in each group is required. */
  requiredAny: string[][];
}

/** Error thrown by TtsClient operations; carries the stable code
 * (GH #69) when the native build provides it. */
export declare class TtsError extends Error {
  /** TtsErrorCode value (numeric) — see the TtsErrorCode export. */
  code: number;
  codeName: string;
  fieldKey: string;
  engineId: string;
  displayMessage: string | null;
}

/** One #102 catalogue entry (normalised). `availability` is one of
 * ready / needs_download / needs_bundle / needs_assets / unverified /
 * blocked / wrong_engine; `missing` (needs_assets) and `reason`
 * (blocked) carry the data companions. */
export interface LocalModel {
  engine: string;
  id: string;
  name: string;
  modelType: string;
  quality: string;
  languages: Array<{ code: string; name: string }>;
  numSpeakers: number;
  sampleRate: number;
  filesizeMb: number;
  license: string;
  installed: boolean;
  updateAvailable: boolean;
  experimental: boolean;
  availability: string;
  missing?: string[];
  reason?: string;
}

/** One speakable installed voice from the ctx-free catalogue (#102). */
export interface InstalledVoice {
  engine: string;
  model: string;
  voice: string;
  name: string;
  languages: Array<{ bcp47: string; display: string }>;
}

declare class TtsClient extends NodeJS.EventEmitter {
  constructor(options?: TtsClientOptions);

  speak(text: string): void;
  speakSsml(ssml: string): void;
  speakSync(text: string): void;
  synthToBytes(text: string): Buffer;
  /** Sample rate (Hz) of the PCM this client delivers; 0 when the engine
   * cannot say in advance (cloud engines) or no model is selected. */
  readonly sampleRate: number;

  stop(): void;
  pause(): void;
  resume(): void;

  setVoice(voiceId: string): void;
  setRate(rate: number): void;
  setPitch(pitch: number): void;
  setVolume(volume: number): void;

  getVoices(): TtsVoice[];
  /** Tri-state credential check (GH #69): static catalogs answer
   * "unverified" — enumerating them proves nothing about the key. */
  checkCredentials(): CredentialCheck;
  lastError(): string | null;
  /** Stable classification of the last error (0 = none, GH #69). */
  lastErrorCode(): TtsErrorCode;
  /** Structured detail of the last error, or null (GH #69). */
  lastErrorDetail(): TtsErrorDetail | null;
  close(): void;

  on(event: "audio", listener: (chunk: Buffer) => void): this;
  on(event: "boundary", listener: (ev: WordBoundaryEvent) => void): this;
  on(event: "mark", listener: (ev: MarkEvent) => void): this;
  on(event: "viseme", listener: (ev: VisemeEvent) => void): this;
  on(event: "start" | "end", listener: () => void): this;
  on(event: "error", listener: (message: string) => void): this;

  static listEngines(): TtsEngineInfo[];
  static engineCount(): number;
  /** Typed setup schema for every engine compiled into this build
   * (GH #68): render credential rows without a provider switch. */
  static engineSetups(): TtsEngineSetup[];
  /** The setup schema for one engine id, or null when unknown. */
  static engineSetup(engineId: string): TtsEngineSetup | null;
  static globalLastError(): string | null;
  static globalLastErrorCode(): TtsErrorCode;
  static globalLastErrorDetail(): TtsErrorDetail | null;

  // --- engine-agnostic local-model management (#102) -------------------

  /** The local-model catalogue (every compiled-in local engine when
   * engineId is omitted). An empty array is success. */
  static localModels(engineId?: string | null): LocalModel[];
  /** One catalogue entry, or null when unknown. */
  static localModel(engineId?: string | null, modelId: string): LocalModel | null;
  /** Case-insensitive substring search across every catalogue. */
  static searchModels(query: string, limit?: number): LocalModel[];
  /** The engine's models directory (TTS_MODELS_DIR honored), or null. */
  static modelsDir(engineId: string): string | null;
  /** The ctx-free installed-voice catalogue (no credentials payload). */
  static installedVoices(): InstalledVoice[];
  /** Install a model. Synchronous; callbacks fire on the caller's
   * thread; throws TtsError with the structured detail on failure. */
  static installModel(
    engineId: string,
    modelId: string,
    options?: {
      onProgress?: (fraction: number, stage: string) => void;
      cancelled?: () => boolean;
    },
  ): void;
  /** Adopt an existing model directory (validates files, writes the
   * neutral manifest) — for migrating an app's own layout (#106). */
  static adoptModel(engineId: string, modelId: string): void;
  /** Remove an installed model (files + neutral manifest). */
  static uninstallModel(engineId: string, modelId: string): void;
  /** Create a client for a catalogued model (credentials stay
   * private to the native layer — #102 F5). */
  static forModel(engineId: string, modelId: string): TtsClient;
}

/** A voice enrolled with a cloning engine. `voiceId` is an ordinary
 * voice string: pass it to a TtsClient for the same engine/credentials
 * via setVoice to speak with the cloned voice. `model` is set when the
 * provider binds voices to a specific model. */
export interface ClonedVoiceHandle {
  engine: string;
  voiceId: string;
  model: string | null;
}

/** The consent gate some engines impose before enrolment (Google/Azure):
 * the exact `script` to record, its `locale`, and the extra metadata
 * keys the enrolment must carry. */
export interface CloneConsentSpec {
  script: string;
  locale: string;
  metadataKeys: string[];
}

/** Enrolment outcome: exactly one of `handle` / `jobId` is set. */
export interface CloneOutcome {
  handle?: ClonedVoiceHandle;
  jobId?: string;
}

/** One enrolment request for VoiceCloner.cloneVoice. */
export interface CloneVoiceRequest {
  /** Display name for the voice. */
  name: string;
  /** Reference recording path, or an Apple Personal Voice "Recordings" zip. */
  source: string;
  /** BCP-47 hint for the recording; some providers require it. */
  language?: string;
  /** Exact transcript of `source`; some engines require it. */
  transcript?: string;
  /** Consent-script recording; required when cloneConsentSpec returns a spec. */
  consentFile?: string;
  /** Provider metadata for the consent recording. */
  consentMetadata?: Record<string, string>;
}

/** Voice enrolment over the tts_clone_* ABI. Every method throws
 * TtsError on failure (including builds without the `cloning` feature). */
export declare class VoiceCloner {
  /** Engine ids whose cloners this native build compiled in. */
  static cloningEngines(): string[];
  /** The consent script an engine needs recorded first, or null when it
   * enrolls instantly. Ask before recording anything. */
  static cloneConsentSpec(
    engineId: string,
    credentials?: Record<string, string> | null,
  ): CloneConsentSpec | null;
  /** Enroll a voice; returns {handle} or {jobId} (poll later). */
  static cloneVoice(
    engineId: string,
    credentials: Record<string, string> | null | undefined,
    request: CloneVoiceRequest,
  ): CloneOutcome;
  /** Poll an async enrolment (e.g. Azure) until it resolves. */
  static pollClone(
    engineId: string,
    credentials: Record<string, string> | null | undefined,
    jobId: string,
  ): CloneOutcome;
  /** Delete an enrolled voice at the provider (quota hygiene). */
  static deleteClone(
    engineId: string,
    credentials: Record<string, string> | null | undefined,
    handle: ClonedVoiceHandle,
  ): void;
}

/** Preload the shared library (throws with guidance if not found). */
export function loadLibrary(explicitPath?: string): unknown;

export declare const TtsClientConstructor: typeof TtsClient;
