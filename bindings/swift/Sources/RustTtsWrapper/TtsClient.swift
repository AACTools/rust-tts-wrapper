import Foundation
// Two supported integrations:
//  * SwiftPM (this package): the CRustTtsWrapper C target wraps the
//    cbindgen header (symlinked from include/tts_wrapper.h).
//  * Xcode: embed TtsClient.swift in a project that also builds the Rust
//    staticlib and imports the header under the crate's module name.
#if canImport(CRustTtsWrapper)
import CRustTtsWrapper
typealias TtsVoiceC = tts_voice
typealias TtsEngineInfoC = tts_engine_info
#elseif canImport(rust_tts_wrapper)
import rust_tts_wrapper
typealias TtsVoiceC = tts_voice
typealias TtsEngineInfoC = tts_engine_info
#endif

/// One language of a voice (#179): BCP-47 tag, ISO 639-3 code and the
/// human-readable display name.
public struct TtsLanguage: Sendable, Hashable {
    public let bcp47: String
    public let iso639_3: String
    public let display: String

    public init(bcp47: String, iso639_3: String, display: String) {
        self.bcp47 = bcp47
        self.iso639_3 = iso639_3
        self.display = display
    }
}

/// High-level voice descriptor returned by `TtsClient.getVoices()`.
public struct TtsVoice: Sendable, Hashable {
    public let id: String
    public let name: String
    /// The first (default) language, as the scalar C ABI reports it.
    public let language: String
    public let gender: String
    public let engine: String
    /// The default locale's BCP-47 tag (#179).
    public let defaultLanguage: String
    /// The FULL language array (#179) — `language` carries only the first.
    public let languages: [TtsLanguage]

    public init(
        id: String, name: String, language: String, gender: String, engine: String,
        defaultLanguage: String = "", languages: [TtsLanguage] = []
    ) {
        self.id = id
        self.name = name
        self.language = language
        self.gender = gender
        self.engine = engine
        self.defaultLanguage = defaultLanguage
        self.languages = languages
    }
}

/// High-level engine descriptor returned by `TtsClient.listEngines()`.
public struct TtsEngineInfo: Sendable, Hashable {
    public let id: String
    public let name: String
    public let needsCredentials: Bool
    /// Parsed list of credential keys.
    public let credentialKeys: [String]

    public init(id: String, name: String, needsCredentials: Bool, credentialKeys: [String]) {
        self.id = id
        self.name = name
        self.needsCredentials = needsCredentials
        self.credentialKeys = credentialKeys
    }
}

/// Error surfaced by the Rust backend. The message comes from
/// `tts_get_last_error` on the owning context; when the native build
/// provides structured detail (GH #69) the stable `code`, `fieldKey`,
/// `engineId` and `displayMessage` are populated too.
public struct TtsError: Error, CustomStringConvertible {
    public let message: String
    /// Stable classification (`TtsErrorCode.rawValue`, 0 = unknown).
    public let code: UInt32
    public let fieldKey: String
    public let engineId: String
    /// Safe, display-ready hint (nil when unavailable).
    public let displayMessage: String?

    public init(_ message: String, detail: TtsErrorDetail? = nil) {
        self.message = detail?.message.isEmpty == false ? detail!.message : message
        self.code = detail?.code ?? 0
        self.fieldKey = detail?.fieldKey ?? ""
        self.engineId = detail?.engineId ?? ""
        self.displayMessage = detail?.displayMessage.isEmpty == false ? detail!.displayMessage : nil
    }

    public init(_ message: String) {
        self.init(message, detail: nil)
    }

    public var description: String { message }
}

/// Stable error codes (GH #69) — append-only u32 from the C ABI.
public enum TtsErrorCode: UInt32, Sendable {
    case unknown = 0
    case missingConfiguration = 1
    case invalidConfiguration = 2
    case credentialsRejected = 3
    case networkError = 4
    case modelNotFound = 5
    case missingNativeDependency = 6
    case engineNotAvailable = 7
    case languageNotSupported = 8
    case engineFailure = 9

    /// Tolerant mapping: unknown values (newer native builds) degrade
    /// to `.unknown` instead of failing.
    public static func from(_ raw: UInt32) -> TtsErrorCode {
        TtsErrorCode(rawValue: raw) ?? .unknown
    }
}

/// Structured error detail (GH #69): the message is secret-redacted.
public struct TtsErrorDetail: Sendable, Hashable {
    public let code: UInt32
    public let codeName: String
    public let message: String
    public let displayMessage: String
    public let engineId: String
    public let fieldKey: String
}

/// Tri-state credential check outcome (GH #69): static catalogs answer
/// `unverified` — enumerating them proves nothing about the key.
public enum CredentialStatus: String, Sendable {
    case verified
    case rejected
    case unverified
}

/// Result of `TtsClient.checkCredentials()`.
public enum CredentialCheckResult: Sendable {
    case verified
    case rejected
    case unverified
    /// The check itself failed (missing field, unreachable provider) —
    /// carries the structured detail.
    case checkFailed(TtsErrorDetail)
}

/// Control kind for a setup field (GH #68). Unknown kinds from newer
/// native builds decode as `.text`.
public enum TtsSetupFieldKind: String, Sendable {
    case secret
    case filePath
    case directoryPath
    case url
    case choice
    case number
    case text
}

/// One typed setup/credential field (GH #68).
public struct TtsSetupField: Sendable, Hashable {
    public let key: String
    public let label: String
    public let kind: TtsSetupFieldKind
    public let required: Bool
    public let defaultValue: String?
    public let choices: [String]
    public let placeholder: String?
    public let helpText: String?
}

/// Engine capability flags (GH #68).
public struct TtsEngineCapabilities: Sendable, Hashable {
    public let supportsRate: Bool
    public let supportsPitch: Bool
    public let supportsVolume: Bool
    public let supportsWordTiming: Bool
    public let supportsSsml: Bool
    public let supportsStreaming: Bool
    public let requiresInternet: Bool
    /// Voice enumeration succeeds without authentication — listing
    /// alone is not credential validation.
    public let staticVoiceCatalog: Bool
    public let notes: String?
}

