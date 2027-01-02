// ABI conformance tests for the Node.js binding — mirrors bindings/c
// (the C acceptance harness) and tests/ffi_conformance.rs.
//
// Requires the shared library to be built:
//   cargo build --no-default-features --features system,cloud
// (or set TTS_WRAPPER_LIB to an explicit path).

"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { TtsClient, VoiceCloner, TtsError, loadLibrary } = require("../src/index.js");

function makeClient() {
  // openai constructs offline; synthesis fails deterministically with a
  // dummy key — the exact contract these tests assert.
  return new TtsClient({
    engineId: "openai",
    credentials: { apiKey: "dummy-key-for-node-tests" },
  });
}

test("engine enumeration", () => {
  const count = TtsClient.engineCount();
  assert.ok(count > 0, "engine count must be positive");

  const engines = TtsClient.listEngines();
  assert.equal(engines.length, count, "listEngines matches engineCount");
  for (const e of engines) {
    assert.ok(typeof e.id === "string" && e.id.length > 0, "engine id");
    assert.ok(typeof e.name === "string" && e.name.length > 0, "engine name");
    assert.equal(typeof e.needsCredentials, "boolean", "needsCredentials");
    assert.ok(Array.isArray(e.credentialKeys), "credentialKeys array");
  }
  assert.ok(engines.some((e) => e.id === "openai"), "openai is compiled in");
});

test("create / lifecycle / double close", () => {
  const c = makeClient();
  c.close();
  c.close(); // idempotent
  assert.throws(() => c.speak("x"), /closed/);
});

test("create failure surfaces the global error", () => {
  // GH #69: the failure carries the structured code; the message names
  // the offending engine (was a generic "tts_create failed" wrapper).
  try {
    new TtsClient({ engineId: "no-such-engine" });
    assert.fail("must throw");
  } catch (err) {
    assert.match(String(err.message), /no-such-engine/);
  }
});

test("many clients live simultaneously", () => {
  const clients = Array.from({ length: 8 }, makeClient);
  for (const c of clients) assert.ok(c.getVoices() !== undefined);
  for (const c of clients) c.close();
});

test("setters accept typical values", () => {
  const c = makeClient();
  c.setVoice("alloy");
  c.setVoice("");
  c.setRate(1.5);
  c.setPitch(0.8);
  c.setVolume(0.9);
  c.stop();
  c.pause();
  c.resume();
  c.close();
});

test("getVoices returns an array (empty offline is fine)", () => {
  const c = makeClient();
  const voices = c.getVoices();
  assert.ok(Array.isArray(voices));
  for (const v of voices) {
    assert.ok(typeof v.id === "string", "voice id is a string");
  }
  c.close();
});

test("speak failures surface as throws or error events (dummy key)", () => {
  const c = makeClient();
  const errors = [];
  c.on("error", (msg) => errors.push(msg));

  // With a dummy key every path fails, offline (validation) or online
  // (401) — either as a throw or via the error event. Never silently.
  const outcomes = [];
  outcomes.push(tryCall(() => c.speakSync("hello node")));
  outcomes.push(tryCall(() => c.synthToBytes("hello node")));
  c.close();

  const failed = outcomes.some((o) => o === "threw") || errors.length > 0;
  assert.ok(failed, "dummy-key synthesis must fail in some observable way");
});

function tryCall(fn) {
  try {
    fn();
    return "returned";
  } catch {
    return "threw";
  }
}

test("boundary / mark / viseme callback registration does not throw", () => {
  // Registration-only: synthesis outcome depends on network reachability,
  // so this test asserts the trampolines wire up (and stay silent when
  // nothing fires), not delivery. Delivery is covered by the engine
  // suites and live tests.
  const c = makeClient();
  let boundaries = 0;
  let marks = 0;
  let visemes = 0;
  c.on("boundary", (ev) => {
    boundaries++;
    assert.equal(typeof ev.word, "string");
    assert.equal(typeof ev.estimated, "boolean");
  });
  c.on("mark", () => marks++);
  c.on("viseme", () => visemes++);
  c.close();
  assert.equal(boundaries, 0);
  assert.equal(marks, 0);
  assert.equal(visemes, 0);
});

test("loadLibrary with explicit path rejects a bad path clearly", () => {
  assert.throws(() => loadLibrary("/nonexistent/lib.so"), /not found|Cannot open/);
});

