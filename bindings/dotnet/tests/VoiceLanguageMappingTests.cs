// #160: the compat wrapper's voice mapping must hand consumers a real
// BCP-47 tag, not the native "display [tag]" string verbatim.
//
// Pure managed tests — no native library needed.

using Xunit;

namespace RustTtsWrapper.Bindings.Tests;

public class VoiceLanguageMappingTests
{
    [Theory]
    [InlineData("American English [en-US]", "en-US", "American English")]
    [InlineData("British English [en-GB]", "en-GB", "British English")]
    [InlineData("English (United States) [en-US]", "en-US", "English (United States)")]
    // no display name: the native string is the bare tag
    [InlineData("en-GB", "en-GB", "en-GB")]
    [InlineData("", "", "")]
    public void SplitLanguage_SeparatesTagFromDisplay(string native, string tag, string display)
    {
        var (bcp47, shown) = RustTtsClient.SplitLanguage(native);
        Assert.Equal(tag, bcp47);
        Assert.Equal(display, shown);
    }

    [Fact]
    public void SplitLanguage_Bcp47IsNeverADisplayName()
    {
        // The exact shape sherpa voices now produce: the tag is the
        // bracketed tail, never the human-readable head.
        foreach (var native in new[] { "American English [en-US]", "British English [en-GB]" })
        {
            var (bcp47, _) = RustTtsClient.SplitLanguage(native);
            Assert.DoesNotContain(" ", bcp47);
            Assert.DoesNotContain("[", bcp47);
            Assert.StartsWith("en-", bcp47);
        }
    }
}
