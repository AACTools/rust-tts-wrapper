using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace RustTtsWrapper;

/// <summary>
/// A voice enrolled with a cloning engine. <see cref="VoiceId"/> is an
/// ordinary voice string: pass it to <see cref="TtsClient.SetVoice"/> (on a
/// client created with the same engine and credentials) to speak with the
/// cloned voice. <see cref="Model"/> is set when the provider binds voices
/// to a specific model — synthesis must then use that model.
/// </summary>
public sealed record ClonedVoiceHandle(string Engine, string VoiceId, string? Model);

/// <summary>
/// The consent gate some engines (Google Instant Custom Voice, Azure
/// Personal Voice) impose before enrolment: the exact <see cref="Script"/>
/// the user must record, its <see cref="Locale"/>, and the extra metadata
/// keys (<see cref="MetadataKeys"/>) the enrolment request must carry.
/// Ask <see cref="VoiceCloner.GetConsentSpec"/> before recording anything.
/// </summary>
public sealed record CloneConsentSpec(string Script, string Locale, IReadOnlyList<string> MetadataKeys);

/// <summary>Result of an enrolment attempt or poll.</summary>
public abstract record CloneOutcome
{
    /// <summary>The voice is enrolled and ready to speak with.</summary>
    public sealed record Ready(ClonedVoiceHandle Handle) : CloneOutcome;

    /// <summary>
    /// The provider accepted the enrolment and is still working (Azure
    /// Personal Voice). Poll <see cref="VoiceCloner.PollClone"/> with
    /// <see cref="JobId"/> until it resolves to <see cref="Ready"/> or throws.
    /// </summary>
    public sealed record Pending(string JobId) : CloneOutcome;
}

/// <summary>One enrolment request for <see cref="VoiceCloner.CloneVoice"/>.</summary>
public sealed class CloneVoiceRequest
{
    /// <summary>Display name for the voice (also seeds provider-side names).</summary>
    public required string Name { get; init; }

    /// <summary>
    /// Path to the reference recording (wav/mp3/m4a/flac), or to an Apple
    /// Personal Voice "Recordings" zip export.
    /// </summary>
    public required string Source { get; init; }

    /// <summary>BCP-47 hint for the recording (e.g. "en"); some providers require it.</summary>
    public string? Language { get; init; }

    /// <summary>
    /// Exact transcript of <see cref="Source"/>. Required by some engines
    /// (ZipVoice, Resemble); ignored by others.
    /// </summary>
    public string? Transcript { get; init; }

    /// <summary>
    /// Path to the consent-script recording. Required when
    /// <see cref="VoiceCloner.GetConsentSpec"/> returns a spec for the engine.
    /// </summary>
    public string? ConsentFile { get; init; }

    /// <summary>Provider metadata for the consent recording (locale, talent name, …).</summary>
    public IReadOnlyDictionary<string, string>? ConsentMetadata { get; init; }
}

/// <summary>
/// Voice enrolment over the native <c>tts_clone_*</c> ABI: bank a voice
/// once with a cloning-capable cloud engine (Qwen, ElevenLabs, Google,
/// Azure) or a local engine, then speak with it through the ordinary
/// <see cref="TtsClient"/> surface using the returned
/// <see cref="ClonedVoiceHandle.VoiceId"/>.
///
/// Every method throws <see cref="TtsException"/> when the native side
/// answers <c>{"error": …}</c> (including builds compiled without the
/// <c>cloning</c> feature).
/// </summary>
public static class VoiceCloner
{
    /// <summary>Engine ids whose cloners this native build compiled in.</summary>
    public static IReadOnlyList<string> CloningEngines()
    {
        using var doc = CallJson(Native.tts_cloning_engines(), "tts_cloning_engines");
        var root = doc.RootElement;
        if (root.ValueKind != JsonValueKind.Array)
            throw new TtsException($"tts_cloning_engines: expected a JSON array, got {root.ValueKind}");
        var engines = new List<string>();
        foreach (var item in root.EnumerateArray())
            if (item.ValueKind == JsonValueKind.String)
                engines.Add(item.GetString()!);
        return engines;
    }

    /// <summary>
    /// The consent script <paramref name="engineId"/> needs recorded before
    /// enrolment, or null when the engine enrolls instantly.
    /// </summary>
    public static CloneConsentSpec? GetConsentSpec(
        string engineId, IReadOnlyDictionary<string, string>? credentials = null)
    {
        using var doc = CallJson(
            Native.tts_clone_consent_spec(engineId, CredentialsJson(credentials)),
            "tts_clone_consent_spec");
        var root = doc.RootElement;
        if (root.ValueKind == JsonValueKind.Null) return null;
        var keys = new List<string>();
        if (root.TryGetProperty("metadataKeys", out var metadataKeys)
            && metadataKeys.ValueKind == JsonValueKind.Array)
        {
            foreach (var key in metadataKeys.EnumerateArray())
                if (key.ValueKind == JsonValueKind.String)
                    keys.Add(key.GetString()!);
        }
        return new CloneConsentSpec(
            GetStringOrEmpty(root, "script"),
            GetStringOrEmpty(root, "locale"),
            keys);
    }