// --- GH #68/#69 parity surface -------------------------------------------

test("engine setups cover every listed engine", () => {
  const setups = TtsClient.engineSetups();
  const listed = new Set(TtsClient.listEngines().map((e) => e.id));
  const schema = new Set(setups.map((s) => s.id));
  assert.equal(listed.size, schema.size, "schema and engine list agree");
  for (const id of listed) assert.ok(schema.has(id), `schema covers ${id}`);
});

test("azure setup renders key + region with typed kinds", () => {
  const azure = TtsClient.engineSetup("azure");
  assert.ok(azure, "azure compiled in under cloud");
  const key = azure.fields.find((f) => f.key === "subscriptionKey");
  assert.equal(key.kind, "secret");
  assert.equal(key.required, true);
  const region = azure.fields.find((f) => f.key === "region");
  assert.equal(region.kind, "choice");
  assert.ok(region.choices.length > 0);
  assert.equal(azure.capabilities.supportsStreaming, true);
});

test("google either/or group is exposed", () => {
  const google = TtsClient.engineSetup("google");
  assert.ok(google, "google compiled in");
  const group = google.requiredAny.find((g) => g.includes("apiKey") && g.includes("keyFilePath"));
  assert.ok(group, "apiKey OR keyFilePath group present");
});

test("create failure throws TtsError with EngineNotAvailable", () => {
  try {
    new TtsClient({ engineId: "definitely-not-an-engine" });
    assert.fail("must throw");
  } catch (err) {
    assert.equal(err.name, "TtsError");
    assert.equal(err.code, 7); // EngineNotAvailable
    assert.equal(err.codeName, "EngineNotAvailable"); // GH #73 review: mapped from native "name"
    assert.match(String(err.message), /definitely-not-an-engine/);
    assert.ok(err.displayMessage, "display hint present");
  }
});

test("missing configuration carries the field key (checkCredentials)", () => {
  const c = new TtsClient({ engineId: "azure", credentials: {} });
  const result = c.checkCredentials();
  assert.equal(result.status, "error");
  assert.equal(result.error.code, 1); // MissingConfiguration
  assert.equal(result.error.fieldKey, "subscriptionKey");
  assert.equal(result.error.engineId, "azure");
  c.close();
});

test("static catalog checks answer unverified (deterministic offline)", () => {
  const c = makeClient(); // openai
  assert.deepEqual(c.checkCredentials(), { status: "unverified" });
  c.close();
});

test("synthesis failure yields a stable code and redacted detail", () => {
  const c = new TtsClient({
    engineId: "openai",
    credentials: {
      apiKey: "sk-abcdef1234567890abcdef",
      synthUrl: "http://127.0.0.1:1/v1/audio/speech", // closed port: deterministic
    },
  });
  try {
    c.synthToBytes("probe");
    assert.fail("must throw");
  } catch (err) {
    assert.equal(err.name, "TtsError");
    assert.equal(err.code, 4); // NetworkError
    assert.ok(!String(err.message).includes("abcdef1234567890"), "secret redacted");
  }
  assert.equal(c.lastErrorCode(), 4);
  assert.ok(c.lastErrorDetail(), "detail readable after the failure");
  c.close();
});

// --- engine-agnostic local-model management (#102, PR #103) ------------
// Holds under any build: with no local engines compiled in the
// catalogues are EMPTY and that is success. When sherpaonnx is in the
// build (local dev), the deeper catalogue contract is asserted too.

test("#102 catalogues are arrays and voices are well-formed", () => {
  const models = TtsClient.localModels();
  const voices = TtsClient.installedVoices();
  assert.ok(Array.isArray(models));
  assert.ok(Array.isArray(voices));
  for (const m of models) {
    assert.ok(m.engine.length > 0, "engine id");
    assert.ok(m.id.length > 0, "model id");
    assert.ok(m.availability.length > 0, "availability");
  }
  for (const v of voices) {
    assert.ok(v.engine.length > 0 && v.model.length > 0 && v.voice.length > 0);
  }
});