/// Full setup schema for one engine (GH #68).
public struct TtsEngineSetup: Sendable, Hashable {
    public let id: String
    public let name: String
    public let needsCredentials: Bool
    public let fields: [TtsSetupField]
    public let capabilities: TtsEngineCapabilities
    /// Either/or groups: at least one field in each group is required.
    public let requiredAny: [[String]]
}

/// Strongly-typed closure aliases.
public typealias AudioCallback = @Sendable (Data) -> Void
/// - Parameters:
///   - word: the word being spoken
///   - charOffset/charLen: source-text position (-1 when unknown)
///   - start/end: audio position in seconds
///   - estimated: true = proportional estimate; false = measured timings
public typealias BoundaryCallback = @Sendable (
    _ word: String, _ charOffset: Int32, _ charLen: Int32,
    _ start: Double, _ end: Double, _ estimated: Bool
) -> Void
public typealias MarkCallback = @Sendable (
    _ name: String, _ charOffset: Int32, _ start: Double, _ end: Double
) -> Void
public typealias VisemeCallback = @Sendable (_ visemeId: Int32, _ offsetSec: Double) -> Void
public typealias LifecycleCallback = @Sendable () -> Void
public typealias ErrorCallback = @Sendable (_ error: String) -> Void

/// A voice enrolled with a cloning engine. `voiceId` is an ordinary voice
/// string: pass it to a `TtsClient` created with the same engine and
/// credentials (`setVoice`) to speak with the cloned voice. `model` is
/// set when the provider binds voices to a specific model.
public struct ClonedVoiceHandle: Sendable, Hashable {
    public var engine: String
    public var voiceId: String
    public var model: String?

    public init(engine: String, voiceId: String, model: String? = nil) {
        self.engine = engine
        self.voiceId = voiceId
        self.model = model
    }
}

/// The consent gate some engines impose before enrolment (Google Instant
/// Custom Voice, Azure Personal Voice): the exact `script` the user must
/// record, its `locale`, and the extra `metadataKeys` the enrolment
/// request must carry. Ask `VoiceCloner.consentSpec` before recording.
public struct CloneConsentSpec: Sendable, Hashable {
    public var script: String
    public var locale: String
    public var metadataKeys: [String]

    public init(script: String, locale: String, metadataKeys: [String] = []) {
        self.script = script
        self.locale = locale
        self.metadataKeys = metadataKeys
    }
}

/// Result of an enrolment attempt or poll.
public enum CloneOutcome: Sendable, Hashable {
    /// The voice is enrolled and ready to speak with.
    case ready(ClonedVoiceHandle)
    /// The provider is still enrolling (Azure); poll again with the job id.
    case pending(jobId: String)
}

/// One enrolment request for `VoiceCloner.cloneVoice`.
public struct CloneVoiceRequest: Sendable {
    /// Display name for the voice (also seeds provider-side names).
    public var name: String
    /// Reference recording path, or an Apple Personal Voice "Recordings" zip.
    public var source: String
    /// BCP-47 hint for the recording; some providers require it.
    public var language: String?
    /// Exact transcript of `source`; some engines require it.
    public var transcript: String?
    /// Consent-script recording; required when the engine has a spec.
    public var consentFile: String?
    /// Provider metadata for the consent recording (locale, talent name, …).
    public var consentMetadata: [String: String]?

    public init(
        name: String,
        source: String,
        language: String? = nil,
        transcript: String? = nil,
        consentFile: String? = nil,
        consentMetadata: [String: String]? = nil
    ) {
        self.name = name
        self.source = source
        self.language = language
        self.transcript = transcript
        self.consentFile = consentFile
        self.consentMetadata = consentMetadata
    }
}

/// Voice enrolment over the `tts_clone_*` ABI: bank a voice once with a
/// cloning-capable engine, then speak with it through the ordinary
/// `TtsClient` surface using the returned handle's `voiceId`. Every
/// method throws `TtsError` on failure (including builds compiled
/// without the `cloning` feature, which answer every call that way).
public enum VoiceCloner {
    /// Engine ids whose cloners this native build compiled in.
    public static func cloningEngines() throws -> [String] {
        let parsed = try call("tts_cloning_engines") { tts_cloning_engines() }
        guard let arr = parsed as? [Any] else {
            throw TtsError("tts_cloning_engines returned unparseable JSON")
        }
        return arr.compactMap { $0 as? String }
    }

    /// The consent script `engineId` needs recorded before enrolment, or
    /// `nil` when the engine enrolls instantly.
    public static func consentSpec(
        engineId: String, credentials: [String: String] = [:]
    ) throws -> CloneConsentSpec? {
        let credsJson = credentialsJSON(credentials)
        let parsed = try call("tts_clone_consent_spec") {
            engineId.withCString { e in credsJson.withCString { c in tts_clone_consent_spec(e, c) } }
        }
        guard let parsed else { return nil }
        guard let dict = parsed as? [String: Any] else {
            throw TtsError("tts_clone_consent_spec returned unparseable JSON")
        }
        return CloneConsentSpec(
            script: dict["script"] as? String ?? "",
            locale: dict["locale"] as? String ?? "",
            metadataKeys: (dict["metadataKeys"] as? [Any])?.compactMap { $0 as? String } ?? []
        )
    }

