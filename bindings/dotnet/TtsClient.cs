using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace RustTtsWrapper;

/// <summary>
/// Native P/Invoke declarations for the rust-tts-wrapper C ABI.
/// </summary>
public static class Native
{
    private const string Lib = "rust_tts_wrapper";

    static Native()
    {
        // Optional explicit library location (absolute or relative path):
        //   TTS_WRAPPER_LIB=/path/to/librust_tts_wrapper.so
        // When set, preload it and resolve the DllImport name to that
        // handle — otherwise the OS loader's default search applies
        // (runtimes/{rid}/native works automatically for NuGet consumers).
        string? explicitPath = Environment.GetEnvironmentVariable("TTS_WRAPPER_LIB");
        if (!string.IsNullOrEmpty(explicitPath))
        {
            if (!File.Exists(explicitPath))
                throw new DllNotFoundException($"TTS_WRAPPER_LIB points to a missing file: {explicitPath}");
            IntPtr handle = NativeLibrary.Load(explicitPath);
            NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (name, _, _) =>
                name == Lib ? handle : IntPtr.Zero);
        }
    }

    [DllImport(Lib)] public static extern IntPtr tts_create([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string credentialsJson);
    [DllImport(Lib)] public static extern void tts_destroy(IntPtr ctx);
    [DllImport(Lib)] public static extern int tts_speak(IntPtr ctx, [MarshalAs(UnmanagedType.LPUTF8Str)] string text);
    [DllImport(Lib)] public static extern int tts_speak_ssml(IntPtr ctx, [MarshalAs(UnmanagedType.LPUTF8Str)] string ssml);
    [DllImport(Lib)] public static extern int tts_speak_sync(IntPtr ctx, [MarshalAs(UnmanagedType.LPUTF8Str)] string text);
    [DllImport(Lib)] public static extern void tts_stop(IntPtr ctx);
    [DllImport(Lib)] public static extern void tts_pause(IntPtr ctx);
    [DllImport(Lib)] public static extern void tts_resume(IntPtr ctx);

    [DllImport(Lib)] public static extern int tts_synth_to_bytes(IntPtr ctx, [MarshalAs(UnmanagedType.LPUTF8Str)] string text, out IntPtr outBytes, out UIntPtr outLen);
    [DllImport(Lib)] public static extern void tts_free_bytes(IntPtr bytes, UIntPtr len);

    [DllImport(Lib)] public static extern void tts_set_voice(IntPtr ctx, [MarshalAs(UnmanagedType.LPUTF8Str)] string voiceId);
    [DllImport(Lib)] public static extern void tts_set_rate(IntPtr ctx, float rate);
    [DllImport(Lib)] public static extern void tts_set_pitch(IntPtr ctx, float pitch);
    [DllImport(Lib)] public static extern void tts_set_volume(IntPtr ctx, float volume);

    // Audio callback: cb(bytes.ptr, bytes.len, userdata). The delegate type
    // must match `extern "C" fn(*const u8, usize, *mut c_void)` on the Rust side.
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void AudioCallbackNative(IntPtr bytes, UIntPtr len, IntPtr userdata);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void BoundaryCallbackNative(IntPtr word, int charOffset, int charLen,
        float start, float end, int estimated, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_audio(IntPtr ctx, AudioCallbackNative? cb, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_boundary(IntPtr ctx, BoundaryCallbackNative? cb, IntPtr userdata);

    // Mark/bookmark callback: cb(name, char_offset, start_s, end_s, userdata).
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void MarkCallbackNative(IntPtr name, int charOffset, float start, float end, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_mark(IntPtr ctx, MarkCallbackNative? cb, IntPtr userdata);

    // Viseme callback for lip-sync: cb(viseme_id, audio_offset_sec, userdata).
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void VisemeCallbackNative(int visemeId, float offsetSec, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_viseme(IntPtr ctx, VisemeCallbackNative? cb, IntPtr userdata);

    // Lifecycle callbacks
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void VoidCallbackNative(IntPtr userdata);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void ErrorCallbackNative(IntPtr error, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_start(IntPtr ctx, VoidCallbackNative? cb, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_end(IntPtr ctx, VoidCallbackNative? cb, IntPtr userdata);
    [DllImport(Lib)] public static extern void tts_set_on_error(IntPtr ctx, ErrorCallbackNative? cb, IntPtr userdata);

    [DllImport(Lib)] public static extern int tts_get_voices(IntPtr ctx, out IntPtr voices, out int count);
    [DllImport(Lib)] public static extern void tts_free_voices(IntPtr voices, int count);

    [DllImport(Lib)] public static extern int tts_get_engine_count();
    [DllImport(Lib)] public static extern int tts_get_engines(out IntPtr engines, out int count);
    [DllImport(Lib)] public static extern void tts_free_engines(IntPtr engines, int count);

    [DllImport(Lib)] public static extern IntPtr tts_get_last_error(IntPtr ctx);

    // GH #68/#69 additions (ABI-additive; existing symbols unchanged).
    [DllImport(Lib)] public static extern uint tts_get_last_error_code(IntPtr ctx);
    [DllImport(Lib)] public static extern IntPtr tts_get_last_error_detail_json(IntPtr ctx);
    [DllImport(Lib)] public static extern void tts_free_string(IntPtr s);
    // #179: the full language array per voice (ABI-additive).
    [DllImport(Lib)] public static extern IntPtr tts_get_voices_json(IntPtr ctx);
    [DllImport(Lib)] public static extern IntPtr tts_get_engine_setups_json();
    [DllImport(Lib)] public static extern int tts_check_credentials(IntPtr ctx);
    // #237: does this context's engine hand audio over live at this rate/pitch?
    [DllImport(Lib)] public static extern int tts_engine_streams(IntPtr ctx, float rate, float pitch);
    [DllImport(Lib)] public static extern int tts_get_sample_rate(IntPtr ctx);

    // #102 model-management additions (ABI-additive, PR #103).
    [DllImport(Lib)] public static extern IntPtr tts_models_json([MarshalAs(UnmanagedType.LPUTF8Str)] string? engineId);
    [DllImport(Lib)] public static extern IntPtr tts_model_info_json([MarshalAs(UnmanagedType.LPUTF8Str)] string? engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string modelId);
    [DllImport(Lib)] public static extern bool tts_model_install(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string modelId,
        InstallProgressNative? progress, InstallCancelledNative? cancelled, IntPtr userdata);
    [DllImport(Lib)] public static extern bool tts_model_uninstall([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string modelId);
    [DllImport(Lib)] public static extern IntPtr tts_models_dir([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId);
    [DllImport(Lib)] public static extern IntPtr tts_search_models_json([MarshalAs(UnmanagedType.LPUTF8Str)] string query, int limit);
    [DllImport(Lib)] public static extern IntPtr tts_installed_voice_catalog_json();
    [DllImport(Lib)] public static extern IntPtr tts_create_for_model([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string modelId);
    [DllImport(Lib)] public static extern bool tts_model_adopt([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string modelId);

    // Voice-cloning additions (ABI-additive). JSON in/out; free results with
    // tts_free_string. Builds without the `cloning` feature answer
    // {"error": "voice cloning is not compiled into this build ..."}.
    [DllImport(Lib)] public static extern IntPtr tts_cloning_engines();
    [DllImport(Lib)] public static extern IntPtr tts_clone_consent_spec([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string credentialsJson);
    [DllImport(Lib)] public static extern IntPtr tts_clone_voice([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string credentialsJson, [MarshalAs(UnmanagedType.LPUTF8Str)] string requestJson);
    [DllImport(Lib)] public static extern IntPtr tts_poll_clone([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string credentialsJson, [MarshalAs(UnmanagedType.LPUTF8Str)] string jobId);
    [DllImport(Lib)] public static extern IntPtr tts_delete_clone([MarshalAs(UnmanagedType.LPUTF8Str)] string engineId, [MarshalAs(UnmanagedType.LPUTF8Str)] string credentialsJson, [MarshalAs(UnmanagedType.LPUTF8Str)] string handleJson);

    /// <summary>(fraction, stage, userdata) — fires on the installing thread.</summary>
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void InstallProgressNative(double fraction, IntPtr stage, IntPtr userdata);
    /// <summary>Cancellation probe — true aborts the install.</summary>
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate bool InstallCancelledNative(IntPtr userdata);
}

/// <summary>
/// Marshalled view of the C `tts_voice` struct. Field order MUST match the
/// Rust definition in src/types.rs (cbindgen emits the header in declaration
/// order).
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct TtsVoiceNative
{
    public IntPtr Id;
    public IntPtr Name;
    public IntPtr Language;
    public IntPtr Gender;
    public IntPtr Engine;
}

/// <summary>
/// Marshalled view of the C `tts_engine_info` struct.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public struct TtsEngineInfoNative
{
    public IntPtr Id;
    public IntPtr Name;
    [MarshalAs(UnmanagedType.U1)] public bool NeedsCredentials;
    public IntPtr CredentialKeysJson;
}

/// <summary>
/// One language of a voice (#179): BCP-47 tag, ISO 639-3 code and the
/// human-readable display name.
/// </summary>
public sealed class TtsLanguage
{
    public string Bcp47 { get; }
    public string Iso639_3 { get; }
    public string Display { get; }

    public TtsLanguage(string bcp47, string iso639_3, string display)
    {
        Bcp47 = bcp47; Iso639_3 = iso639_3; Display = display;
    }

    public override string ToString() => $"{Display} [{Bcp47}]";
}

/// <summary>
/// High-level voice descriptor returned by <see cref="TtsClient.GetVoices"/>.
/// </summary>
public sealed class TtsVoice
{
    public string Id { get; }
    public string Name { get; }
    /// <summary>The first (default) language, as the scalar C ABI reports it.</summary>
    public string Language { get; }
    public string Gender { get; }
    public string Engine { get; }
    /// <summary>The default locale's BCP-47 tag (#179).</summary>
    public string DefaultLanguage { get; internal set; } = "";
    /// <summary>The FULL language array (#179) — <see cref="Language"/>
    /// carries only the first entry.</summary>
    public List<TtsLanguage> Languages { get; } = new();

    public TtsVoice(string id, string name, string language, string gender, string engine)
    {
        Id = id; Name = name; Language = language; Gender = gender; Engine = engine;
    }

    public override string ToString() => $"{Name} ({Id}) [{Engine}/{Language}]";
}

/// <summary>
/// High-level engine descriptor returned by <see cref="TtsClient.ListEngines"/>.
/// </summary>
public sealed class TtsEngineInfo
{
    public string Id { get; }
    public string Name { get; }
    public bool NeedsCredentials { get; }
    /// <summary>JSON-encoded list of credential keys (e.g. <c>["apiKey"]</c>).</summary>
    public string CredentialKeysJson { get; }

    public TtsEngineInfo(string id, string name, bool needsCredentials, string credentialKeysJson)
    {
        Id = id; Name = name; NeedsCredentials = needsCredentials; CredentialKeysJson = credentialKeysJson;
    }

    /// <summary>Parsed credential keys (empty list if the JSON is invalid).</summary>
    public List<string> CredentialKeys
    {
        get
        {
            try
            {
                return JsonSerializer.Deserialize<List<string>>(CredentialKeysJson ?? "[]") ?? new();
            }
            catch
            {
                return new();
            }
        }
    }

    public override string ToString() => $"{Name} ({Id})";
}

/// <summary>Streaming audio chunk handed to <see cref="TtsClient.SetOnAudio"/>.</summary>
public delegate void AudioCallback(byte[] chunk);

/// <summary>Word-boundary event handed to <see cref="TtsClient.SetOnBoundary"/>.</summary>
/// <remarks>
/// <paramref name="charOffset"/>/<paramref name="charLen"/> are -1 when the
/// engine does not report source positions. <paramref name="estimated"/> is
/// true when the timings are proportional estimates (unpatched voice, wpm
/// model), false when measured (floravox duration tensor, cloud timings).
/// </remarks>
public delegate void BoundaryCallback(string word, int charOffset, int charLen,
    float startTime, float endTime, bool estimated);

/// <summary>Mark/bookmark event handed to <see cref="TtsClient.SetOnMark"/>.</summary>
public delegate void MarkCallback(string name, int charOffset, float startTime, float endTime);

/// <summary>Viseme event for lip-sync handed to <see cref="TtsClient.SetOnViseme"/>.</summary>
public delegate void VisemeCallback(int visemeId, float offsetSec);

/// <summary>Lifecycle callback (no payload).</summary>
public delegate void LifecycleCallback();

/// <summary>Error callback. <paramref name="error"/> is the error message.</summary>
public delegate void ErrorCallback(string error);

/// <summary>
/// Exception thrown when a TTS operation fails. The message comes from
/// <c>tts_get_last_error</c> on the owning context. When the native
/// build supports it (GH #69), carries the stable
/// <see cref="TtsErrorCode"/>, the offending field key, and the engine
/// id; otherwise <see cref="ErrorCode"/> is <c>Unknown</c>.
/// </summary>
public class TtsException : Exception
{
    /// <summary>Stable classification (GH #69).</summary>
    public TtsErrorCode ErrorCode { get; }

    /// <summary>Offending credential/setup field, or empty.</summary>
    public string FieldKey { get; }

    /// <summary>Engine the failure belongs to, or empty.</summary>
    public string EngineId { get; }

    public TtsException(string message) : base(message)
    {
        ErrorCode = TtsErrorCode.Unknown;
        FieldKey = "";
        EngineId = "";
    }

    public TtsException(TtsErrorDetail detail)
        : base(detail.Message.Length > 0 ? detail.Message : detail.CodeName)
    {
        ErrorCode = detail.Code;
        FieldKey = detail.FieldKey;
        EngineId = detail.EngineId;
    }

    /// <summary>Safe, display-ready hint (from the code, not the raw message).</summary>
    public string? DisplayMessage =>
        ErrorCode == TtsErrorCode.Unknown ? null : Describe(ErrorCode);

    private static string Describe(TtsErrorCode code) => code switch
    {
        TtsErrorCode.MissingConfiguration => "A required setting is missing. Fill in the highlighted field.",
        TtsErrorCode.InvalidConfiguration => "One of the settings has an invalid value.",
        TtsErrorCode.CredentialsRejected => "The provider rejected these credentials. Check them and try again.",
        TtsErrorCode.NetworkError => "Could not reach the service. Check the connection and retry.",
        TtsErrorCode.ModelNotFound => "A required model or voice file is missing. Install or select it.",
        TtsErrorCode.MissingNativeDependency => "A required native library is missing. Reinstall the app package.",
        TtsErrorCode.EngineNotAvailable => "This engine is not available in the current build.",
        TtsErrorCode.LanguageNotSupported => "This voice's language is not supported by the engine.",
        TtsErrorCode.EngineFailure => "The speech engine failed. Try again.",
        _ => "An unknown error occurred.",
    };
}

/// <summary>
/// High-level .NET client for rust-tts-wrapper. Wraps a single engine
/// instance (a <c>tts_ctx*</c> on the C side) and exposes it as a managed,
/// IDisposable resource.
/// </summary>
public class TtsClient : IDisposable
{
    private IntPtr _ctx;
    private bool _disposed;

    // Strong refs to the native-callback delegates so the GC doesn't collect
    // them while native code still holds a function pointer.
    private Native.AudioCallbackNative? _audioNative;
    private Native.BoundaryCallbackNative? _boundaryNative;
    private Native.MarkCallbackNative? _markNative;
    private Native.VisemeCallbackNative? _visemeNative;
    private Native.VoidCallbackNative? _startNative;
    private Native.VoidCallbackNative? _endNative;
    private Native.ErrorCallbackNative? _errorNative;

    public TtsClient(string engineId = "system", Dictionary<string, string>? credentials = null)
    {
        var json = JsonSerializer.Serialize(credentials ?? new Dictionary<string, string>());
        _ctx = Native.tts_create(engineId, json);
        if (_ctx == IntPtr.Zero)
            throw CreateGlobalException(engineId);
    }

    /// <summary>Adopt an already-created context (#102 CreateForModel).</summary>
    internal TtsClient(IntPtr ctx)
    {
        _ctx = ctx;
    }

    // --- synthesis -----------------------------------------------------

    /// <summary>Speak <paramref name="text"/> asynchronously (engine-defined).</summary>
    public void Speak(string text)
    {
        ThrowIfDisposed();
        if (Native.tts_speak(_ctx, text) != 0)
            throw CreateException();
    }

    /// <summary>
    /// Speak pre-built SSML. The SSML bypasses rate/pitch/volume
    /// wrapping — callers embed all prosody themselves. Engines that
    /// parse SSML receive it directly; engines that do not (ElevenLabs)
    /// get it translated via SpeechMarkdown into their model-matched
    /// dialect.
    /// </summary>
    public void SpeakSsml(string ssml)
    {
        ThrowIfDisposed();
        if (Native.tts_speak_ssml(_ctx, ssml) != 0)
            throw CreateException();
    }

    /// <summary>Speak <paramref name="text"/> synchronously (block until done).</summary>
    public void SpeakSync(string text)
    {
        ThrowIfDisposed();
        if (Native.tts_speak_sync(_ctx, text) != 0)
            throw CreateException();
    }

    /// <summary>Synthesise <paramref name="text"/> to a PCM/MP3 byte buffer.</summary>
    public byte[] SynthToBytes(string text)
    {
        ThrowIfDisposed();
        IntPtr bufPtr;
        UIntPtr len;
        if (Native.tts_synth_to_bytes(_ctx, text, out bufPtr, out len) != 0)
            throw CreateException();

        // checked cast — UIntPtr → int can overflow on >2GiB buffers.
        long length = (long)len;
        if (length > int.MaxValue)
            throw new TtsException("Synthesised buffer exceeds 2 GiB");
        if (length == 0 || bufPtr == IntPtr.Zero) return Array.Empty<byte>();

        byte[] data = new byte[length];
        Marshal.Copy(bufPtr, data, 0, (int)length);
        Native.tts_free_bytes(bufPtr, len);
        return data;
    }

    // --- playback control ---------------------------------------------

    public void Stop() { ThrowIfDisposed(); Native.tts_stop(_ctx); }
    public void Pause() { ThrowIfDisposed(); Native.tts_pause(_ctx); }
    public void Resume() { ThrowIfDisposed(); Native.tts_resume(_ctx); }

    // --- per-instance settings ----------------------------------------

    public void SetVoice(string voiceId) { ThrowIfDisposed(); Native.tts_set_voice(_ctx, voiceId); }
    public void SetRate(float rate) { ThrowIfDisposed(); Native.tts_set_rate(_ctx, rate); }
    public void SetPitch(float pitch) { ThrowIfDisposed(); Native.tts_set_pitch(_ctx, pitch); }

    /// Whether this engine hands audio over live at this rate/pitch (#237).
    /// False means it finishes (or buffers) the whole utterance first, so a
    /// no-audio watchdog should split the text.
    public bool EngineStreams(float rate, float pitch)
    {
        ThrowIfDisposed();
        return Native.tts_engine_streams(_ctx, rate, pitch) != 0;
    }

    /// <summary>
    /// Sample rate (Hz) of the PCM16 mono audio this client's engine delivers
    /// (<see cref="SynthToBytes"/>, the audio callback): for a local model the
    /// model's own rate (sherpa-onnx: the loaded model's rate once loaded, its
    /// registry value before that), so an output converter can be sized before
    /// the first request (#244). 0 when the engine cannot say in advance (cloud
    /// engines) or no model is selected — then take the rate from the header
    /// of the WAV the native <c>tts_synth_to_wav</c> returns.
    /// </summary>
    public int SampleRate
    {
        get
        {
            ThrowIfDisposed();
            return Native.tts_get_sample_rate(_ctx);
        }
    }
    public void SetVolume(float volume) { ThrowIfDisposed(); Native.tts_set_volume(_ctx, volume); }

    // --- callbacks -----------------------------------------------------

    /// <summary>
    /// Register a streaming-audio callback. The previous callback (if any)
    /// is replaced. Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnAudio(AudioCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _audioNative = null;
            Native.tts_set_on_audio(_ctx, null, IntPtr.Zero);
            return;
        }

        _audioNative = (IntPtr bytes, UIntPtr len, IntPtr _userdata) =>
        {
            long n = (long)len;
            if (n == 0 || bytes == IntPtr.Zero)
            {
                callback(Array.Empty<byte>());
                return;
            }
            byte[] chunk = new byte[Math.Min(n, int.MaxValue)];
            Marshal.Copy(bytes, chunk, 0, chunk.Length);
            callback(chunk);
        };
        // Pass IntPtr.Zero as userdata — the closure captures `callback` directly.
        Native.tts_set_on_audio(_ctx, _audioNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a word-boundary callback. The previous callback (if any) is
    /// replaced. Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnBoundary(BoundaryCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _boundaryNative = null;
            Native.tts_set_on_boundary(_ctx, null, IntPtr.Zero);
            return;
        }

        _boundaryNative = (IntPtr wordPtr, int charOffset, int charLen,
            float start, float end, int estimated, IntPtr _userdata) =>
        {
            string word = wordPtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(wordPtr) ?? "";
            callback(word, charOffset, charLen, start, end, estimated != 0);
        };
        Native.tts_set_on_boundary(_ctx, _boundaryNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a mark/bookmark callback (SSML &lt;mark&gt;). Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnMark(MarkCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _markNative = null;
            Native.tts_set_on_mark(_ctx, null, IntPtr.Zero);
            return;
        }

        _markNative = (IntPtr namePtr, int charOffset, float start, float end, IntPtr _userdata) =>
        {
            string name = namePtr == IntPtr.Zero ? "" : Marshal.PtrToStringUTF8(namePtr) ?? "";
            callback(name, charOffset, start, end);
        };
        Native.tts_set_on_mark(_ctx, _markNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a viseme callback for lip-sync / facial animation.
    /// Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnViseme(VisemeCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _visemeNative = null;
            Native.tts_set_on_viseme(_ctx, null, IntPtr.Zero);
            return;
        }

        _visemeNative = (int visemeId, float offsetSec, IntPtr _userdata) =>
            callback(visemeId, offsetSec);
        Native.tts_set_on_viseme(_ctx, _visemeNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a callback fired when speech starts. Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnStart(LifecycleCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _startNative = null;
            Native.tts_set_on_start(_ctx, null, IntPtr.Zero);
            return;
        }
        _startNative = (IntPtr _userdata) => callback();
        Native.tts_set_on_start(_ctx, _startNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a callback fired when speech completes successfully.
    /// Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnEnd(LifecycleCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _endNative = null;
            Native.tts_set_on_end(_ctx, null, IntPtr.Zero);
            return;
        }
        _endNative = (IntPtr _userdata) => callback();
        Native.tts_set_on_end(_ctx, _endNative, IntPtr.Zero);
    }

    /// <summary>
    /// Register a callback fired when speech fails. The error message is
    /// valid only for the duration of the callback. Pass <c>null</c> to clear.
    /// </summary>
    public void SetOnError(ErrorCallback? callback)
    {
        ThrowIfDisposed();
        if (callback == null)
        {
            _errorNative = null;
            Native.tts_set_on_error(_ctx, null, IntPtr.Zero);
            return;
        }
        _errorNative = (IntPtr errorPtr, IntPtr _userdata) =>
        {
            string msg = errorPtr == IntPtr.Zero ? "unknown error" : Marshal.PtrToStringUTF8(errorPtr) ?? "unknown error";
            callback(msg);
        };
        Native.tts_set_on_error(_ctx, _errorNative, IntPtr.Zero);
    }

    // --- enumeration ---------------------------------------------------

    /// <summary>List the voices installed on this engine.</summary>
    public List<TtsVoice> GetVoices()
    {
        ThrowIfDisposed();
        if (Native.tts_get_voices(_ctx, out IntPtr arr, out int count) != 0)
            throw CreateException();
        var voices = MarshalVoiceArray(arr, count);
        // #179: attach the full language array + default locale when the
        // native library exposes it (older builds without the symbol keep
        // the scalar-only behavior).
        try
        {
            IntPtr ptr = Native.tts_get_voices_json(_ctx);
            if (ptr != IntPtr.Zero)
            {
                try
                {
                    MergeLanguages(voices, Marshal.PtrToStringUTF8(ptr) ?? "[]");
                }
                finally
                {
                    Native.tts_free_string(ptr);
                }
            }
        }
        catch (EntryPointNotFoundException)
        {
            // native library predates #179
        }
        return voices;
    }

    /// <summary>
    /// Copy the language array from the voices JSON onto the matching
    /// voice objects (by index, the ABI's order). Split out so it can be
    /// tested without the native library (#179).
    /// </summary>
    internal static void MergeLanguages(List<TtsVoice> voices, string json)
    {
        using var doc = System.Text.Json.JsonDocument.Parse(json);
        int i = 0;
        foreach (var entry in doc.RootElement.EnumerateArray())
        {
            if (i >= voices.Count) break;
            if (entry.TryGetProperty("defaultLanguage", out var def))
                voices[i].DefaultLanguage = def.GetString() ?? "";
            if (entry.TryGetProperty("languages", out var langs))
                foreach (var l in langs.EnumerateArray())
                    voices[i].Languages.Add(new TtsLanguage(
                        l.GetProperty("bcp47").GetString() ?? "",
                        l.GetProperty("iso639_3").GetString() ?? "",
                        l.GetProperty("display").GetString() ?? ""));
            i++;
        }
    }

    /// <summary>List all engines compiled into this build.</summary>
    public static List<TtsEngineInfo> ListEngines()
    {
        if (Native.tts_get_engines(out IntPtr arr, out int count) != 0)
            throw new TtsException(GetGlobalLastError() ?? "unknown error"); // static call: keep simple
        return MarshalEngineArray(arr, count);
    }

    /// <summary>Number of engines available. Convenience over <see cref="ListEngines"/>.</summary>
    public static int EngineCount() => Native.tts_get_engine_count();

    // --- error handling ------------------------------------------------

    /// <summary>Last error for this context, or null if none.</summary>
    public string? GetLastError()
    {
        if (_ctx == IntPtr.Zero) return null;
        IntPtr ptr = Native.tts_get_last_error(_ctx);
        return ptr == IntPtr.Zero ? null : Marshal.PtrToStringUTF8(ptr);
    }

    /// <summary>Global last error (used when no context exists, e.g. tts_create).</summary>
    public static string? GetGlobalLastError()
    {
        IntPtr ptr = Native.tts_get_last_error(IntPtr.Zero);
        return ptr == IntPtr.Zero ? null : Marshal.PtrToStringUTF8(ptr);
    }

    /// <summary>
    /// Structured detail for this context's last error, or null (GH #69).
    /// On native builds without the detail API the fallback carries the
    /// message with an <see cref="TtsErrorCode.Unknown"/> code.
    /// </summary>
    public TtsErrorDetail? GetLastErrorDetail()
    {
        if (_ctx == IntPtr.Zero) return null;
        return ReadDetail(_ctx, static ctx => Native.tts_get_last_error_detail_json(ctx));
    }

    /// <summary>Structured detail for the global (create-time) error, or null.</summary>
    public static TtsErrorDetail? GetGlobalLastErrorDetail() =>
        ReadDetail(IntPtr.Zero, static ctx => Native.tts_get_last_error_detail_json(ctx));

    /// <summary>Stable code for this context's last error (0 = none).</summary>
    public TtsErrorCode LastErrorCode()
    {
        if (_ctx == IntPtr.Zero) return TtsErrorCode.Unknown;
        return (TtsErrorCode)Native.tts_get_last_error_code(_ctx);
    }

    /// <summary>
    /// Verify credentials with an explicit "unverified" state (GH #69).
    /// Static-catalog engines (e.g. OpenAI) answer
    /// <see cref="CredentialStatus.Unverified"/> — enumerating their
    /// voices proves nothing about the key. A failed check (missing
    /// field, network) returns <c>Status = null</c> with
    /// <see cref="CredentialCheckResult.Error"/> carrying the stable
    /// code and field key.
    /// </summary>
    public CredentialCheckResult CheckCredentials()
    {
        ThrowIfDisposed();
        int rc = Native.tts_check_credentials(_ctx);
        switch (rc)
        {
            case 1:
                return new CredentialCheckResult { Status = CredentialStatus.Verified };
            case 0:
                return new CredentialCheckResult { Status = CredentialStatus.Rejected };
            case 2:
                return new CredentialCheckResult { Status = CredentialStatus.Unverified };
            default:
                return new CredentialCheckResult { Error = GetLastErrorDetail() };
        }
    }

    /// <summary>
    /// The typed setup schema for every engine compiled into this
    /// native build (GH #68): fields with kinds (secret / file path /
    /// directory / URL / choice / number / text) plus capability flags,
    /// so a settings UI renders engine rows without a provider switch.
    /// </summary>
    public static List<TtsEngineSetup> GetEngineSetups()
    {
        IntPtr ptr = Native.tts_get_engine_setups_json();
        if (ptr == IntPtr.Zero)
            throw new TtsException("tts_get_engine_setups_json returned null");
        // The Rust side emits UTF-8 (labels/placeholders may be non-ASCII).
        string json = Marshal.PtrToStringUTF8(ptr) ?? "[]";
        Native.tts_free_string(ptr);
        return TtsEngineSetup.FromJsonArray(json)
            ?? throw new TtsException($"Engine setup JSON failed to parse: {Truncate(json, 200)}");
    }

    /// <summary>The setup schema for one engine id, or null if unknown.</summary>
    public static TtsEngineSetup? GetEngineSetup(string engineId) =>
        GetEngineSetups().FirstOrDefault(s => s.Id == engineId);

    // --- engine-agnostic local-model management (#102) -------------------

    /// <summary>
    /// The local-model catalogue (every compiled-in local engine when
    /// <paramref name="engineId"/> is null). An empty list is success.
    /// </summary>
    public static List<TtsLocalModel> GetLocalModels(string? engineId = null)
    {
        IntPtr ptr = Native.tts_models_json(engineId);
        if (ptr == IntPtr.Zero)
            throw new TtsException("tts_models_json returned null");
        string json = Marshal.PtrToStringUTF8(ptr) ?? "[]";
        Native.tts_free_string(ptr);
        return ParseModels(json, "tts_models_json");
    }

    /// <summary>One catalogue entry, or null when the id is unknown.</summary>
    public static TtsLocalModel? GetLocalModel(string? engineId, string modelId)
    {
        IntPtr ptr = Native.tts_model_info_json(engineId, modelId);
        if (ptr == IntPtr.Zero)
            return null;
        string json = Marshal.PtrToStringUTF8(ptr) ?? "{}";
        Native.tts_free_string(ptr);
        try
        {
            using var doc = JsonDocument.Parse(json);
            return doc.RootElement.ValueKind == JsonValueKind.Object
                ? TtsLocalModel.FromJson(doc.RootElement)
                : null;
        }
        catch (JsonException e)
        {
            throw new TtsException($"tts_model_info_json JSON failed to parse: {e.Message}");
        }
    }

    /// <summary>Case-insensitive substring search across every catalogue.</summary>
    public static List<TtsLocalModel> SearchModels(string query, int limit = 50)
    {
        IntPtr ptr = Native.tts_search_models_json(query, limit);
        if (ptr == IntPtr.Zero)
            throw new TtsException("tts_search_models_json returned null");
        string json = Marshal.PtrToStringUTF8(ptr) ?? "[]";
        Native.tts_free_string(ptr);
        return ParseModels(json, "tts_search_models_json");
    }

    /// <summary>
    /// The engine's models directory (<c>TTS_MODELS_DIR</c> honored),
    /// or null when the engine has no model source in this build.
    /// </summary>
    public static string? GetModelsDir(string engineId)
    {
        IntPtr ptr = Native.tts_models_dir(engineId);
        if (ptr == IntPtr.Zero)
            return null;
        string dir = Marshal.PtrToStringUTF8(ptr) ?? "";
        Native.tts_free_string(ptr);
        return dir.Length > 0 ? dir : null;
    }

    /// <summary>The ctx-free installed-voice catalogue (no credentials).</summary>
    public static List<TtsInstalledVoice> GetInstalledVoices()
    {
        IntPtr ptr = Native.tts_installed_voice_catalog_json();
        if (ptr == IntPtr.Zero)
            throw new TtsException("tts_installed_voice_catalog_json returned null");
        string json = Marshal.PtrToStringUTF8(ptr) ?? "[]";
        Native.tts_free_string(ptr);
        try
        {
            using var doc = JsonDocument.Parse(json);
            return doc.RootElement.ValueKind == JsonValueKind.Array
                ? doc.RootElement.EnumerateArray().Select(TtsInstalledVoice.FromJson).ToList()
                : throw new TtsException("tts_installed_voice_catalog_json returned unparseable JSON");
        }
        catch (JsonException e)
        {
            throw new TtsException($"voice catalogue JSON failed to parse: {e.Message}");
        }
    }

    /// <summary>
    /// Install a model — SYNCHRONOUS on the calling thread (progress
    /// and cancellation fire there). Throws <see cref="TtsException"/>
    /// (network / checksum / insufficient disk / install-in-progress /
    /// cancelled) with the structured detail attached.
    /// </summary>
    public static void InstallModel(
        string engineId,
        string modelId,
        Action<double, string>? onProgress = null,
        Func<bool>? cancelled = null)
    {
        // Trampolines: keep the delegates rooted for the call's duration
        // (the marshaller would otherwise be free to collect them).
        Native.InstallProgressNative? progress = onProgress is null
            ? null
            : (fraction, stagePtr, _) =>
            {
                string stage = Marshal.PtrToStringUTF8(stagePtr) ?? "";
                onProgress(fraction, stage);
            };
        Native.InstallCancelledNative? cancel = cancelled is null
            ? null
            : _ => cancelled();
        var keepAlive = new object?[] { progress, cancel };

        bool ok = Native.tts_model_install(engineId, modelId, progress, cancel, IntPtr.Zero);
        GC.KeepAlive(keepAlive);
        if (!ok)
            throw ModelOpFailure("installing", modelId);
    }

    /// <summary>
    /// Install a model on a thread-pool thread with the idiomatic
    /// progress/cancellation surface; the native call stays
    /// synchronous per its contract (#102 F6).
    /// </summary>
    public static Task InstallModelAsync(
        string engineId,
        string modelId,
        IProgress<(double Fraction, string Stage)>? progress = null,
        CancellationToken cancellationToken = default)
    {
        return Task.Run(() =>
        {
            cancellationToken.ThrowIfCancellationRequested();
            InstallModel(
                engineId,
                modelId,
                (f, s) => progress?.Report((f, s)),
                () => cancellationToken.IsCancellationRequested);
        }, cancellationToken);
    }

    /// <summary>
    /// Adopt an EXISTING model directory at the engine's
    /// <c>models_dir/&lt;modelId&gt;</c> as installed (#106): validates
    /// the files and writes the neutral manifest. For migrating an
    /// app's own model layout — move the verified files into place
    /// first; the app's own markers stay the app's.
    /// </summary>
    public static void AdoptModel(string engineId, string modelId)
    {
        if (!Native.tts_model_adopt(engineId, modelId))
            throw ModelOpFailure("adopting", modelId);
    }

    /// <summary>Remove an installed model (files + neutral manifest).</summary>
    public static void UninstallModel(string engineId, string modelId)
    {
        if (!Native.tts_model_uninstall(engineId, modelId))
            throw ModelOpFailure("uninstalling", modelId);
    }

    /// <summary>
    /// Create a client for a catalogued model — the credentials format
    /// stays private to the native layer (#102 F5).
    /// </summary>
    public static TtsClient CreateForModel(string engineId, string modelId)
    {
        IntPtr ctx = Native.tts_create_for_model(engineId, modelId);
        return ctx != IntPtr.Zero
            ? new TtsClient(ctx)
            : throw CreateGlobalException($"tts_create_for_model({engineId}, {modelId})");
    }

    /// <summary>Structured-detail exception for a failed model op.</summary>
    private static TtsException ModelOpFailure(string what, string modelId)
    {
        if (GetGlobalLastErrorDetail() is { } detail && detail.Code != TtsErrorCode.Unknown)
            return new TtsException(detail);
        return new TtsException($"{what} '{modelId}' failed: {GetGlobalLastError() ?? "unknown error"}");
    }

    private static List<TtsLocalModel> ParseModels(string json, string what)
    {
        try
        {
            using var doc = JsonDocument.Parse(json);
            return doc.RootElement.ValueKind == JsonValueKind.Array
                ? doc.RootElement.EnumerateArray().Select(TtsLocalModel.FromJson).ToList()
                : throw new TtsException($"{what} returned unparseable JSON");
        }
        catch (JsonException e)
        {
            throw new TtsException($"{what} JSON failed to parse: {e.Message}");
        }
    }

    private static string Truncate(string s, int max) =>
        s.Length <= max ? s : s[..max] + "…";

    private static TtsErrorDetail? ReadDetail(IntPtr ctx, Func<IntPtr, IntPtr> readJson)
    {
        IntPtr ptr = readJson(ctx);
        if (ptr == IntPtr.Zero)
        {
            // Older native build (no detail API) — fall back to the
            // message with an Unknown code.
            string? msg = ctx == IntPtr.Zero ? GetGlobalLastError() : null;
            return msg is null ? null : new TtsErrorDetail
            {
                Code = TtsErrorCode.Unknown,
                CodeName = "Unknown",
                Message = msg,
                DisplayMessage = "",
                EngineId = "",
                FieldKey = "",
            };
        }
        try
        {
            // UTF-8: the Rust side emits UTF-8, and display messages can
            // carry non-ASCII (field labels, engine names).
            string json = Marshal.PtrToStringUTF8(ptr) ?? "";
            return TtsErrorDetail.FromJson(json);
        }
        finally
        {
            Native.tts_free_string(ptr);
        }
    }

    /// <summary>Build a TtsException from the context's structured error,
    /// degrading to the plain message on older native builds.</summary>
    private TtsException CreateException() =>
        GetLastErrorDetail() is { } detail && detail.Code != TtsErrorCode.Unknown
            ? new TtsException(detail)
            : new TtsException(GetLastError() ?? "unknown error");

    private static TtsException CreateGlobalException(string engineId)
    {
        if (GetGlobalLastErrorDetail() is { } detail && detail.Code != TtsErrorCode.Unknown)
            return new TtsException(detail);
        return new TtsException($"Failed to create engine '{engineId}': {GetGlobalLastError()}");
    }

    // --- lifecycle -----------------------------------------------------

    public void Dispose()
    {
        if (_disposed) return;
        if (_ctx != IntPtr.Zero)
        {
            Native.tts_destroy(_ctx);
            _ctx = IntPtr.Zero;
        }
        _disposed = true;
        GC.SuppressFinalize(this);
    }

    ~TtsClient() => Dispose();

    // --- private helpers ----------------------------------------------

    private void ThrowIfDisposed()
    {
        if (_disposed || _ctx == IntPtr.Zero)
            throw new ObjectDisposedException(nameof(TtsClient));
    }

    private static List<TtsVoice> MarshalVoiceArray(IntPtr arr, int count)
    {
        var list = new List<TtsVoice>(count);
        if (arr == IntPtr.Zero || count <= 0) return list;

        int structSize = Marshal.SizeOf<TtsVoiceNative>();
        for (int i = 0; i < count; i++)
        {
            IntPtr item = IntPtr.Add(arr, i * structSize);
            var native = Marshal.PtrToStructure<TtsVoiceNative>(item);
            list.Add(new TtsVoice(
                PtrToUtf8(native.Id),
                PtrToUtf8(native.Name),
                PtrToUtf8(native.Language),
                PtrToUtf8(native.Gender),
                PtrToUtf8(native.Engine)));
        }
        Native.tts_free_voices(arr, count);
        return list;
    }

    private static List<TtsEngineInfo> MarshalEngineArray(IntPtr arr, int count)
    {
        var list = new List<TtsEngineInfo>(count);
        if (arr == IntPtr.Zero || count <= 0) return list;

        int structSize = Marshal.SizeOf<TtsEngineInfoNative>();
        for (int i = 0; i < count; i++)
        {
            IntPtr item = IntPtr.Add(arr, i * structSize);
            var native = Marshal.PtrToStructure<TtsEngineInfoNative>(item);
            list.Add(new TtsEngineInfo(
                PtrToUtf8(native.Id),
                PtrToUtf8(native.Name),
                native.NeedsCredentials,
                PtrToUtf8(native.CredentialKeysJson)));
        }
        Native.tts_free_engines(arr, count);
        return list;
    }

    private static string PtrToUtf8(IntPtr ptr) =>
        ptr == IntPtr.Zero ? "" : (Marshal.PtrToStringUTF8(ptr) ?? "");
}