    /// <summary>Enroll <paramref name="request"/> with <paramref name="engineId"/>.</summary>
    public static CloneOutcome CloneVoice(
        string engineId,
        IReadOnlyDictionary<string, string>? credentials,
        CloneVoiceRequest request)
    {
        var requestJson = JsonSerializer.Serialize(new CloneRequestDto
        {
            Name = request.Name,
            Language = request.Language,
            Source = request.Source,
            Transcript = request.Transcript,
            ConsentFile = request.ConsentFile,
            ConsentMetadata = request.ConsentMetadata,
        });
        using var doc = CallJson(
            Native.tts_clone_voice(engineId, CredentialsJson(credentials), requestJson),
            "tts_clone_voice");
        return ParseOutcome(doc.RootElement, "tts_clone_voice");
    }

    /// <summary>Poll an async enrolment started by <see cref="CloneVoice"/>.</summary>
    public static CloneOutcome PollClone(
        string engineId, IReadOnlyDictionary<string, string>? credentials, string jobId)
    {
        using var doc = CallJson(
            Native.tts_poll_clone(engineId, CredentialsJson(credentials), jobId),
            "tts_poll_clone");
        return ParseOutcome(doc.RootElement, "tts_poll_clone");
    }

    /// <summary>Delete an enrolled voice at the provider (quota hygiene).</summary>
    public static void DeleteClone(
        string engineId, IReadOnlyDictionary<string, string>? credentials, ClonedVoiceHandle handle)
    {
        var handleJson = JsonSerializer.Serialize(new CloneHandleDto
        {
            Engine = handle.Engine,
            VoiceId = handle.VoiceId,
            Model = handle.Model,
        });
        using var doc = CallJson(
            Native.tts_delete_clone(engineId, CredentialsJson(credentials), handleJson),
            "tts_delete_clone");
        // A {"deleted": true} answer is success; anything else parseable
        // without an error field is tolerated for forward compatibility.
    }

    // --- helpers ------------------------------------------------------------

    private static string CredentialsJson(IReadOnlyDictionary<string, string>? credentials) =>
        JsonSerializer.Serialize(credentials ?? new Dictionary<string, string>());

    /// <summary>
    /// Copy + free a native JSON string and parse it, translating the
    /// <c>{"error": …}</c> envelope into <see cref="TtsException"/>.
    /// </summary>
    private static JsonDocument CallJson(IntPtr ptr, string fn)
    {
        if (ptr == IntPtr.Zero)
            throw new TtsException($"{fn} returned null");
        // The Rust side emits UTF-8.
        var json = Marshal.PtrToStringUTF8(ptr) ?? "{}";
        Native.tts_free_string(ptr);
        JsonDocument doc;
        try
        {
            doc = JsonDocument.Parse(json);
        }
        catch (JsonException e)
        {
            throw new TtsException($"{fn} JSON failed to parse: {e.Message}");
        }
        if (doc.RootElement.ValueKind == JsonValueKind.Object
            && doc.RootElement.TryGetProperty("error", out var error)
            && error.ValueKind == JsonValueKind.String)
        {
            var message = error.GetString()!;
            doc.Dispose();
            throw new TtsException(message);
        }
        return doc;
    }

    private static CloneOutcome ParseOutcome(JsonElement root, string fn)
    {
        if (root.ValueKind == JsonValueKind.Object)
        {
            if (root.TryGetProperty("handle", out var handle)
                && handle.ValueKind == JsonValueKind.Object)
            {
                return new CloneOutcome.Ready(new ClonedVoiceHandle(
                    GetStringOrEmpty(handle, "engine"),
                    GetStringOrEmpty(handle, "voice_id"),
                    handle.TryGetProperty("model", out var model) && model.ValueKind == JsonValueKind.String
                        ? model.GetString()
                        : null));
            }
            if (root.TryGetProperty("jobId", out var jobId)
                && jobId.ValueKind == JsonValueKind.String)
            {
                return new CloneOutcome.Pending(jobId.GetString()!);
            }
        }
        throw new TtsException($"{fn}: unexpected response shape");
    }

    private static string GetStringOrEmpty(JsonElement obj, string property) =>
        obj.TryGetProperty(property, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString()!
            : "";

    // Wire shapes (camelCase request; snake_case handle, as serde emits).
    private sealed class CloneRequestDto
    {
        [JsonPropertyName("name")] public string? Name { get; init; }
        [JsonPropertyName("language")] public string? Language { get; init; }
        [JsonPropertyName("source")] public string? Source { get; init; }
        [JsonPropertyName("transcript")] public string? Transcript { get; init; }
        [JsonPropertyName("consentFile")] public string? ConsentFile { get; init; }
        [JsonPropertyName("consentMetadata")] public IReadOnlyDictionary<string, string>? ConsentMetadata { get; init; }
    }

    private sealed class CloneHandleDto
    {
        [JsonPropertyName("engine")] public string? Engine { get; init; }
        [JsonPropertyName("voice_id")] public string? VoiceId { get; init; }
        [JsonPropertyName("model")] public string? Model { get; init; }
    }
}