test("#102 search + unknown engine dir + unknown model", () => {
  assert.ok(Array.isArray(TtsClient.searchModels("zzz-no-such-model")));
  assert.equal(TtsClient.modelsDir("no-such-engine"), null);
  assert.equal(TtsClient.localModel(null, "zzz-no-such-model"), null);
  assert.throws(() => TtsClient.installModel("sherpaonnx", "zzz-no-such-model"));
});

test("#102 sherpa catalogue contract when compiled in", () => {
  const sherpa = TtsClient.localModels("sherpaonnx");
  if (sherpa.length === 0) {
    // no local engines in this build — the empty contract above covers it
    return;
  }
  assert.ok(sherpa.length > 0, "sherpa catalogue non-empty");
  for (const e of sherpa) assert.equal(e.engine, "sherpaonnx");
  const amy = TtsClient.localModel("sherpaonnx", "piper-en_US-amy-low");
  assert.ok(amy, "amy resolves");
  assert.equal(amy.id, "piper-en_US-amy-low");
  assert.ok(["needs_download", "ready", "needs_bundle", "unverified"].includes(amy.availability));
  // a unique needle (catalogue order is per-process)
  const hits = TtsClient.searchModels("piper-en_US-amy-low");
  assert.ok(hits.some((h) => h.id === "piper-en_US-amy-low"));
  assert.ok(TtsClient.modelsDir("sherpaonnx").endsWith("sherpaonnx"));
  // floravox-student rows never appear in the sherpa catalogue
  assert.ok(!sherpa.some((m) => m.id.startsWith("willwade-student-")));
  // floravox rows (when compiled in) are badged experimental
  for (const m of TtsClient.localModels().filter((m) => m.engine === "floravox")) {
    assert.equal(m.experimental, true, `${m.id} badged experimental`);
  }
});

// --- voice language arrays (#179) --------------------------------------
test("voices carry the full language array and default locale", () => {
  const c = makeClient();
  const voices = c.getVoices();
  assert.ok(voices.length > 0, "voices");
  for (const v of voices) {
    assert.ok(typeof v.language === "string", "scalar language kept");
    assert.ok(Array.isArray(v.languages) && v.languages.length > 0, `${v.id}: languages array`);
    assert.equal(v.languages[0].bcp47, v.defaultLanguage, `${v.id}: default is first`);
    for (const lc of v.languages) {
      assert.ok(typeof lc.bcp47 === "string" && lc.bcp47.length > 0);
      assert.ok(typeof lc.iso639_3 === "string");
      assert.ok(typeof lc.display === "string");
    }
  }
});

// --- voice cloning (tts_clone_* ABI; library built with `cloning`) -----
// No test here touches the network: bogus engines and missing recordings
// must fail before any provider call.

// The suite also runs against release artifacts built without `cloning`
// (the npm publish job downloads the default Linux library), so the
// cloning-only tests skip with a visible reason instead of failing.
const CLONING_SKIP = (() => {
  try {
    VoiceCloner.cloningEngines();
    return false;
  } catch {
    return "native library built without the `cloning` feature";
  }
})();

test("cloning engines include the cloud providers", { skip: CLONING_SKIP }, () => {
  const engines = VoiceCloner.cloningEngines();
  for (const expected of ["azure", "google", "elevenlabs", "qwen"]) {
    assert.ok(engines.includes(expected), `${expected} in ${engines}`);
  }
});

test("bogus cloning engine surfaces the native error", { skip: CLONING_SKIP }, () => {
  assert.throws(
    () =>
      VoiceCloner.cloneVoice("bogus-clone-engine", null, {
        name: "Test",
        source: "missing.wav",
      }),
    (e) => e instanceof TtsError && e.message.includes("bogus-clone-engine"),
  );
  assert.throws(() => VoiceCloner.cloneConsentSpec("bogus-clone-engine"), TtsError);
});

test("poll without a job id and clone without a recording throw", () => {
  assert.throws(() => VoiceCloner.pollClone("azure", null, ""), TtsError);
  assert.throws(
    () =>
      VoiceCloner.cloneVoice("elevenlabs", { apiKey: "dummy" }, {
        name: "Test",
        source: "missing-file.wav",
      }),
    TtsError,
  );
});

test("sampleRate: a cloud engine cannot say in advance (#244)", () => {
  const c = makeClient();
  assert.equal(c.sampleRate, 0);
  c.close();
  assert.throws(() => c.sampleRate, /closed/);
});
