# Engines

28 engines across three families, one API. Engines are feature-gated —
`engine_list()` (and the setup schema) report exactly what the running
build contains.

## Capability matrix

| Engine | Type | Credentials | Streaming | Voice list | Word boundaries | Speech Markdown |
|--------|------|-------------|-----------|------------|-----------------|-----------------|
| System (speech-dispatcher) | Local | None | — (daemon plays) | — | Estimated | — |
| AVSpeech (macOS) | Local | None | — (system plays) | — | Estimated | — |
| SAPI (Windows) | Local | None | — (system plays) | — | Estimated (SAPI events) | — |
| Sherpa-ONNX | Local (1300+ models) | None | Sentence batches | Speakers | Estimated | — |
| Qwen3-TTS local | Local (qwen3-tts.cpp, GGML) | Model dir (+ lib via `QWEN3_TTS_LIB`) | After generation | 10 languages + any reference audio | Estimated | Stripped |
| OmniVoice local | Local (omnivoice.cpp, GGML, 646 languages) | Model + codec GGUFs (+ lib via `OMNIVOICE_LIB`) | After generation | Runtime language table | Estimated | Stripped |
| floravox | Local (piper/MMS/Matcha/Kokoro ONNX — ~1,100 languages) | Model dir | Streamed (per segment) | Filesystem scan | **Measured** (patched) / student / estimated | Native SSML |
| Pocket (Kyutai) | Local (phoneme ONNX bundle + donor wav) | Bundle dir | After synthesis (one buffer) | Reference wav | **Measured** (attention tap) | Native SSML + IPA |
| Phonon (Gradium) | Local (pure-Rust `ptts` runtime) | Checkpoint dir | **Native** (frame-by-frame, <20 ms TTFB) | Registered voices | Estimated (aligner-capable) | Stripped |
| Azure | Cloud | Key + Region | Real-time (WS) / streamed (REST) | API | **Real** (WS) | Platform-aware |
| Microsoft Edge (Read Aloud) | Cloud | **None** (free) | Real-time (WS) | API | **Real** (WS) | Platform-aware |
| Google Cloud | Cloud | API key | After response | API | **Real** (v1beta1 timepoints) | Platform-aware |
| Google Gemini (3.8 TTS) | Cloud | API key | After response | API | Estimated (scaled) | Platform-aware |
| Qwen (DashScope) | Cloud | API key (+ model/region) | Real-time (WS) | Static (14 voices) | **Real** (voice-dependent) | Stripped |
| OpenAI | Cloud | API key | Streamed | — (static catalog) | Estimated | Platform-aware |
| ElevenLabs | Cloud | API key (+ model/voice) | Streamed | API | Estimated | Model-matched dialect |
| Cartesia | Cloud | API key | Streamed | API | **Real** (alignment) | Platform-aware |
| Deepgram / PlayHT / Fish / Hume / Mistral / Murf / Resemble / Unreal / UpliftAI | Cloud | API key (+userId for PlayHT) | Streamed | varies | Estimated | Platform-aware |
| Amazon Polly | Cloud | Key + secret + region | Streamed | API | Estimated | Platform-aware |
| IBM Watson | Cloud | Key + region + instance | Chunked | — | Estimated | Platform-aware |
| Wit.ai / xAI / ModelsLab | Cloud | token / API key | Chunked | — | Estimated | Platform-aware |

SAPI voice ids are the stable token leaf (`TTS_MS_EN-GB_HAZEL_11.0`,
not the registry path); names come from the token's `Attributes`
subkey, and `gender`/language codes from its `Gender`/`Language`
attributes (hex LCIDs converted to BCP-47). Voice lists may include
`Local-*` tokens — local engines (omnivoice, qwen) that register SAPI
COM tokens — distinguishable by that prefix if consumers want to
filter them. Ids persisted before v1.13.3 (full registry paths) keep
resolving as legacy aliases.

**Streaming** means audio arrives through the `on_audio` callback as it
becomes available (REST bodies stream as bytes arrive; Azure/Edge/Qwen
deliver over WebSockets). Google and ElevenLabs `with-timestamps`
return one JSON document — an API limitation, not buffering.

Whether audio is handed over live depends on the engine, the request's
rate and pitch, and what the host registered. Hosts with a no-audio
watchdog ask the wrapper instead of hard-coding the rules:
`tts_engine_streams(ctx, rate, pitch)` returns 1 when the engine
delivers audio through `on_audio` during the request and 0 when it must
finish the whole utterance first — register `on_audio` (and any
boundary callback) before asking.

| Engine | 1 (live) when |
|---|---|
| Sherpa-ONNX | an audio callback is registered (rate is in the model, pitch is a per-sentence shift) |
| floravox, omnivoice-local | audio callback, pitch == 1.0 (a pitch request buffers and replays in step) |
| qwen3-local | audio callback, rate == 1.0, pitch == 1.0, and a plain or `icl:` voice (`emb:` and reference-file clones batch) |
| Phonon | audio callback, rate == 1.0, and either no boundary callback or the `streaming` credential |
| Cloud | audio callback, and the provider streams: Edge / Qwen (WebSocket), Azure (WebSocket with boundaries, streamed body otherwise), the body-streaming providers (OpenAI, Cartesia, …). Gemini and Google, and ElevenLabs when boundaries are requested, answer with one JSON document — 0 |
| espeak-ng | audio callback and no boundary callback (with one the utterance is buffered so events precede their PCM) |
| Pocket, Google Translate | never: the whole utterance, chunk, or response is produced before delivery |
| System, SAPI, AVSpeech | never: the OS voice plays the audio; `on_audio` is not invoked |

The request's text is not visible to the query, so qwen3-local SSML
with `<break>` (per-segment batch) is not reflected.

### Output rate (GH #244)

The rate of the PCM an engine delivers — what to size an output
converter from when playing `tts_synth_to_bytes` or the `on_audio`
callback — is `tts_get_sample_rate(ctx)`. The WAV `tts_synth_to_wav`
returns carries the same rate in its header, which is authoritative.

| Engine | `tts_get_sample_rate` |
|---|---|
| Sherpa-ONNX | the loaded model's rate once loaded; its registry value before that (0 with no model selected) |
| Phonon, Pocket, omnivoice-local, qwen3-local | 24 000 |
| espeak-ng | 22 050 |
| floravox, Cloud, Google Translate | 0: the rate is the voice's (picked per request) or the provider's, known only once audio arrives |
| System, SAPI, AVSpeech | 0: the OS voice plays the audio; `on_audio` is not invoked |

