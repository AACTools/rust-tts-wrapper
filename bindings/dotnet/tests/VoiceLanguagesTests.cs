// #179: the voice language-array merge is pure managed logic, tested
// without the native library.

using System.Collections.Generic;
using RustTtsWrapper;
using Xunit;

namespace RustTtsWrapper.Bindings.Tests;

public class VoiceLanguagesTests
{
    [Fact]
    public void MergeLanguages_AttachesTheArrayAndDefault()
    {
        var voices = new List<TtsVoice>
        {
            new("0", "a", "en-US", "Unknown", "sherpaonnx"),
            new("1", "b", "fr", "Female", "sherpaonnx"),
        };
        const string json = """
            [
              {"defaultLanguage": "en-US",
               "languages": [
                 {"bcp47": "en-US", "iso639_3": "eng", "display": "English (United States)"},
                 {"bcp47": "es", "iso639_3": "spa", "display": "Spanish"}
               ]},
              {"defaultLanguage": "fr",
               "languages": [{"bcp47": "fr", "iso639_3": "fra", "display": "French"}]}
            ]
            """;

        TtsClient.MergeLanguages(voices, json);

        Assert.Equal("en-US", voices[0].DefaultLanguage);
        Assert.Equal(2, voices[0].Languages.Count);
        Assert.Equal("spa", voices[0].Languages[1].Iso639_3);
        Assert.Equal("French", voices[1].Languages[0].Display);
        Assert.Equal("fr", voices[1].DefaultLanguage);
    }

    [Fact]
    public void MergeLanguages_IgnoresExtraEntriesAndEmptyJson()
    {
        var voices = new List<TtsVoice> { new("0", "a", "en", "", "x") };
        TtsClient.MergeLanguages(voices, """[{"defaultLanguage":"en","languages":[]},{"defaultLanguage":"de"}]""");
        Assert.Equal("en", voices[0].DefaultLanguage);
        Assert.Empty(voices[0].Languages);

        // No voices: nothing to merge, no exception.
        TtsClient.MergeLanguages(new List<TtsVoice>(), """[{"defaultLanguage":"en"}]""");
    }
}
