# Swift usage

Add the `RustTtsWrapper` product from
[AACTools/rust-tts-wrapper](https://github.com/AACTools/rust-tts-wrapper).
Use a release tag that includes `RustTtsNative.xcframework.zip`.
The Swift package supports macOS 13 and iOS 16 or later. The XCFramework
includes Apple Silicon and Intel slices for macOS and iOS Simulator,
and an arm64 slice for iOS devices. It includes cloud providers and Sherpa-ONNX.

```swift
import RustTtsWrapper

let client = try TtsClient(engineId: "openai", credentials: ["apiKey": "your-key"])

client.setOnBoundary { word, offset, len, start, end, estimated in
    print("\(word): \(start)-\(end) \(estimated ? "estimated" : "measured")")
}

client.setVoice("alloy")
client.setRate(1.1)
try client.speakSync("Hello world")
client.stop()
```

## Build from a local checkout

On macOS with Xcode and Rust installed, run these commands from the
repository root.

```bash
scripts/apple/build-xcframework.sh
RUST_TTS_USE_LOCAL_XCFRAMEWORK=1 scripts/apple/smoke-test.sh
```

The script builds `target/apple/RustTtsNative.xcframework`. Add the repository
root as a local Swift package to use it in an app. If the checkout already has
a release pin, set `RUST_TTS_USE_LOCAL_XCFRAMEWORK=1` for the build to select the
local archive.

The standalone `bindings/swift` package can still link against a Cargo build
through `TTS_WRAPPER_LIB_DIR`.

```bash
cargo build --no-default-features --features avsynth,cloud
TTS_WRAPPER_LIB_DIR="$PWD/target/debug" swift test --package-path bindings/swift
```

## Stage a release

1. Build the zip from the source revision intended for the release. Run the
   Apple SwiftPM workflow and download its `apple-swiftpm` artifact, or run
   the local XCFramework build and smoke test.
2. Create a draft GitHub release for the next `vX.Y.Z` tag. Attach the
   `RustTtsNative.xcframework.zip` that passed the smoke test.
3. Run `scripts/apple/pin-release.sh vX.Y.Z PATH_TO_ZIP` and commit the change
   to `Package.swift`. If the native source or ABI changes, build and stage a
   new zip and update the pin before tagging.
4. Push `vX.Y.Z` at the commit with the new pin. The Publish workflow checks
   the staged zip against the pin and publishes the draft with the other
   release assets.

## Engine selection & credentials

```swift
let engines = TtsClient.listEngines()      // ids compiled into this build
let voices  = try client.getVoices()

let azure = try TtsClient(engineId: "azure",
                          credentials: ["subscriptionKey": "…", "region": "eastus"])
```

Credentials are `[String: String]` dictionaries serialised to the JSON
the Rust factory parses (canonical keys — see the
[engines doc](engines.md)).

## Listing Sherpa-ONNX models

Use `try TtsClient.sherpaModelsJSON()` to read the model registry bundled with
the native build. It returns a JSON object keyed by model ID, with the original
download metadata, languages, and licence fields. The call works offline and
throws `engineNotAvailable` when the native build excludes Sherpa-ONNX.

The rate to size an output converter from when playing the raw PCM of
`synthToBytes` is `client.sampleRate`: for a local model it is the model's
own rate (sherpa-onnx reports the loaded model's rate once loaded, its
registry value before that); `0` when the engine cannot say in advance
(cloud engines) — then take the rate from the header of the WAV
`synthToWav` returns, which is authoritative either way. Each catalogue
entry's `sample_rate` carries the same number per model (16 000, 22 050,
24 000 or 44 100 Hz, and 8 000 for the two aishell3 voices — the families
differ). (rust-tts-wrapper releases up to and including 1.24.0 shipped a
registry that listed several 22.05 kHz voices — Matcha
`icefall-en-ljspeech`, the Coqui set, and more — as 16 000, and Supertonic
as 24 000; hosts that trusted it played them slow and pitch-dropped. See
issue #244.)

## Playing audio in an Apple app

For cloud and Sherpa-ONNX voices, use `synthToWav` to get a complete
PCM WAV file at the synthesized sample rate. Run the blocking synthesis
call off the main actor. Keep the player alive while audio plays.

```swift
import AVFoundation

let data = try await Task.detached { try client.synthToWav("Hello world") }.value
let player = try AVAudioPlayer(data: data)
player.play()
```

`synthToBytes` keeps the engine's original byte format. Cloud and Sherpa-ONNX
deliver raw PCM through that method.

## Raw SSML, errors, credentials and the setup schema (GH #68/#69/#73)

```swift
// Raw SSML (prosody wrapping bypassed; no-SSML engines get their
// model-matched dialect):
try client.speakSsml("<speak version=\"1.0\" xml:lang=\"en-US\">…</speak>")

// Structured errors: TtsError carries the stable code, the offending
// field key and a display-ready hint (messages secret-redacted).
do {
    _ = try client.synthToBytes("hello")
} catch let e as TtsError {
    e.code            // TtsErrorCode.networkError.rawValue
    e.fieldKey        // "subscriptionKey" for missing-config failures
    e.displayMessage  // safe hint
}
client.getLastErrorCode()    // TtsErrorCode after any failure
client.getLastErrorDetail()  // TtsErrorDetail?

// Tri-state credential check: static catalogs answer .unverified.
switch client.checkCredentials() {
case .verified: break
case .rejected: break
case .unverified: break
case .checkFailed(let detail): break   // e.g. MissingConfiguration + fieldKey
}

// Typed engine setup schema — render settings UIs without a provider
// switch (kinds: secret / filePath / directoryPath / url / choice /
// number / text; either/or groups; capabilities).
let setups = try TtsClient.engineSetups()
let azure = try TtsClient.engineSetup("azure")
```