    /// Enroll a voice with `engineId`; `.pending` means poll `pollClone`.
    public static func cloneVoice(
        engineId: String,
        credentials: [String: String] = [:],
        request: CloneVoiceRequest
    ) throws -> CloneOutcome {
        var req: [String: Any] = ["name": request.name, "source": request.source]
        if let language = request.language { req["language"] = language }
        if let transcript = request.transcript { req["transcript"] = transcript }
        if let consentFile = request.consentFile { req["consentFile"] = consentFile }
        if let consentMetadata = request.consentMetadata { req["consentMetadata"] = consentMetadata }
        let reqJson = (try? JSONSerialization.data(withJSONObject: req))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let credsJson = credentialsJSON(credentials)
        let parsed = try call("tts_clone_voice") {
            engineId.withCString { e in
                credsJson.withCString { c in
                    reqJson.withCString { r in tts_clone_voice(e, c, r) }
                }
            }
        }
        return try outcome(parsed, "tts_clone_voice")
    }

    /// Poll an async enrolment (e.g. Azure) until it resolves.
    public static func pollClone(
        engineId: String,
        credentials: [String: String] = [:],
        jobId: String
    ) throws -> CloneOutcome {
        let credsJson = credentialsJSON(credentials)
        let parsed = try call("tts_poll_clone") {
            engineId.withCString { e in credsJson.withCString { c in jobId.withCString { j in tts_poll_clone(e, c, j) } } }
        }
        return try outcome(parsed, "tts_poll_clone")
    }

    /// Delete an enrolled voice at the provider (quota hygiene).
    public static func deleteClone(
        engineId: String,
        credentials: [String: String] = [:],
        handle: ClonedVoiceHandle
    ) throws {
        var handleObj: [String: Any] = ["engine": handle.engine, "voice_id": handle.voiceId]
        if let model = handle.model {
            handleObj["model"] = model
        } else {
            handleObj["model"] = NSNull()
        }
        let handleJson = (try? JSONSerialization.data(withJSONObject: handleObj))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let credsJson = credentialsJSON(credentials)
        _ = try call("tts_delete_clone") {
            engineId.withCString { e in
                credsJson.withCString { c in
                    handleJson.withCString { h in tts_delete_clone(e, c, h) }
                }
            }
        }
    }

    // --- helpers ---------------------------------------------------------

    private static func credentialsJSON(_ credentials: [String: String]) -> String {
        (try? JSONSerialization.data(withJSONObject: credentials))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    /// Run one clone-ABI call: copy + free the owned JSON string, turn
    /// the `{"error": …}` envelope into a throw, and hand back the parsed
    /// value (`nil` for a JSON `null` answer, e.g. no consent spec).
    private static func call(
        _ fnName: String,
        _ body: () -> UnsafeMutablePointer<CChar>?
    ) throws -> Any? {
        guard let ptr = body() else {
            throw TtsError("\(fnName) returned null")
        }
        defer { tts_free_string(ptr) }
        let json = String(cString: ptr)
        if json == "null" { return nil }
        guard let data = json.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data) else {
            throw TtsError("\(fnName) returned unparseable JSON")
        }
        if let dict = parsed as? [String: Any], let err = dict["error"] as? String {
            throw TtsError(err)
        }
        return parsed
    }

    private static func outcome(_ parsed: Any?, _ fnName: String) throws -> CloneOutcome {
        guard let dict = parsed as? [String: Any] else {
            throw TtsError("\(fnName): unexpected response shape")
        }
        if let h = dict["handle"] as? [String: Any] {
            return .ready(ClonedVoiceHandle(
                engine: h["engine"] as? String ?? "",
                voiceId: h["voice_id"] as? String ?? "",
                model: h["model"] as? String
            ))
        }
        if let jobId = dict["jobId"] as? String {
            return .pending(jobId: jobId)
        }
        throw TtsError("\(fnName): unexpected response shape")
    }
}

/// High-level Swift client for rust-tts-wrapper.
///
/// Wraps a single engine instance (`tts_ctx *` on the C side) and exposes it
/// as a `Sendable` value type backed by a class for shared mutable state.
public final class TtsClient: @unchecked Sendable {
    private var ctx: OpaquePointer?
    // Strong refs to the boxed callback contexts so the C function pointer
    // remains valid for as long as the client lives.
    private var audioBox: CallbackBox<AudioCallback>?
    private var boundaryBox: CallbackBox<BoundaryCallback>?
    private var markBox: CallbackBox<MarkCallback>?
    private var visemeBox: CallbackBox<VisemeCallback>?
    private var startBox: CallbackBox<LifecycleCallback>?
    private var endBox: CallbackBox<LifecycleCallback>?
    private var errorBox: CallbackBox<ErrorCallback>?

    public init(engineId: String = "system", credentials: [String: String] = [:]) throws {
        let credsJson = (try? JSONSerialization.data(withJSONObject: credentials))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        ctx = engineId.withCString { enginePtr in
            credsJson.withCString { credsPtr in
                tts_create(enginePtr, credsPtr)
            }
        }
        if ctx == nil {
            // GH #69: carry the structured create-time detail when the
            // native build provides it.
            let detail = Self.getGlobalLastErrorDetail()
            let fallback = "Failed to create engine '\(engineId)': \(Self.getGlobalLastError() ?? "unknown")"
            throw TtsError(fallback, detail: detail)
        }
    }

    /// Adopt an already-created context (#102 `createForModel`).
    internal init(adopting ctx: OpaquePointer?) {
        self.ctx = ctx
    }

    deinit { close() }

    public func close() {
        if let ctx { tts_destroy(ctx) }
        ctx = nil
    }

    // --- synthesis -----------------------------------------------------

    /// Speak asynchronously (engine-defined).
    public func speak(_ text: String) throws {
        guard let ctx else { throw TtsError("client closed") }
        let rc = text.withCString { tts_speak(ctx, $0) }
        if rc != 0 { throw structuredError("speak failed") }
    }

    /// Speak pre-built SSML (GH #73). Prosody wrapping is bypassed —
    /// callers embed rate/pitch/volume themselves; engines that parse
    /// no SSML get it translated to their model-matched dialect.
    public func speakSsml(_ ssml: String) throws {
        guard let ctx else { throw TtsError("client closed") }
        let rc = ssml.withCString { tts_speak_ssml(ctx, $0) }
        if rc != 0 { throw structuredError("speak_ssml failed") }
    }

