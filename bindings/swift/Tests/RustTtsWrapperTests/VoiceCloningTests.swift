// Voice-cloning (tts_clone_*) tests - mirrors the Python/Node/.NET
// suites. Requires the Rust dylib built with the `cloning` feature and
// TTS_WRAPPER_LIB_DIR set at build time (see Package.swift). No test
// here touches the network: bogus engines and missing recordings must
// fail before any provider call.

import XCTest
@testable import RustTtsWrapper

final class VoiceCloningTests: XCTestCase {
    func testEnginesIncludeCloudProviders() throws {
        let engines = try VoiceCloner.cloningEngines()
        for expected in ["azure", "google", "elevenlabs", "qwen"] {
            XCTAssertTrue(engines.contains(expected), "\(expected) in \(engines)")
        }
    }

    func testBogusEngineCloneThrows() {
        XCTAssertThrowsError(
            try VoiceCloner.cloneVoice(
                engineId: "bogus-clone-engine",
                request: CloneVoiceRequest(name: "Test", source: "missing.wav")
            )
        ) { error in
            let message = (error as? TtsError)?.message ?? String(describing: error)
            XCTAssertTrue(message.contains("bogus-clone-engine"), "got: \(message)")
        }
    }

    func testBogusEngineConsentSpecThrows() {
        XCTAssertThrowsError(try VoiceCloner.consentSpec(engineId: "bogus-clone-engine"))
    }

    func testPollWithoutJobIdThrows() {
        XCTAssertThrowsError(try VoiceCloner.pollClone(engineId: "azure", jobId: ""))
    }

    func testCloneWithoutRecordingThrows() {
        // Real engine, dummy key: request validation (the missing source
        // file) must surface as a throw, never a crash.
        XCTAssertThrowsError(
            try VoiceCloner.cloneVoice(
                engineId: "elevenlabs",
                credentials: ["apiKey": "dummy"],
                request: CloneVoiceRequest(name: "Test", source: "missing-file.wav")
            )
        )
    }
}