## Credential keys

Canonical keys per engine (also available at runtime via
`tts_get_engine_setups_json` with typed kinds, labels and defaults):

| Engine | Keys |
|---|---|
| openai / cartesia / deepgram / fishaudio / hume / mistral / murf / resemble / unrealspeech / upliftai / xai / modelslab | `apiKey` |
| elevenlabs | `apiKey`, `modelId`, `voiceId`, `language` |
| azure | `subscriptionKey`, `region` |
| edge | — |
| google | `apiKey` or `keyFilePath` (either) |
| gemini | `apiKey`, `modelId`, `voice`, `style` |
| qwen | `apiKey`, `modelId`, `region`, `instruction`, `languageHints`, `wsUrl`, `customizationUrl` |
| polly | `accessKeyId`, `secretAccessKey`, `region` |
| playht | `apiKey`, `userId` |
| watson | `apiKey`, `region`, `instanceId` |
| witai | `token` |
| sherpaonnx | `modelPath`, `modelId`, `numThreads`, `numSteps`, `provider`, `referenceAudio`, `referenceText`, `seed`, `rateMode`, `lexiconCompat`, `lexiconCachePath` |

`modelPath` is the models **root** directory, not the model's own
folder: the engine appends the model id itself (`<modelPath>/<modelId>`
for sherpa — e.g. `modelPath: C:\models` with `modelId:
piper-en_US-john-medium` resolves `C:\models\piper-en_US-john-medium`).
Omit `modelPath` to use the default install dir
(`~/.rust-tts-wrapper/sherpaonnx`, relocatable via `TTS_MODELS_DIR`).
| qwen3-local | `modelsDir` (required), `threads`, `temperature`, `topK`, `maxTokens`, `p2gModel`, `p2gLang` (opt-in, `ssml-phoneme` feature) |
| omnivoice-local | `modelPath`, `codecPath` (required GGUFs), `numSteps`, `seed`, `instruct`, `device`, `language`, `wordAligner` (opt-in, `word-align` feature), `p2gModel`, `p2gLang` (opt-in, `ssml-phoneme` feature) |
| phonon | `modelPath` (required checkpoint folder), `voice`, `language`, `quant`, `temperature`, `seed`, `voiceFile`, `streaming`, `wordAligner`, `p2gModel`, `p2gLang` (wordAligner/p2gModel/p2gLang are opt-in, like omnivoice; `streaming` switches to live audio delivery with boundaries after the audio — see the Phonon section) |
| floravox | `modelsDir`, `modelId`, `misaki`, `chars`, `speaker` |
| pocket | `bundleDir`, `reference` |

## Local engine guides

### Local playback architecture (#139)

The sherpa engine's local-play path (callers without an audio
callback — plain `tts_speak`):