    /// Speak synchronously (block until done).
    public func speakSync(_ text: String) throws {
        guard let ctx else { throw TtsError("client closed") }
        let rc = text.withCString { tts_speak_sync(ctx, $0) }
        if rc != 0 { throw structuredError("speak_sync failed") }
    }

    /// Synthesise to a byte buffer.
    public func synthToBytes(_ text: String) throws -> Data {
        try synthesize(text, wav: false)
    }

    /// Synthesize playable WAV data without starting playback.
    /// Supports cloud and Sherpa-ONNX engines and preserves the audio sample rate.
    public func synthToWav(_ text: String) throws -> Data {
        try synthesize(text, wav: true)
    }

    private func synthesize(_ text: String, wav: Bool) throws -> Data {
        guard let ctx else { throw TtsError("client closed") }
        var bufPtr: UnsafeMutablePointer<UInt8>?
        var length: UInt = 0
        let synth = wav ? tts_synth_to_wav : tts_synth_to_bytes
        let rc = text.withCString { textPtr in
            synth(ctx, textPtr, &bufPtr, &length)
        }
        if rc != 0 {
            throw structuredError(wav ? "synth_to_wav failed" : "synth_to_bytes failed")
        }
        guard let buf = bufPtr, length > 0 else { return Data() }
        defer { tts_free_bytes(buf, length) }
        return Data(bytes: buf, count: Int(length))
    }

    // --- playback control ---------------------------------------------

    public func stop() {
        guard let ctx else { return }
        tts_stop(ctx)
    }

    public func pause() {
        guard let ctx else { return }
        tts_pause(ctx)
    }

    public func resume() {
        guard let ctx else { return }
        tts_resume(ctx)
    }

    // --- per-instance settings ----------------------------------------

    public func setVoice(_ voiceId: String) {
        guard let ctx else { return }
        voiceId.withCString { tts_set_voice(ctx, $0) }
    }
    public func setRate(_ rate: Float) {
        guard let ctx else { return }
        tts_set_rate(ctx, rate)
    }
    public func setPitch(_ pitch: Float) {
        guard let ctx else { return }
        tts_set_pitch(ctx, pitch)
    }
    /// Whether this engine hands audio over live at this rate/pitch (#237).
    /// `false` means it finishes (or buffers) the whole utterance first, so a
    /// no-audio watchdog should split the text.
    public func streams(rate: Float = 1.0, pitch: Float = 1.0) -> Bool {
        guard let ctx else { return false }
        return tts_engine_streams(ctx, rate, pitch) != 0
    }

    /// Sample rate (Hz) of the PCM16 mono audio this client's engine delivers
    /// (`synthToBytes`, the `onAudio` callback): for a local model the model's
    /// own rate — sherpa-onnx reports the loaded model's rate once loaded and
    /// its registry value before that — so an output converter or an audio
    /// unit's input bus can be sized before the first request (#244). `0`
    /// when the engine cannot say in advance (cloud engines) or no model is
    /// selected; then take the rate from `synthToWav`'s header.
    public var sampleRate: Int32 {
        guard let ctx else { return 0 }
        return tts_get_sample_rate(ctx)
    }
    public func setVolume(_ volume: Float) {
        guard let ctx else { return }
        tts_set_volume(ctx, volume)
    }

    // --- callbacks -----------------------------------------------------

