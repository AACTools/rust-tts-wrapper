// Voice-cloning binding tests (tts_clone_* ABI).
//
// The shared library must be built with the `cloning` feature and located
// via TTS_WRAPPER_LIB, or on the OS loader's path:
//   cargo build --release --no-default-features --features sapi,cloud,cloning
//
// These tests never touch the network: bogus engines and missing job ids
// must fail before any provider call.

using Xunit;

namespace RustTtsWrapper.Bindings.Tests;

public class CloningTests
{
    [Fact]
    public void EnginesListIncludesCloudProviders()
    {
        var engines = VoiceCloner.CloningEngines();
        Assert.Contains("azure", engines);
        Assert.Contains("google", engines);
        Assert.Contains("elevenlabs", engines);
        Assert.Contains("qwen", engines);
    }

    [Fact]
    public void BogusEngineCloneThrows()
    {
        var ex = Assert.Throws<TtsException>(() => VoiceCloner.CloneVoice(
            "bogus-clone-engine", null,
            new CloneVoiceRequest { Name = "Test", Source = "missing.wav" }));
        Assert.Contains("bogus-clone-engine", ex.Message);
    }

    [Fact]
    public void BogusEngineConsentSpecThrows()
    {
        Assert.Throws<TtsException>(() => VoiceCloner.GetConsentSpec("bogus-clone-engine"));
    }

    [Fact]
    public void PollWithoutJobIdThrows()
    {
        Assert.Throws<TtsException>(() => VoiceCloner.PollClone("azure", null, ""));
    }

    [Fact]
    public void CloneWithoutRecordingThrows()
    {
        // Real engine, no credentials needed to reach request validation:
        // the missing source file must surface as an error, not a crash.
        Assert.Throws<TtsException>(() => VoiceCloner.CloneVoice(
            "elevenlabs",
            new Dictionary<string, string> { ["apiKey"] = "dummy" },
            new CloneVoiceRequest { Name = "Test", Source = "missing-file.wav" }));
    }
}