- **Windows**: in-process WASAPI (#120) — no subprocess, no temp file
- **Linux with the `speaker` feature**: in-process cpal (ALSA;
  PipeWire through the ALSA plugin) — ONE persistent output stream
  kept warm across utterances, samples resampled mono→device
  rate/channels up front, `stop()` clears the queue from the audio
  callback (playback stops within one buffer). Enable with
  `--features sherpaonnx,speaker` (needs `libasound2-dev` at build
  time; opt-in so the default sherpaonnx build stays header-free)
- **otherwise**: the subprocess fallback (`aplay`/`afplay`/
  powershell SoundPlayer) — with #139's hardening: unique temp names
  (overlapping utterances cannot clobber each other), delete-on-drop
  (spoken audio never outlives the utterance on disk), and `stop()`
  kills the player (the wait loop polls cancellation instead of
  blocking)
- **macOS**: `afplay` stays as the best-effort `tts_speak` fallback;
  the supported route is the same as iOS (Dasher-Apple review):
  `tts_synth_to_bytes` + `AVAudioPlayer` — route changes (hearing
  aids, headphones), interruptions and session management come free
  with AVFoundation
- **iOS / Android**: no subprocess player exists and the WAV write is
  skipped entirely (no pointless disk exposure) — the supported route
  is `tts_synth_to_bytes` + your own player (Dasher-Apple's pattern).
  Frontends that own a player on ANY platform can use
  `tts_set_on_audio` — the engine then streams chunks instead of
  playing locally.

### User pronunciation overrides (every engine)

A per-user plain-text file teaches the wrapper how words should sound
(`botox = bow tocks` or `botox = /ˈboʊ.tɑːks/`), applied before
synthesis on every engine; boundary events are remapped to the typed
text. Default `~/.rust-tts-wrapper/pronunciations.txt`, override via
`tts_set_pronunciations_file` or `RUST_TTS_PRONUNCIATIONS`; edits
apply on the next utterance. Full format and per-engine behavior:
[pronunciations.md](pronunciations.md) (#125).

### qwen (cloud, Alibaba Model Studio)

The WS `tts_v2` protocol is shared by **three model families** — all
work through this one engine, selected by the `modelId` credential
(verified live, #149):

| `modelId` | Notes |
|---|---|
| `qwen-audio-3.0-tts-flash` (default) | the shipped default |
| `qwen-audio-3.1-tts-plus` / `qwen-audio-3.1-tts-flash` | 3.1 families; voice ids carry `_v3.1` |
| `cosyvoice-v3-flash` / `cosyvoice-v3-plus` | CosyVoice v3 (voice ids `_v3` or bare `long*`) |

`cosyvoice-v2` is not served on the international endpoint ("Model
not exist"). Voice ids are **strictly model-scoped** (a mismatch fails
the task with InvalidParameter) — but with no `modelId` credential the
engine **infers the model from the voice id** (`_v3.1` suffix, the
`qwen-audio-3.1-tts-flash-*` prefix, or the two 3.0-plus-only flagship
names), so any non-CosyVoice voice from `get_voices()` just works.
CosyVoice voices require an explicit `modelId` (their names overlap
the Qwen-Audio families). The premium-Chinese list is a curated
subset of the doc's table (all entries work; see the voice-list doc
for the full set).

The voice list includes the 3.1 **minority-language system voices**
(Bulgarian, Croatian, Ukrainian, Vietnamese, Burmese, Tamil, Sinhala,
Swahili, … — ~65 languages our offline engines cannot cover): ids like
`qwen-audio-3.1-tts-flash-zora_bg`. For the 3.1 multilingual voices,
`languageHints` (comma-separated codes: `zh-sh` for Shanghainese, `fr`
for French, …) steers dialect/minor-language pronunciation — the
service honours only the **first** code, so pass one.

`stop()` cancels an in-flight synthesis with the protocol's documented
`finish-task` + `directive=cancel` — the audio already delivered
stands. Emotion/paralinguistic tags (`[laughing]`, `[excited]` for the
Qwen-Audio families) ride the text verbatim.

### qwen3-local

[qwen3-tts.cpp](https://github.com/predict-woo/qwen3-tts.cpp) (MIT;
models Apache-2.0), the only local engine with **zero-shot voice
cloning**. The C++ library is not vendored:

```bash
scripts/build-qwen3-local.sh                 # clones + builds GGML into ~/spikes
cd ~/spikes/qwen3-tts.cpp && python scripts/setup_pipeline_models.py
QWEN3_TTS_LIB=~/spikes/qwen3-tts.cpp cargo build --features qwen3-local
```

Pass a reference WAV path as the voice for zero-shot cloning, a
language id (`en`, `fr`, … — 10 locales), `"default"`, an
`emb:<base64>` speaker-embedding handle from the local cloner, or —
the 2026-11 library upgrade — `icl:<wav-path>|<transcript>` for
**in-context cloning**: the reference's accent and prosody are
preserved, not just timbre (the cloner emits these handles
automatically when the identity's clips carry transcripts; the
reference persists under `~/.cache/rust-tts-wrapper/qwen3-icl/`; the
path must not contain `|` — the transcript may).

With an audio callback attached, plain and ICL synthesis **stream**:
audio chunks arrive while the model still generates (first chunk
after ~2 s of generated audio on accelerated hardware; in ICL the
reference is decode warmup — it delays the first chunk and is never
delivered), and `stop()` cancels mid-utterance — the generation loop
halts at the next chunk boundary. `emb:` handles have no streaming
route upstream and fall back to batch delivery. SSML with `<break>`
segments synthesizes per-segment batch (no streaming). `rate` and
`pitch` have no model control: both are applied as WSOLA
post-processing on a batch route (rate a pitch-preserving stretch,
pitch a duration-preserving shift), so a request for either switches
streaming to batch and the word estimates are scaled onto the
delivered length. `volume` is a linear PCM gain.

PCM16 mono 24 kHz; CPU synthesis is batch-grade (~0.1× realtime on 6
cores — use Metal/CUDA/CoreML builds for speed: the upstream
benchmark is 3.2× faster than the PyTorch reference, first chunk in
~2 s); calls are serialized (upstream is not concurrent-safe). A
dev-stub for offline development lives in
[`scripts/dev-stubs/`](../scripts/dev-stubs/).

### omnivoice-local

[omnivoice.cpp](https://github.com/ServeurpersoCom/omnivoice.cpp)
(GGML, GGUF models) — 646 languages, offline, voice-design `instruct`
strings (`"female, child, british accent"`). Build with
`-DOMNIVOICE_SHARED=ON` and point `OMNIVOICE_LIB` at the repo.

The advertised voice list is enumerated from the **runtime's own
language table** (GH #64) — advertised == accepted by construction. A
language the runtime rejects (e.g. a name outside its table) falls
back to auto-detection with a warning instead of failing the
utterance. `en-GB`-style input maps to base `en` with the region
expressed as an accent instruct; `ar` maps to `arb` (standard Arabic).

Cloning: the reference WAV is codec-encoded **once** at
`set_reference` time; the RVQ codes are cached and reused for every
synthesis (the *codes* are bit-identical to the raw-samples path, but
the per-call codec encode is skipped). One audible trade: the codes
path carries no reference loudness, so cloned output is
peak-normalized (about 10 dB louder for a quiet reference) — trim with
the `volume` credential if needed; the runtime's own voice registry
makes the same trade. `device` selects the GGML backend
(`"CUDA0"`, `"Vulkan0"`, `"MTL0"`, `"CPU"`); omit it for the
runtime's best-available default. `numSteps` trades MaskGIT quality
for speed: 16 is ~2× faster than the default 32 and passed a
listening A/B (same text/seed/reference) — recommended for CPU-only
deployments; 32 stays the default where quality edges out latency.

Streaming: with an `on_audio` callback, chunks are converted and
delivered as the runtime emits them. Short text (duration prior
below ~30 s) keeps the tight duration estimate and arrives in a
final end-burst of post-processing segments (single-shot
generation — no progressivity for short utterances, by design);
longer text switches to the runtime's chunked long-form pipeline
(progressive chunks, cross-fade, consistent speaker — first audio
partway through synthesis, at a ~40% CPU premium over single-shot).
`stop()` mid-stream truncates the utterance — the delivered audio
stands and `speak` returns `Ok`.

`rate` is coupled into the duration prior (rate 2.0 ≈ half-length
output; a coarse control — the model decides how to fill the target).
`pitch` has no pipeline control and is applied as a duration-preserving
WSOLA shift after generation: a pitch request collects the stream (so
nothing is heard until generation completes) and then replays audio and
boundaries in step (audio up to each word, then the word) — no
progressivity, but events stay aligned with the audio; a `stop()` during
the replay ends it at the next piece.

### Word alignment for boundaries (`word-align` feature, #109)

Estimate-only local engines (`omnivoice-local`, `qwen3-local`) can
fire **real** word boundaries measured from the synthesized audio:
add the `word-align` feature and a `wordAligner` credential naming
the MMS CTC aligner ONNX (see `scripts/aligner/README.md` for the
conversion recipe; the MMS weights are **CC-BY-NC 4.0** — an optional
artifact, nothing embeds it, commercial builds simply keep the
estimated-boundary path). The middleware applies the hybrid rule:
engine-native timings win when present; otherwise the audio is
CTC-aligned against the spoken text and `estimated=false` boundaries
fire; alignment failure falls back to the estimates. Latin-script
languages only in this version (uroman for non-Latin scripts is a
follow-up). Note: the middleware accumulates the synthesized audio
(~112 KB/s) when a boundary sink is attached — bounded by the
utterance length.


### Phoneme respelling (`ssml-phoneme` feature, #109)

Plain-text-only engines (`omnivoice-local`, `qwen3-local`) can accept
SSML `<phoneme ph="…">` tags: the ByT5 P2G model respells the IPA as
a word in the engine's language's orthography, and the engine
receives plain text it pronounces correctly. Add the `ssml-phoneme`
feature and a `p2gModel` credential naming a directory containing
`encoder_model.onnx` + `decoder_model.onnx` (the int8 pair from
[willwade/byt5-p2g-multilingual-tiny](https://huggingface.co/willwade/byt5-p2g-multilingual-tiny)
— 19 MB, 264 languages, Apache-2.0 data/CC-BY-SA). The `p2gLang`
credential overrides the language tag (defaults to the engine's first
voice's language). Respelling is inherently lossy — homophones exist
— and shipped as a best-effort tier; the model card's held-out
measurements are the quality record.

### phonon (Gradium Phonon TTS)

[Phonon](https://github.com/gradium-ai/xn-ptts) (`ptts` crate, pure Rust
on the xn runtime) is the lightest engine we ship: 31m/40m parameters,
q8 weights 65–75 MB, ~95 MB on an iPhone, 20–40× realtime on Apple
silicon and 2.3× on a Raspberry Pi 5, with native frame-by-frame
streaming (sub-20 ms time to first audio). It descends from Kyutai's
Pocket TTS, like our `pocket` engine. Enable with `--features phonon`.

`modelPath` is a checkpoint folder (`config.json`, `tokenizer.json`,
`model.q8.gguf` or `model.safetensors`, `voices/`). `quant` picks the
weights (`f32`, `q8`, …; empty = auto: the q8 GGUF when present).
`language` selects text normalization (`en fr de es pt ar hi ko pl sv
fi no it nl ja`, or `none`; default `en`), `voice` a registered voice,
and `temperature`/`seed` the sampling.

**Voice import vs voice cloning**: `voiceFile` *imports* an existing
voice (a `.safetensors` from the Phonon voice catalog or Gradium
Studio), registered under its file stem. It is not cloning: the
released checkpoints ship no speaker encoder, so a voice cannot be
made from a recording, and the engine is not registered in the
cloning factory. Design or clone a voice in Gradium Studio, then
import the file here. Build consumers with
`--release` for synthesis (debug builds are ~10× slower).

Supported: plain text, streaming audio, voices, per-call language,
temperature/seed, volume as PCM gain, rate as a pitch-preserving
WSOLA stretch. **Not** supported (the model has no API): SSML
(stripped/expanded like omnivoice), word events (estimated from the
delivered audio; the `word-align` middleware can make them real),
marks, pitch, pause/resume.

**Delivery mode** (#213): with a boundary callback registered, the
default is in-step buffered delivery (audio + estimated boundaries
handed over together at completion — correct placement for hosts
that queue events with the audio, e.g. SAPI 5). The `streaming`
credential (`"true"`/`"1"`) switches to live chunk delivery with
boundaries emitted after the audio — choose it when the host kills
requests that produce no audio promptly (macOS speech does after
10 s), accepting post-hoc boundary timing. A `rate` other than 1.0
always takes the buffered path (the stretch needs the whole
utterance; boundaries are scaled to the stretched length), so rate
and live delivery are mutually exclusive on this engine.

**Mobile (#238)**: see the mobile notes under "Mobile engines (#238)"
below.
Phonon builds for iOS device targets without any extra compiler flag:
xn-gemm's f16 kernels are gated with `#[target_feature(enable =
"neon,fp16")]` and dispatch at run time through
`is_aarch64_feature_detected!("fp16")`, falling back to its plain NEON
kernel on devices without FP16 arithmetic (e.g. A9/A9X iPads that run
iPadOS 16). Android does not ship Phonon yet because that target is not
validated.

**Licensing** (optional engine, user-supplied model): the code is
MIT OR Apache-2.0; the English Phonon 31m model is Apache-2.0, but
**Phonon 40m (the 15-language models) is CC-BY-NC 4.0
(non-commercial)** and voices carry their own terms. If you
redistribute a build that bundles a 40m model, you are distributing
CC-BY-NC material: credit Gradium, link the licence, say what you
changed. Commercial products should ship the 31m English model or
obtain their own licence.

### Mobile engines (#238)

What the published mobile artifacts carry now:

| Artifact | Features | Offline voices |
|---|---|---|
| XCFramework (iOS device + simulator, macOS) | `cloud,sherpaonnx,sherpa-g2p,cloning,espeak-ng,phonon` | Sherpa-ONNX, eSpeak NG, Phonon |
| `scripts/build-ios-sherpa.sh` static libraries | same (override with `RUST_TTS_IOS_FEATURES`) | same |
| iOS release static libraries, `librust_tts_wrapper-cloud-<target>.a` (`aarch64-apple-ios`, `aarch64-apple-ios-sim`) | `cloud,cloning,espeak-ng` | eSpeak NG |
| Android `.so`, `librust_tts_wrapper-cloud-<abi>-linux-android.so` | `cloud,cloning,espeak-ng` | eSpeak NG |
| Android `.so`, `librust_tts_wrapper-cloud-sherpa-<abi>-linux-android.so` | `cloud,cloning,sherpaonnx,sherpa-g2p,espeak-ng` | Sherpa-ONNX (shared libs in `engine-libs-android-<abi>.tar.gz`), eSpeak NG |

Notes:

- **Phonon on iOS devices** needs no extra build flag: xn-gemm's f16
  kernels carry `#[target_feature(enable = "neon,fp16")]` and select
  themselves at run time with `is_aarch64_feature_detected!("fp16")`,
  using the plain NEON fallback on hardware without FP16 arithmetic
  (A9/A9X iPads still on iPadOS 16). The Apple builds target iOS 16 to
  match `Package.swift`'s `.iOS(.v16)` floor. **Phonon on Android** is
  not shipped: that target has not been validated yet.
- **eSpeak NG on mobile**: pass `dataPath` to a bundled data directory, or
  call `tts_provision_espeak_data()`. Provisioning caches under
  `Library/Caches/voicegarden-lexicons` on iOS (the same root sherpa
  bundles use); on Android set `VOICEGARDEN_LEXICON_DIR` to a writable
  app directory first.
- **Sherpa-onnx on Android** links the prebuilt shared libraries from
  the pinned `sherpa-onnx-v2.0.1-android.tar.bz2` archive
  (`libsherpa-onnx-c-api.so` and `libonnxruntime.so`). They travel as
  `engine-libs-android-<abi>.tar.gz`; an app must add them, or the files
  from the same archive, to its `jniLibs/<abi>/` next to the wrapper
  `.so`. `<abi>` in the asset names is the Rust ABI: `aarch64` =
  `arm64-v8a`, `armv7` = `armeabi-v7a`, `x86_64` = `x86_64`, `i686` =
  `x86`. Models install through `tts_model_install` or a path the app
  can read.
- Everything else is the same as on desktop: no network is needed once
  the models and data are in place.

### Combining offline engines in one process (#181)

Qwen3-local and OmniVoice-local each link their own GGML. With the
usual shared GGML builds, the two `libggml` sets share symbol names
and one engine's calls bind to the other's implementation: model
loading fails (`tensor name ... is too long`) or synthesis crashes.
Either engine alone works.

Build the engine libraries with **static GGML and hidden archive
symbols** to keep them isolated (verified with both engines
synthesizing in one process):

```sh
cmake -B build-static -DCMAKE_BUILD_TYPE=Release \
    -DOMNIVOICE_SHARED=ON -DGGML_SHARED=OFF -DBUILD_SHARED_LIBS=OFF \
    -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
    -DCMAKE_SHARED_LINKER_FLAGS="-Wl,--exclude-libs,ALL -Wl,-Bsymbolic"
cmake --build build-static
```

`--exclude-libs,ALL` hides the symbols pulled from the static GGML
archives; `-Bsymbolic` binds the library's internal references
locally. `tests/dual_offline_engines.rs` is the env-gated
reproduction.

**Prebuilt Linux distribution (#187).** The release publishes a
feature-labelled Linux x86-64 wrapper that enables both offline
engines (plus Phonon): `librust_tts_wrapper-system-cloud-cloning-qwen3-omnivoice-phonon-x86_64-linux.so`,
alongside the small `system-cloud` artifact. To use it from Python or
Node:

- the wrapper `.so` (from the release) is the library you load
  (`RUST_TTS_WRAPPER_LIB` for Python, `TTS_WRAPPER_LIB` for Node);
- the matching engine libraries from `engine-libs-linux-x86_64.tar.gz`
  (`libqwen3tts.so*`, Qwen3's `libggml*` stack, and `libomnivoice.so*`
  which now embeds its own GGML) must be beside it or on
  `LD_LIBRARY_PATH`;
- models: install them with the model API (`tts_model_install`) or
  point `modelsDir` / `modelPath` at your own files.

### Engines from other crates (`registry`)

An engine that lives outside this crate — because it should not be a
dependency of the wrapper, or to keep a licence boundary — registers
itself at link time instead of getting a `match` arm here. The crate
implements `TtsEngine` and (for downloadable voices) `ModelSource`,
then submits one `registry::EngineRegistration` through the wrapper's
re-exported `inventory` crate:

```rust,ignore
use rust_tts_wrapper::registry::{EngineRegistration, EngineSchema, SchemaField};

rust_tts_wrapper::inventory::submit! {
    EngineRegistration {
        id: "my-engine",
        name: "My engine",
        needs_credentials: false,
        credential_keys_json: r#"["modelPath"]"#,
        schema: EngineSchema::new(true, false, true, true, false, true, false, true)
            .fields(&[SchemaField::directory("modelPath", "Model folder")]),
        model_source: Some(&MY_SOURCE),
        create: my_create, // fn(&str) -> Result<Arc<dyn TtsEngine>, EngineSetupError>
    }
}
```

The engine crate does not need its own `inventory` dependency, but it
must actually be linked into the final binary. Cargo does not link a
dependency that is never referenced, so add `use my_engine as _;` (or
call into it) in the crate whose binary should include the engine.

Once linked, a registered engine appears in `engine_list()` and
`engine_setup_schemas()` (flags, notes and setup fields become its
`EngineCapabilityInfo`), `create_engine(id, json)` builds it, and
`local_models::sources()` lists its `ModelSource` — all four surfaces
read the same value. The wrapper's own test binaries do not link
downstream crates, so an external engine's schema and reachability
belong in its own tests; this repository's `tests/registry_seam.rs`
exercises the seam end-to-end with a fake engine and source.

IDs owned by the wrapper are reserved: built-in engines (`system`,
`sapi`, `avsynth`, `googletrans`, `espeak-ng`, `sherpaonnx`,
`qwen3-local`, `omnivoice-local`, `phonon`, `floravox`, `pocket`) and
the cloud providers (`openai`, `elevenlabs`, `azure`, `edge`, `google`,
`gemini`, `qwen`, `polly`, `cartesia`, `deepgram`, `playht`,
`fishaudio`, `hume`, `mistral`, `murf`, `resemble`, `unrealspeech`,
`upliftai`, `watson`, `witai`, `xai`, `modelslab`; see
`registry::is_reserved_id`). A registration using a reserved id is
ignored by every surface, so it cannot shadow or duplicate a wrapper
engine. Use a unique external id; if two external registrations share
one, `registry::all()` keeps a single registration.

Downstream `ModelSource` implementations reuse the public install
machinery in `local_models::install` (`fetch_or_reuse`,
`preflight_disk`, `with_install_lock`, `atomic_swap`,
`InstallManifest`, `UreqFetcher`) — available with the `installer`
feature, enabled by the model-installing engines (`sherpaonnx`,
`floravox`, `omnivoice-local`, `phonon`, `qwen3-local`) and by
`espeak-ng` — and `espeak_data::resolve_data_dir` for the eSpeak NG
data directory, which requires the `espeak-ng` feature on Linux, macOS,
Windows, iOS or Android. The engine's own docs carry its licence notes;
the wrapper ships none of its code or data.

**Number expansion for character-reading engines** (feature
`number-normalizers`). The per-language normalizers behind the sherpa
G2P path — digits → words in 35+ languages (`"42"` → `"zweiundvierzig"`,
`"quarante-deux"`, …) — compile on their own, without the bundle loader,
the FST crate or any data download. An engine whose front end would
articulate raw digits one by one (an MMS character vocabulary, say) calls
`number_norm::normalize_digits_in_text(text, lang)` before its own text
pipeline; a `<say-as interpret-as="cardinal">` on a non-English voice
expands the same way instead of through the English-only table above.
Unhandled numerics come back through a drop count, never expanded in the
wrong language; a language without rules gets the identity.

### floravox

[floravox](https://github.com/AACTools/floravox) (Apache-2.0 OR MIT,
pure Rust) — piper VITS / MMS / Matcha / Kokoro ONNX voices:

| Family | Files on disk | Languages |
|---|---|---|
| piper VITS | `X.onnx` + `X.onnx.json` | ~30 per voice |
| MMS VITS | `X.onnx` + `tokens.txt` | ~1,100 (one per voice) |
| Matcha | acoustic + vocoder | per voice |
| Kokoro | `model.onnx` + `voices.bin` | en + zh (multi-speaker) |

Word-timing tiers, honestly flagged: **measured** (duration-patched
voices), **student** (sidecar model, ~340 languages), **proportional**
(150-wpm). Native SSML: `<break>`/`<prosody>`/`<mark>`/`<phoneme>`/`<sub>`
— `rate` wraps the input in `<prosody rate>`; a `pitch` request has no
native control and is applied as a duration-preserving WSOLA post-shift.
The trade: nothing is heard until synthesis completes (time-to-first-audio
is the whole utterance), then the shifted audio is replayed in step with
the held-back word/mark events (audio up to each event, then the event).
Timings stay within ~30 ms of their original positions — a constant
offset, not one that grows over a long utterance. A `stop()` during the
replay ends it at the next piece.
Non-English phoneme voices need `--features floravox-lexicons` (lexicon
+ Phonetisaurus chain; `lang` credential auto-fetches bundles). ByT5
neural G2P is opt-in via `byt5Encoder`/`byt5Decoder`.

### pocket (Kyutai)

`pocket-timing` feature: clone a voice from any donor wav and speak
**IPA phonemes** with attention-measured word boundaries. Two bundle
layouts auto-detect (Sherpa 6L, phoneme 24L —
[`willwade/pocket-tts-en-phonemes-24l`](https://huggingface.co/willwade/pocket-tts-en-phonemes-24l)).

Phoneme input marks word groups with `|`:
`"w ˈɛ ɹ| ɪ z| ð ə| b æ θ ɹ u m"` → "Where is the bathroom".

Honest caveats: zero-shot cloning is timbre-approximate (validate for
intelligibility); a ~600-step fine-tune (~$0.50 GPU) embeds a personal
voice in the weights; English (en-US inventory) for now.

### Sherpa-ONNX models

`rate` is the model's native `speed` by default (generation-time, so
word estimates scale with it). Native speed does not make duration
follow `1/rate`, and by how much differs per model (#235: on
piper-en_US-amy-low, 2× speed leaves audio +28 % longer than
proportional, 0.5× leaves it 20 % short; icefall and kokoro are close to
proportional already). Measured response: `D(rate) ≈ D(1)·(a/rate +
1 − a)`, where the scaling fraction `a` is a property of the model
(≈0.62 amy, ≈0.77 alan, ≈0.59 coqui, ≈1.0 icefall) and fits to 1–5 %.

`rateMode: "proportional"` (opt-in) makes delivered duration track
`1/rate`:

- **Calibration.** The wrapper measures the model's scaling fraction
  with a fixed one-sentence phrase — a pair of sub-second syntheses per
  point — three points at speeds 0.5 / 1.5 / 2.5 the first time a model
  is used, and later only for an informative requested speed far from
  every measured one; each speed is tried at most twice per engine
  instance for a *failed* measurement (an interrupted one is not
  counted). The request text is never used for calibration, so first
  audio is not delayed by the utterance's length. A point is recorded
  only when both halves ran to completion for the request, carry
  signal (≥ 3 000 samples, peak ≥ 512), and pass a
  range/monotonicity/informativeness check; a calibration whose points
  do not fit the model (relative rms > 0.15) is neither adopted nor
  persisted. A `stop()` during calibration stops the request —
  cancellation is tracked per request generation, so a queued later
  request can neither un-stop it nor be silenced by its stale flag.
  Points persist in `~/.rust-tts-wrapper/sherpa-rate-scaling/<model>.json`,
  written under a lock and merged with the file.
- **The request.** The engine receives the speed the model needs for
  the target, `a / (1/rate − 1 + a)`, kept within 0.3–2.5 (the measured
  speeds stop at 2.5–3), and a residual pitch-preserving WSOLA stretch
  `1 / (g·rate)` — `g = a/speed + 1 − a` is the predicted duration at
  the planned speed relative to `D(1)` — lands the duration on
  `D(1)/rate`. Without a usable calibration the stretch alone does it
  (no assumption about the model). Within ±15 % of rate 1.0 the stretch
  alone is used and no model state is consulted. The stretch runs per
  sentence batch, so streaming is preserved, and its result is fitted
  to exactly `native × factor` samples when the overrun is a pause (the
  usual end of a sentence batch), so word times do not drift.
- **Limits.** Calibration is per model, not per speaker id. Past the
  0.3–2.5 speed and 0.25–4 stretch rails, a stretch within 2 % of
  unity (skipped), or a batch that ends in speech (never trimmed to
  make its length), the target is not reached to the sample. Word times
  keep the usual convention (divide the reported times by `rate`).

Measured on piper-en_US-amy-low from a cold sidecar: within a few
percent of proportional across rates 0.5–4 (repeated runs −4…+3 %;
single runs up to ±7 %), against native `+17…+21 %` at 1.5×, `+34 %` at
2×, `+72 %` at 3×, `+122 %` at 4×, `−18 %` at 0.5×. Icefall (already
proportional natively) stays at 0.50–0.52 at 2×.

`pitch` is applied per sentence batch as a duration-preserving WSOLA
shift (`engine::pitch_shift`: resample, then stretch back by the same
factor) — no longer the plain resampling of earlier releases, which
changed the duration and desynchronised boundaries.

For iOS 16 and later, build the static library with
`scripts/build-ios-sherpa.sh aarch64-apple-ios` for a device or
`scripts/build-ios-sherpa.sh aarch64-apple-ios-sim` for an Apple Silicon
simulator. Use `x86_64-apple-ios` for an Intel simulator. Install the
corresponding target with `rustup target add` first. The script bundles the
pinned Sherpa-ONNX and ONNX Runtime libraries. Link the resulting
`target/<target>/release/librust_tts_wrapper.a` with C++ and the
`Accelerate`, `CoreFoundation`, `CoreML`, and `Foundation` frameworks.
Set `modelPath` to a directory the app can read. Place each extracted
model in a subdirectory named after its registry ID.

1300+ models from the
[sherpa-onnx-models](https://crates.io/crates/sherpa-onnx-models)
registry crate (canonical:
[AACTools/sherpa-onnx-tts-models](https://github.com/AACTools/sherpa-onnx-tts-models)).
Models load from `~/.rust-tts-wrapper/sherpaonnx/`; refresh the
registry with `cargo update -p sherpa-onnx-models`.

#### Installed layout and licences (#159)

The registry's `license` field describes the **model weights**. The
upstream piper / coqui / mimic3 / melo and kokoro archives bundle more
than weights: every one of them ships `espeak-ng-data/` (about 17 MB in
the kokoro archives), which is [eSpeak-ng](https://github.com/espeak-ng/espeak-ng)'s
GPL-3.0 phoneme data — not covered by the model's license, and shipped
with no notice of its own. Sherpa-ONNX 2.x removed the runtime
phonemizer and never reads the directory.

`tts_model_install` therefore **drops `espeak-ng-data/` at install
time**. An installed model directory contains exactly the licensed
model files (`model[.int8].onnx`, `voices.bin`, `tokens.txt`, any
`dict/` / `lexicon-*.txt`, the archive's `LICENSE`, the generated
`lexicon.txt`, and the `.installed` manifest), so a directory installed
through the wrapper can be redistributed under the model's own license.
The manifest's `files` list describes the pruned layout. This is a
change from earlier releases only in what is *absent* — no engine code
path read the directory. A staging retained from an earlier failed
install is pruned on retry. Users who place models themselves
(`modelPath`, adoption) keep whatever their archive contained.

The registry marks archives that bundle the directory with
`espeak_data: "espeak-ng-data"`; see the registry's README section
*"Archive contents vs. license"* for the provenance findings on
`kokoro-int8-en-v0_19` and a verified strip-and-repack recipe.

### Non-English Piper via VoiceGarden G2P (`sherpa-g2p` feature, #82)

Non-English piper voices under sherpa-onnx 2.x have no phonetic
front-end (espeak left the runtime). With the `sherpa-g2p` cargo
feature, the wrapper phonemizes them itself — dictionary + Phonetisaurus
OOV fallback from a [voicegarden-lexicons](https://github.com/AACTools/voicegarden-lexicons)
bundle, handed to sherpa as phoneme codepoints. Out-of-vocabulary
words and numbers are **spoken**, not dropped (the built-in lexicon
front-end drops them).

- The validated G2P fleet covers **42 locales** (#92 campaign, waves
  1-3): de en fr es pt it ru ca cs da nl pl sk sl sv + af cy eu hu is
  ka kk ko lb lv ml ne no sq sr uk + fa ar hi tr fi el ro id ur bn sw
  (wave 3: the fa/sw bundles ride the base manifest, the rest the
  expanded one). Single-language voices in those
  locales resolve a validated
  [voicegarden-lexicons](https://github.com/AACTools/voicegarden-lexicons)
  bundle (the German default is the expanded `deu` bundle; Icelandic
  routes to the expanded `isl` bundle, Norwegian to `nob`), fetched
  and sha-verified automatically on first use and cached under
  `~/.voicegarden/lexicons` on desktop platforms, `Library/Caches/voicegarden-lexicons`
  on iOS (the data-container root rejects the dot-directory on hardware, #138)
  — pre-seed it for fully-offline first use; the cache root honors
  `VOICEGARDEN_LEXICON_DIR` everywhere. Numbers, decimals, and digit runs are
  normalized per language (`sherpa_g2p::normalizer_for`), including
  closed compounds where the language writes them closed (hu, ml, ne,
  fi), conjunction-linked tens (is/sr/sq/ar/sw), vigesimal systems
  (eu, ka), the Korean 만 grouping, the Nepali/Hindi/Urdu/Bengali
  लाख tier with lexicalized 20-99 compounds, and the Swahili
  multiplier-after-noun order (mia mbili, elfu moja). The coqui
  voices for et/ga/lt/mt/bg are probe-confirmed grapheme voices —
  character-token vocabularies that read text natively on
  sherpa-onnx 2.x (synthesis-verified; the catalogue reports them
  `ready` outright, sherpa_catalog's grapheme carve-out). Their
  piper/mimic3 siblings in the same locales (piper-lt-*, mimic3-gu)
  are phoneme-class on token inspection — bundles published, rows
  pending per-voice probes; hr is excluded on token shape (its
  voice's multi-char vocabulary symbols cannot be addressed by a
  lexicon). (The registry audit rowed ku + tn, and vi after its
  voices synthesized end-to-end with the bundle — validated flags
  still false pending bake-off.)
- **Region-aware variant routing** (#100): a voice's registry country
  picks the phoneme variant it actually speaks — es_MX/es_AR →
  `spa-LatAm` (not Castilian), pt_PT → `por-PT` (not Brazilian),
  en_GB → `en-GB` (not eng-US). Voices without a matching variant row
  fall back to the locale-wide default. Note: a `lexiconCompat`
  artifact generated before this routing landed keeps the old
  variant's phonemes until deleted (the wrapper's own front-end
  reroutes immediately); delete `lexicon.txt` beside the model to
  regenerate it.
- `sherpa_lang::g2p_enabled_for(&model)` tells download surfaces which
  models are enabled (validated bundle row).
- `lexiconCompat: true` additionally writes a converted `lexicon.txt`
  beside the model (or under `lexiconCachePath` when the model dir is
  read-only) — an interop artifact for bare sherpa consumers; the
  wrapper's own front-end does not need it.
- Apple builds: add the feature to `scripts/apple/build-xcframework.sh`
  and `scripts/build-ios-sherpa.sh` (already done there).

## Cloud engine notes

- **Azure**: SSML XML bodies with prosody; real WS timings; viseme
  events.
- **ElevenLabs**: parses no SSML — SpeechMarkdown renders as model-
  matched dialect (audio tags on v3+ models, `<break>` markup on
  pre-v3; `rate` maps to `voice_settings.speed`).
- **Edge**: unauthenticated Read Aloud endpoint — free, no credentials.
- **Voice cloning** across cloud engines (Google ICV, Azure Personal
  Voice, Qwen, ElevenLabs) is covered in
  [voice-cloning.md](voice-cloning.md).

### Native eSpeak NG (optional build)

Enable `--features espeak-ng` on Linux, macOS, Windows, iOS or Android
to link `espeak-ng-rs` directly (the crate is pure Rust and builds for
aarch64-apple-ios, the iOS simulator and the Android ABIs — #238; wasm is
excluded, it has no filesystem for the data directory). The feature is
off by default in Cargo, but the standard release artifacts include it on
desktop targets (the shared libraries, the NuGet package, and the
XCFramework — all slices), in the Android `.so` files, and in the
`build-ios-sherpa.sh` static libraries. Since 0.4.0 the `espeak-ng-rs` library
itself is MIT OR Apache-2.0; the eSpeak NG voice data remains
GPL-3.0-or-later and is loaded separately at runtime (not embedded by
this feature), so its terms apply to distributions that ship the data.
See the [optional engine license notes](third-party-licenses.md) before
distributing a wrapper library or downstream application built with this
feature.

Create the `espeak-ng` engine with `{"dataPath":"/path/to/espeak-ng-data"}`.
If omitted, resolution is: `ESPEAK_DATA_PATH` environment variable,
then wrapper-provisioned base data (below), then the library's own data
directory search (exe/cwd-relative, per-user dir, system install).
Voice IDs are relative voice-file paths. Gender is unknown when
the voice data does not specify it.

On **iOS and Android** the voice data is not bundled with the app by the
wrapper (it is GPL-3.0-or-later; ship it as a separate asset). Either add
`espeak-ng-data` to the app bundle and pass `dataPath`, or call
`tts_provision_espeak_data()` to download it into the cache root. That
root is `Library/Caches/voicegarden-lexicons` on iOS (shared with the
sherpa bundles); on Android set `VOICEGARDEN_LEXICON_DIR` to a writable
app directory first, since `$HOME` is not dependable there.

Base data provisioning: call `tts_provision_espeak_data()` once during
setup to download the upstream eSpeak NG data set (dictionaries + phoneme
tables, ~14 MB) into the lexicon cache (`<cache>/espeak-ng-data/`),
sha256-verified against the release `SHA256SUMS`. The data stays a
separate runtime asset under GPL-3.0-or-later terms; it is never embedded
in the binary. `tts_espeak_data_provisioned()` reports whether the
verified copy is present.

Lexicon dictionary overlay: when a provisioned voicegarden-lexicons
bundle ships an espeak dictsource wordlist (`<key>_list`,
voicegarden-lexicons#19), the first synthesis in that language compiles
it against the base data's phoneme table and overlays the result on the
bundled dictionary (compiled bytes cached in the bundle dir, keyed by a
list+rules+phoneme-tables stamp). Provision such a bundle by key with
`tts_provision_lexicon_bundle("gu")` (or via the usual sherpa bundle
provisioning). Rules are mandatory: a bundle may carry its own
`<key>_rules`, otherwise the wrapper downloads the upstream dictsource
rules for the language (pinned by tag, cached beside the base data) —
a list-only dictionary makes eSpeak letter-spell every out-of-list word,
so with no rules available there is no overlay. Compile or lookup
failures fall back to the upstream dictionary silently (one log line per
language; once an overlay has registered successfully in a process it
stays in effect for that process — VFS registrations are append-only).

Rate, pitch, volume, WAV, and raw PCM are supported. Audio-only callbacks
stream as the library renders clauses where upstream supports incremental
synthesis. When word callbacks are registered, the wrapper buffers audio so
each event arrives at its matching sample. Plain-text onsets use native sample
positions. SSML and ambiguous source spans use estimates. SSML uses native
markup processing. Device playback and native SSML mark events are unavailable:
`speak` with neither an audio nor a boundary callback returns an error, so pass
a callback or use WAV/buffer synthesis. A stopped callback utterance returns
success with the audio delivered so far. If WAV synthesis is stopped, it
returns a cancellation error instead of producing an incomplete file.

Run the local integration suite with installed voice data:

~~~sh
ESPEAK_TEST_DATA=/path/to/espeak-ng-data \
  cargo test --locked --no-default-features --features espeak-ng \
    --test espeak_native --test espeak_lexicon -- --include-ignored
~~~

The dependency is the crates.io `espeak-ng` 0.4.0, which released
[eSpeak upstream PR #53](https://github.com/eugenehp/espeak-ng-rs/pull/53)'s
sample-position word-event API (previously consumed via a fork pin).

### Google Translate TTS (experimental)

Enable the non-default `googletrans` feature and select engine `googletrans`.
Voice listing combines the `gtts_rs` 0.1.0 language options with the existing
TTS-Dataset language and regional options. Gender is unknown. The wrapper
delivers PCM as each bounded request completes and can return a complete WAV.
Word timings are estimated from each chunk's audio duration. SSML is reduced
to plain text. Rate selects normal or slow speech (the service accepts only
those two speeds, so the rate value is coarse by nature). Volume is applied locally
to PCM. Pitch control and SSML marks are unavailable. Stop takes effect
between requests and before delivering the current response. The wrapper uses
its existing transport and decoder without depending on `gtts_rs` or its playback stack.

The Google Translate tests mock HTTP locally. They cover voice metadata, rate,
volume, WAV, multi-request PCM and word callbacks, cancellation, and error responses:

~~~sh
cargo test --locked --no-default-features --features googletrans --lib googletrans_engine
~~~

This engine uses the undocumented consumer endpoint. Availability and permitted
use depend on Google: [Google Translate's crawler rules](https://translate.google.com/robots.txt)
disallow the endpoint's path, so treat it as experimental and off by default.
Review the [applicable Google terms](https://policies.google.com/terms)
before enabling it in a product. Google Cloud TTS remains a separate engine.