    /// Register a streaming-audio callback. Pass `nil` to clear.
    public func setOnAudio(_ callback: AudioCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            audioBox = box
            // Bridge a plain C entry point back into the Swift closure.
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_audio(
                ctx,
                { bytes, len, userdata in
                    guard let bytes, len > 0, let userdata else { return }
                    let box = Unmanaged<CallbackBox<AudioCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    let data = Data(bytes: bytes, count: Int(len))
                    box.callback(data)
                },
                opaque
            )
        } else {
            audioBox = nil
            tts_set_on_audio(ctx, nil, nil)
        }
    }

    /// Register a word-boundary callback. Pass `nil` to clear.
    public func setOnBoundary(_ callback: BoundaryCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            boundaryBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_boundary(
                ctx,
                { wordPtr, charOffset, charLen, start, end, estimated, userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<BoundaryCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    let word = wordPtr.map { String(cString: $0) } ?? ""
                    box.callback(word, charOffset, charLen, Double(start), Double(end), estimated != 0)
                },
                opaque
            )
        } else {
            boundaryBox = nil
            tts_set_on_boundary(ctx, nil, nil)
        }
    }

    /// Register a mark/bookmark callback (SSML `<mark>`). Pass `nil` to clear.
    public func setOnMark(_ callback: MarkCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            markBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_mark(
                ctx,
                { namePtr, charOffset, start, end, userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<MarkCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    let name = namePtr.map { String(cString: $0) } ?? ""
                    box.callback(name, charOffset, Double(start), Double(end))
                },
                opaque
            )
        } else {
            markBox = nil
            tts_set_on_mark(ctx, nil, nil)
        }
    }

    /// Register a viseme callback for lip-sync. Pass `nil` to clear.
    public func setOnViseme(_ callback: VisemeCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            visemeBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_viseme(
                ctx,
                { visemeId, offsetSec, userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<VisemeCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    box.callback(visemeId, Double(offsetSec))
                },
                opaque
            )
        } else {
            visemeBox = nil
            tts_set_on_viseme(ctx, nil, nil)
        }
    }

    /// Register a speech-started callback. Pass `nil` to clear.
    public func setOnStart(_ callback: LifecycleCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            startBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_start(
                ctx,
                { userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<LifecycleCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    box.callback()
                },
                opaque
            )
        } else {
            startBox = nil
            tts_set_on_start(ctx, nil, nil)
        }
    }

    /// Register a speech-completed callback. Pass `nil` to clear.
    public func setOnEnd(_ callback: LifecycleCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            endBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_end(
                ctx,
                { userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<LifecycleCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    box.callback()
                },
                opaque
            )
        } else {
            endBox = nil
            tts_set_on_end(ctx, nil, nil)
        }
    }

    /// Register an error callback. Pass `nil` to clear.
    public func setOnError(_ callback: ErrorCallback?) {
        guard let ctx else { return }
        if let callback {
            let box = CallbackBox(callback)
            errorBox = box
            let opaque = Unmanaged.passUnretained(box).toOpaque()
            tts_set_on_error(
                ctx,
                { errorPtr, userdata in
                    guard let userdata else { return }
                    let box = Unmanaged<CallbackBox<ErrorCallback>>.fromOpaque(userdata).takeUnretainedValue()
                    let msg = errorPtr.map { String(cString: $0) } ?? "unknown error"
                    box.callback(msg)
                },
                opaque
            )
        } else {
            errorBox = nil
            tts_set_on_error(ctx, nil, nil)
        }
    }

    // --- enumeration ---------------------------------------------------

    /// List the voices installed on this engine.
    public func getVoices() throws -> [TtsVoice] {
        guard let ctx else { throw TtsError("client closed") }
        var arr: UnsafeMutablePointer<TtsVoiceC>?
        var count: Int32 = 0
        let rc = tts_get_voices(ctx, &arr, &count)
        if rc != 0 { throw structuredError("get_voices failed") }
        guard let arr, count > 0 else { return [] }
        defer { tts_free_voices(arr, count) }

        // #179: the full language array + default locale (the scalar
        // struct carries only the first language).
        var detailed: [[String: Any]] = []
        if let jsonPtr = tts_get_voices_json(ctx) {
            defer { tts_free_string(jsonPtr) }
            let json = String(cString: jsonPtr)
            if let data = json.data(using: .utf8),
               let parsed = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] {
                detailed = parsed
            }
        }

        var voices: [TtsVoice] = []
        voices.reserveCapacity(Int(count))
        for i in 0..<Int(count) {
            let v = arr[i]
            var defaultLanguage = ""
            var languages: [TtsLanguage] = []
            if i < detailed.count {
                defaultLanguage = detailed[i]["defaultLanguage"] as? String ?? ""
                for l in detailed[i]["languages"] as? [[String: Any]] ?? [] {
                    languages.append(TtsLanguage(
                        bcp47: l["bcp47"] as? String ?? "",
                        iso639_3: l["iso639_3"] as? String ?? "",
                        display: l["display"] as? String ?? ""
                    ))
                }
            }
            voices.append(TtsVoice(
                id: cStringPtr(v.id),
                name: cStringPtr(v.name),
                language: cStringPtr(v.language),
                gender: cStringPtr(v.gender),
                engine: cStringPtr(v.engine),
                defaultLanguage: defaultLanguage,
                languages: languages
            ))
        }
        return voices
    }

    /// List all engines compiled into this build.
    public static func listEngines() throws -> [TtsEngineInfo] {
        var arr: UnsafeMutablePointer<TtsEngineInfoC>?
        var count: Int32 = 0
        let rc = tts_get_engines(&arr, &count)
        if rc != 0 {
            throw TtsError(getGlobalLastError() ?? "tts_get_engines failed")
        }
        guard let arr, count > 0 else { return [] }
        defer { tts_free_engines(arr, count) }

        var engines: [TtsEngineInfo] = []
        engines.reserveCapacity(Int(count))
        for i in 0..<Int(count) {
            let e = arr[i]
            let keysJson = cStringPtr(e.credential_keys_json)
            let keys = (try? JSONSerialization.jsonObject(with: Data(keysJson.utf8))) as? [String] ?? []
            engines.append(TtsEngineInfo(
                id: cStringPtr(e.id),
                name: cStringPtr(e.name),
                needsCredentials: e.needs_credentials,
                credentialKeys: keys
            ))
        }
        return engines
    }

    /// Number of engines available. Convenience over `listEngines()`.
    public static func engineCount() -> Int {
        Int(tts_get_engine_count())
    }

    // --- pronunciation overrides (#125/#130/#131) ----------------------

    /// Point the user pronunciation overrides at an app-owned file
    /// (e.g. `Application Support/<App>/pronunciations.txt`). Pass
    /// `nil` to return to default resolution (the
    /// `RUST_TTS_PRONUNCIATIONS` environment variable, then
    /// `~/.rust-tts-wrapper/pronunciations.txt`). Takes effect on
    /// the next utterance; edits to the file reload automatically.
    @discardableResult
    public static func setPronunciationsFile(_ path: String?) -> Bool {
        if let path {
            return path.withCString { tts_set_pronunciations_file($0) != 0 }
        }
        return tts_set_pronunciations_file(nil) != 0
    }

    /// Are overrides active (a file resolved with at least one
    /// entry)? Badge editors when this is false — e.g. a bindings
    /// pin older than the feature silently ignores the file.
    public static var pronunciationsActive: Bool {
        tts_pronunciations_active() != 0
    }

    /// Dry-run the text-form overrides: the text after respell
    /// substitutions — what a plain-text engine will speak. Phoneme
    /// forms are not substituted here. Editor previews and frontend
    /// self-tests use this.
    public static func applyPronunciations(_ text: String) -> String {
        guard let out = text.withCString(tts_apply_pronunciations) else { return text }
        defer { tts_free_string(out) }
        return String(cString: out)
    }

    /// Entry count and malformed-line count for the active file, so
    /// an editor can flag `botox =` typos in place.
    public static func pronunciationsStats() -> (entries: Int, skipped: Int) {
        var entries: Int32 = 0
        var skipped: Int32 = 0
        _ = tts_pronunciations_stats(&entries, &skipped)
        return (entries: Int(entries), skipped: Int(skipped))
    }

    // --- error handling ------------------------------------------------

    /// Last error for this context, or `nil` if none.
    public func getLastError() -> String? {
        guard let ctx else { return nil }
        guard let ptr = tts_get_last_error(ctx) else { return nil }
        return String(cString: ptr)
    }

    /// Stable classification of the last error (`.unknown` = none, GH #69).
    public func getLastErrorCode() -> TtsErrorCode {
        guard let ctx else { return .unknown }
        return TtsErrorCode.from(tts_get_last_error_code(ctx))
    }

    /// Structured detail of the last error, or `nil` (GH #69). The
    /// message is secret-redacted; `fieldKey` names the offending
    /// settings row.
    public func getLastErrorDetail() -> TtsErrorDetail? {
        guard let ctx else { return nil }
        guard let ptr = tts_get_last_error_detail_json(ctx) else { return nil }
        defer { tts_free_string(ptr) }
        return Self.decodeDetail(String(cString: ptr))
    }

    /// Tri-state credential check (GH #69). Static catalogs answer
    /// `.unverified` — enumerating them proves nothing about the key.
    public func checkCredentials() -> CredentialCheckResult {
        guard let ctx else { return .checkFailed(TtsErrorDetail(
            code: 0, codeName: "Unknown", message: "client closed",
            displayMessage: "", engineId: "", fieldKey: "")) }
        switch tts_check_credentials(ctx) {
        case 1: return .verified
        case 0: return .rejected
        case 2: return .unverified
        default: return .checkFailed(
            getLastErrorDetail()
                ?? TtsErrorDetail(code: 0, codeName: "Unknown", message: getLastError() ?? "",
                                  displayMessage: "", engineId: "", fieldKey: ""))
        }
    }

    /// Global last error (used when no context exists, e.g. `tts_create`).
    public static func getGlobalLastError() -> String? {
        guard let ptr = tts_get_last_error(nil) else { return nil }
        return String(cString: ptr)
    }

    /// Stable code of the global (create-time) error (GH #69).
    public static func getGlobalLastErrorCode() -> TtsErrorCode {
        TtsErrorCode.from(tts_get_last_error_code(nil))
    }

    /// Structured detail of the global error, or `nil` (GH #69).
    public static func getGlobalLastErrorDetail() -> TtsErrorDetail? {
        guard let ptr = tts_get_last_error_detail_json(nil) else { return nil }
        defer { tts_free_string(ptr) }
        return decodeDetail(String(cString: ptr))
    }

    // --- engine setup schema (GH #68) -----------------------------------

    /// Typed setup schema for every engine compiled into this build:
    /// fields with kinds (secret / filePath / directoryPath / url /
    /// choice / number / text) plus capability flags, so a settings UI
    /// renders engine rows without a provider switch. Unknown kinds
    /// from newer native builds degrade to `.text`.
    public static func engineSetups() throws -> [TtsEngineSetup] {
        guard let ptr = tts_get_engine_setups_json() else {
            throw TtsError("tts_get_engine_setups_json returned null")
        }
        defer { tts_free_string(ptr) }
        let json = String(cString: ptr)
        guard let data = json.data(using: .utf8),
              let arr = try JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
            throw TtsError("engine setup JSON failed to parse")
        }
        return arr.compactMap(Self.decodeSetup)
    }

    /// The setup schema for one engine id, or `nil` when unknown.
    public static func engineSetup(_ engineId: String) throws -> TtsEngineSetup? {
        try engineSetups().first { $0.id == engineId }
    }

    // --- engine-agnostic local-model management (#102) ------------------
    // JSON-string surfaces: decode with JSONDecoder/JSONSerialization
    // in the app layer; the payloads carry engine/model/voice +
    // availability with data companions (`missing`, `reason`).

    /// The local-model catalogue (every compiled-in local engine when
    /// `engineId` is nil). An empty catalogue is success.
    public static func localModelsJSON(engineId: String? = nil) throws -> String {
        // flatMap: nil must reach the ABI as NULL (all engines), not
        // an empty-string engine filter
        let ptr = engineId.flatMap { id in id.withCString { tts_models_json($0) } }
            ?? tts_models_json(nil)
        guard let ptr else {
            throw TtsError("tts_models_json failed", detail: getGlobalLastErrorDetail())
        }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    /// One catalogue entry's JSON, or `nil` when the id is unknown.
    public static func modelInfoJSON(engineId: String?, modelId: String) throws -> String? {
        let ptr = engineId.flatMap { e in
            e.withCString { ep in modelId.withCString { m in tts_model_info_json(ep, m) } }
        } ?? modelId.withCString { m in tts_model_info_json(nil, m) }
        guard let ptr else { return nil }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    /// Case-insensitive search across every compiled-in catalogue.
    public static func searchModelsJSON(_ query: String, limit: Int32 = 50) throws -> String {
        let ptr = query.withCString { tts_search_models_json($0, limit) }
        guard let ptr else {
            throw TtsError("tts_search_models_json failed", detail: getGlobalLastErrorDetail())
        }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    /// The engine's models directory (`TTS_MODELS_DIR` honored), or
    /// `nil` when the engine has no model source in this build.
    public static func modelsDir(_ engineId: String) -> String? {
        let ptr = engineId.withCString { tts_models_dir($0) }
        guard let ptr else { return nil }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    /// The ctx-free installed-voice catalogue (no credentials payload).
    public static func installedVoiceCatalogJSON() throws -> String {
        guard let ptr = tts_installed_voice_catalog_json() else {
            throw TtsError("tts_installed_voice_catalog_json failed", detail: getGlobalLastErrorDetail())
        }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    /// Install a model. SYNCHRONOUS on the caller's thread; `onProgress`
    /// and `cancelled` fire on that same thread (call from a background
    /// queue and hop back). Throws `TtsError` (network / checksum /
    /// insufficient disk / install-in-progress / cancelled) with the
    /// structured detail.
    @discardableResult
    public static func installModel(
        engineId: String,
        modelId: String,
        onProgress: ((Double, String) -> Void)? = nil,
        cancelled: (() -> Bool)? = nil
    ) throws {
        // Trampolines: C function pointers cannot capture context, so
        // the boxes travel through the userdata pointer (Unmanaged to
        // keep Swift's ARC out of the C lifetimes).
        final class InstallBox {
            let progress: (Double, String) -> Void
            let cancel: () -> Bool
            init(progress: @escaping (Double, String) -> Void, cancel: @escaping () -> Bool) {
                self.progress = progress
                self.cancel = cancel
            }
        }
        let box = InstallBox(
            progress: onProgress ?? { _, _ in },
            cancel: cancelled ?? { false }
        )
        // passUnretained: `box` is strongly held by this frame for the
        // whole synchronous call — the opaque pointer needs no ownership
        // (passRetained here would LEAK one reference per install; the
        // trampolines only takeUnretainedValue)
        let boxPointer = Unmanaged.passUnretained(box).toOpaque()

        let progressTrampoline: @convention(c) (Double, UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void =
            { fraction, stage, userdata in
                guard let userdata else { return }
                let box = Unmanaged<InstallBox>.fromOpaque(userdata).takeUnretainedValue()
                let stageName = stage.map { String(cString: $0) } ?? ""
                box.progress(fraction, stageName)
            }
        let cancelTrampoline: @convention(c) (UnsafeMutableRawPointer?) -> Bool =
            { userdata in
                guard let userdata else { return false }
                let box = Unmanaged<InstallBox>.fromOpaque(userdata).takeUnretainedValue()
                return box.cancel()
            }

        let ok = engineId.withCString { e in
            modelId.withCString { m in
                tts_model_install(e, m, progressTrampoline, cancelTrampoline, boxPointer)
            }
        }
        if !ok {
            throw TtsError(
                "installing '\(modelId)' failed",
                detail: getGlobalLastErrorDetail()
            )
        }
    }

    /// Adopt an EXISTING model directory at the engine's
    /// `models_dir/<modelId>` as an installed model (#106): the native
    /// side validates the files it needs and writes the neutral
    /// `.installed` manifest. For migrating an app's own model layout —
    /// move the verified files into place first; the app's own
    /// verification markers stay the app's.
    public static func adoptModel(engineId: String, modelId: String) throws {
        let ok = engineId.withCString { e in
            modelId.withCString { m in tts_model_adopt(e, m) }
        }
        if !ok {
            throw TtsError(
                "adopting '\(modelId)' failed",
                detail: getGlobalLastErrorDetail()
            )
        }
    }

    /// Remove an installed model (files + neutral `.installed` manifest).
    public static func uninstallModel(engineId: String, modelId: String) throws {
        let ok = engineId.withCString { e in
            modelId.withCString { m in tts_model_uninstall(e, m) }
        }
        if !ok {
            throw TtsError(
                "uninstalling '\(modelId)' failed",
                detail: getGlobalLastErrorDetail()
            )
        }
    }

    /// Create a client for a catalogued model — the credentials format
    /// stays private to the native layer (#102 F5).
    public static func createForModel(engineId: String, modelId: String) throws -> TtsClient {
        let ctx = engineId.withCString { e in
            modelId.withCString { m in tts_create_for_model(e, m) }
        }
        guard let ctx else {
            let detail = getGlobalLastErrorDetail()
            let fallback = "tts_create_for_model(\(engineId), \(modelId)) failed: \(getGlobalLastError() ?? "unknown")"
            throw TtsError(fallback, detail: detail)
        }
        return TtsClient(adopting: ctx)
    }

    /// The embedded Sherpa-ONNX model registry, keyed by model ID.
    ///
    /// Throws `TtsError` with code `engineNotAvailable` when Sherpa-ONNX
    /// is disabled in the native build.
    public static func sherpaModelsJSON() throws -> String {
        guard let ptr = tts_get_sherpa_models_json() else {
            throw TtsError("Could not load the Sherpa-ONNX model registry", detail: getGlobalLastErrorDetail())
        }
        defer { tts_free_string(ptr) }
        return String(cString: ptr)
    }

    // --- private helpers ----------------------------------------------

    /// Build a `TtsError` carrying the structured detail (GH #69).
    private func structuredError(_ fallback: String) -> TtsError {
        TtsError(getLastError() ?? fallback, detail: getLastErrorDetail())
    }

    /// Decode the detail JSON defensively (nil on malformed input).
    private static func decodeDetail(_ json: String) -> TtsErrorDetail? {
        guard let data = json.data(using: .utf8),
              let d = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        return TtsErrorDetail(
            code: (d["code"] as? NSNumber)?.uint32Value ?? 0,
            codeName: d["name"] as? String ?? "Unknown",
            message: d["message"] as? String ?? "",
            displayMessage: d["displayMessage"] as? String ?? "",
            engineId: d["engineId"] as? String ?? "",
            fieldKey: d["fieldKey"] as? String ?? ""
        )
    }

    /// Decode one engine-setup object tolerantly (unknown kinds → text,
    /// missing properties → defaults).
    private static func decodeSetup(_ s: [String: Any]) -> TtsEngineSetup? {
        guard let id = s["id"] as? String else { return nil }
        let caps = s["capabilities"] as? [String: Any] ?? [:]
        let fields = (s["fields"] as? [[String: Any]] ?? []).map { f -> TtsSetupField in
            TtsSetupField(
                key: f["key"] as? String ?? "",
                label: f["label"] as? String ?? "",
                kind: TtsSetupFieldKind(rawValue: f["kind"] as? String ?? "") ?? .text,
                required: f["required"] as? Bool ?? false,
                defaultValue: f["defaultValue"] as? String,
                choices: (f["choices"] as? [String]) ?? [],
                placeholder: f["placeholder"] as? String,
                helpText: f["helpText"] as? String
            )
        }
        let requiredAny = (s["requiredAny"] as? [[String]]) ?? []
        return TtsEngineSetup(
            id: id,
            name: s["name"] as? String ?? "",
            needsCredentials: s["needsCredentials"] as? Bool ?? false,
            fields: fields,
            capabilities: TtsEngineCapabilities(
                supportsRate: caps["supportsRate"] as? Bool ?? false,
                supportsPitch: caps["supportsPitch"] as? Bool ?? false,
                supportsVolume: caps["supportsVolume"] as? Bool ?? false,
                supportsWordTiming: caps["supportsWordTiming"] as? Bool ?? false,
                supportsSsml: caps["supportsSsml"] as? Bool ?? false,
                supportsStreaming: caps["supportsStreaming"] as? Bool ?? false,
                requiresInternet: caps["requiresInternet"] as? Bool ?? false,
                staticVoiceCatalog: caps["staticVoiceCatalog"] as? Bool ?? false,
                notes: caps["notes"] as? String
            ),
            requiredAny: requiredAny
        )
    }

}

private func cStringPtr(_ p: UnsafePointer<CChar>?) -> String {
    p.map { String(cString: $0) } ?? ""
}

/// Type-erased container that holds a Swift closure alive while the C code
/// holds a raw pointer to it via `Unmanaged`.
private final class CallbackBox<T> {
    let callback: T
    init(_ callback: T) { self.callback = callback }
}

// C-side structs that mirror `tts_voice` / `tts_engine_info` from
// `include/tts_wrapper.h`. These are imported automatically when the Swift
// module links against the rust-tts-wrapper staticlib and imports the C
// header; we declare fallback aliases here so the file compiles even when
// the import isn't found.
#if !canImport(CRustTtsWrapper) && !canImport(rust_tts_wrapper)
@_cdecl("tts_create") public func ttsCreate(_ engineId: UnsafePointer<CChar>?, _ creds: UnsafePointer<CChar>?) -> OpaquePointer? { nil }
@_cdecl("tts_destroy") public func ttsDestroy(_ ctx: OpaquePointer?) {}
@_cdecl("tts_speak") public func ttsSpeak(_ ctx: OpaquePointer?, _ text: UnsafePointer<CChar>?) -> Int32 { -1 }
@_cdecl("tts_speak_sync") public func ttsSpeakSync(_ ctx: OpaquePointer?, _ text: UnsafePointer<CChar>?) -> Int32 { -1 }
@_cdecl("tts_stop") public func ttsStop(_ ctx: OpaquePointer?) {}
@_cdecl("tts_pause") public func ttsPause(_ ctx: OpaquePointer?) {}
@_cdecl("tts_resume") public func ttsResume(_ ctx: OpaquePointer?) {}
@_cdecl("tts_synth_to_bytes") public func ttsSynthToBytes(_ ctx: OpaquePointer?, _ text: UnsafePointer<CChar>?, _ buf: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, _ len: UnsafeMutablePointer<Int>?) -> Int32 { -1 }
@_cdecl("tts_free_bytes") public func ttsFreeBytes(_ buf: UnsafeMutablePointer<UInt8>?, _ len: Int) {}
@_cdecl("tts_set_voice") public func ttsSetVoice(_ ctx: OpaquePointer?, _ voiceId: UnsafePointer<CChar>?) {}
@_cdecl("tts_set_rate") public func ttsSetRate(_ ctx: OpaquePointer?, _ rate: Float) {}
@_cdecl("tts_set_pitch") public func ttsSetPitch(_ ctx: OpaquePointer?, _ pitch: Float) {}
@_cdecl("tts_set_volume") public func ttsSetVolume(_ ctx: OpaquePointer?, _ volume: Float) {}
@_cdecl("tts_engine_streams") public func ttsEngineStreams(_ ctx: OpaquePointer?, _ rate: Float, _ pitch: Float) -> Int32 { 0 }
@_cdecl("tts_get_sample_rate") public func ttsGetSampleRate(_ ctx: OpaquePointer?) -> Int32 { 0 }
@_cdecl("tts_set_on_audio") public func ttsSetOnAudio(_ ctx: OpaquePointer?, _ cb: UnsafeRawPointer?, _ userdata: UnsafeRawPointer?) {}
@_cdecl("tts_set_on_boundary") public func ttsSetOnBoundary(_ ctx: OpaquePointer?, _ cb: UnsafeRawPointer?, _ userdata: UnsafeRawPointer?) {}
@_cdecl("tts_get_voices") public func ttsGetVoices(_ ctx: OpaquePointer?, _ voices: UnsafeMutablePointer<UnsafeMutablePointer<TtsVoiceC>?>?, _ count: UnsafeMutablePointer<Int32>?) -> Int32 { -1 }
@_cdecl("tts_free_voices") public func ttsFreeVoices(_ voices: UnsafeMutablePointer<TtsVoiceC>?, _ count: Int32) {}
@_cdecl("tts_get_engines") public func ttsGetEngines(_ engines: UnsafeMutablePointer<UnsafeMutablePointer<TtsEngineInfoC>?>?, _ count: UnsafeMutablePointer<Int32>?) -> Int32 { -1 }
@_cdecl("tts_free_engines") public func ttsFreeEngines(_ engines: UnsafeMutablePointer<TtsEngineInfoC>?, _ count: Int32) {}
@_cdecl("tts_get_engine_count") public func ttsGetEngineCount() -> Int32 { 0 }
@_cdecl("tts_get_last_error") public func ttsGetLastError(_ ctx: OpaquePointer?) -> UnsafePointer<CChar>? { nil }

public struct TtsVoiceC {
    public var id: UnsafePointer<CChar>?
    public var name: UnsafePointer<CChar>?
    public var language: UnsafePointer<CChar>?
    public var gender: UnsafePointer<CChar>?
    public var engine: UnsafePointer<CChar>?
    public init() {}
}

public struct TtsEngineInfoC {
    public var id: UnsafePointer<CChar>?
    public var name: UnsafePointer<CChar>?
    public var needs_credentials: Bool
    public var credential_keys_json: UnsafePointer<CChar>?
    public init() {}
}
#endif
