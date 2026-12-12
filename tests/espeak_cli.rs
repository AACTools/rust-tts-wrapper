#![cfg(all(
    feature = "espeak-ng",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]

use rust_tts_wrapper::{factory::create_engine, TtsEngine};
use std::cell::RefCell;

fn engine() -> std::sync::Arc<dyn TtsEngine> {
    let executable = std::env::var("ESPEAK_TEST_EXECUTABLE").expect("set ESPEAK_TEST_EXECUTABLE");
    let data = std::env::var("ESPEAK_TEST_DATA").expect("set ESPEAK_TEST_DATA");
    create_engine(
        "espeak-ng",
        &serde_json::json!({"executablePath": executable, "dataPath": data}).to_string(),
    )
    .expect("eSpeak engine")
}

fn peak(wav: &[u8]) -> u16 {
    wav[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes(*sample).unsigned_abs())
        .max()
        .unwrap_or_default()
}

#[test]
fn invalid_executable_is_reported_during_setup() {
    let error = create_engine(
        "espeak-ng",
        r#"{"executablePath":"./nonexistent-espeak-cli"}"#,
    )
    .expect_err("missing executable");
    assert!(error.message.contains("espeak-ng-rs"));
}

#[test]
#[ignore = "requires ESPEAK_TEST_EXECUTABLE and ESPEAK_TEST_DATA"]
fn cli_lists_voices_and_applies_synthesis_controls() {
    let engine = engine();
    let voices = engine.get_voices().unwrap();
    assert!(voices
        .iter()
        .all(|voice| !voice.id.is_empty() && !voice.primary_language().is_empty()));
    let english = voices
        .iter()
        .find(|voice| voice.primary_language() == "en-us")
        .unwrap();
    let french = voices
        .iter()
        .find(|voice| voice.primary_language() == "fr-fr")
        .unwrap();
    let text = "Hello world. This is a test of rate, pitch and volume.";
    let normal = engine
        .synth_to_wav(text, Some(&english.id), 1.0, 1.0, 1.0)
        .unwrap();
    let faster = engine
        .synth_to_wav(text, Some(&english.id), 1.5, 1.0, 1.0)
        .unwrap();
    let higher = engine
        .synth_to_wav(text, Some(&english.id), 1.0, 1.4, 1.0)
        .unwrap();
    let quiet = engine
        .synth_to_wav(text, Some(&english.id), 1.0, 1.0, 0.2)
        .unwrap();
    let french_wav = engine
        .synth_to_wav("Bonjour tout le monde.", Some(&french.id), 1.0, 1.0, 1.0)
        .unwrap();
    assert_eq!(&normal[..4], b"RIFF");
    assert!(faster.len() < normal.len());
    assert_ne!(higher, normal);
    assert!(peak(&quiet) < peak(&normal));
    assert!(peak(&french_wav) > 0);
    assert_eq!(
        engine
            .synth_to_bytes(text, Some(&english.id), 1.0, 1.0, 1.0)
            .unwrap(),
        normal[44..]
    );
    assert!(engine.stop().is_err());
}

#[test]
#[ignore = "requires ESPEAK_TEST_EXECUTABLE and ESPEAK_TEST_DATA"]
fn cli_word_events_align_with_pcm_and_ssml_falls_back() {
    let engine = engine();
    let measured = std::env::var("ESPEAK_TEST_NATIVE_EVENTS").as_deref() == Ok("1");
    let text = "Hello world, speak clearly.";
    let buffer = RefCell::new(Vec::new());
    let mut words = Vec::new();
    engine
        .speak(
            text,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut |chunk| buffer.borrow_mut().extend_from_slice(chunk)),
            Some(&mut |word, start, end, offset, length, estimated| {
                words.push((
                    word.to_owned(),
                    start,
                    end,
                    offset,
                    length,
                    estimated,
                    buffer.borrow().len(),
                ));
            }),
            None,
        )
        .unwrap();
    let wav = engine.synth_to_wav(text, None, 1.0, 1.0, 1.0).unwrap();
    assert_eq!(buffer.into_inner(), wav[44..]);
    assert_eq!(words.len(), 4);
    for (word, start, end, offset, length, estimated, sent) in words {
        assert_eq!(estimated, !measured);
        assert!(end >= start);
        let offset = usize::try_from(offset).unwrap();
        assert_eq!(
            word,
            text[offset..offset + usize::try_from(length).unwrap()]
        );
        #[allow(clippy::cast_precision_loss)]
        let sent_seconds = sent as f32 / 2.0 / 22_050.0;
        assert!((sent_seconds - start).abs() <= 1.0 / 22_050.0);
    }

    let (buffered, timings) = engine
        .synth_with_boundaries(text, None, 1.0, 1.0, 1.0)
        .unwrap();
    let (_, faster) = engine
        .synth_with_boundaries(text, None, 1.5, 1.0, 1.0)
        .unwrap();
    assert_eq!(buffered, wav[44..]);
    assert_eq!(timings.len(), 4);
    assert!(timings.iter().all(|word| word.estimated != measured));
    assert_eq!(faster.len(), timings.len());
    assert!(faster.iter().all(|word| word.estimated != measured));
    assert!(faster.last().unwrap().offset < timings.last().unwrap().offset);

    let ssml = "<speak>Hello <break time=\"800ms\"/> world.</speak>";
    let plain_ssml = engine
        .synth_to_wav("<speak>Hello world.</speak>", None, 1.0, 1.0, 1.0)
        .unwrap();
    let paused = engine.synth_to_wav(ssml, None, 1.0, 1.0, 1.0).unwrap();
    assert!(paused.len() > plain_ssml.len() + 22_050);
    let mut estimated = Vec::new();
    engine
        .speak_sync(
            ssml,
            None,
            1.0,
            1.0,
            1.0,
            None,
            Some(&mut |_, _, _, _, _, flag| estimated.push(flag)),
            None,
        )
        .unwrap();
    assert_eq!(estimated, vec![true, true]);
}
