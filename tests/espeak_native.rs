#![cfg(all(
    feature = "espeak-ng",
    any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "ios",
        target_os = "android"
    )
))]

use rust_tts_wrapper::{factory::create_engine, TtsEngine};
use std::cell::RefCell;

fn engine() -> std::sync::Arc<dyn TtsEngine> {
    let data = std::env::var("ESPEAK_TEST_DATA").expect("set ESPEAK_TEST_DATA");
    create_engine(
        "espeak-ng",
        &serde_json::json!({"dataPath": data}).to_string(),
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
fn missing_voice_data_is_reported_during_setup() {
    let empty = tempfile::tempdir().unwrap();
    let config = serde_json::json!({"dataPath": empty.path()}).to_string();
    let error = create_engine("espeak-ng", &config).expect_err("missing voice data");
    assert!(error.message.contains("no voices found"));
}

#[test]
#[ignore = "requires ESPEAK_TEST_DATA"]
fn native_lists_voices_and_applies_synthesis_controls() {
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
    assert!(engine
        .synth_to_wav(text, Some("not-a-voice"), 1.0, 1.0, 1.0)
        .is_err());
}

#[test]
#[ignore = "requires ESPEAK_TEST_DATA"]
fn native_word_events_align_with_pcm_and_ssml_falls_back() {
    let engine = engine();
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
    let data = std::env::var_os("ESPEAK_TEST_DATA").unwrap();
    let native = espeak_ng::EspeakNg::with_data_dir("en", std::path::Path::new(&data)).unwrap();
    let (_, _, native_words) = native.synth_with_word_events(text).unwrap();
    assert_eq!(words.len(), 4);
    assert_eq!(words.len(), native_words.len());
    for ((word, start, end, offset, length, estimated, sent), native_word) in
        words.into_iter().zip(native_words)
    {
        assert!(!estimated);
        assert!(end >= start);
        assert_eq!(sent / 2, native_word.start_sample);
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
    assert!(timings.iter().all(|word| !word.estimated));
    assert_eq!(faster.len(), timings.len());
    assert!(faster.iter().all(|word| !word.estimated));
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

    // Numeric tokens keep native timings: 0.4.0 tracked spans collapse
    // an expansion into one event per source token.
    let numeric = "Room 3 costs 3.14 dollars.";
    let (_, timings) = engine
        .synth_with_boundaries(numeric, None, 1.0, 1.0, 1.0)
        .unwrap();
    assert_eq!(timings.len(), 5);
    assert!(timings.iter().all(|word| !word.estimated));
    let texts: Vec<&str> = timings.iter().map(|word| word.text.as_str()).collect();
    assert_eq!(texts, vec!["Room", "3", "costs", "3.14", "dollars"]);
}

#[test]
#[ignore = "requires ESPEAK_TEST_DATA"]
fn audio_only_streams_and_can_be_cancelled() {
    let engine = engine();
    let text =
        "Hello, this is sentence one. This is the second sentence. And here is the third sentence.";
    let wav = engine.synth_to_wav(text, None, 1.0, 1.0, 1.0).unwrap();
    let mut chunks = Vec::new();
    engine
        .speak_sync(
            text,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut |chunk| chunks.push(chunk.to_vec())),
            None,
            None,
        )
        .unwrap();
    assert!(chunks.len() > 1);
    assert_eq!(chunks.concat(), wav[44..]);

    let mut bytes = 0;
    // A stopped utterance is a success with the audio delivered so far
    // (the phonon / qwen3-local convention).
    engine
        .speak(
            text,
            None,
            1.0,
            1.0,
            1.0,
            Some(&mut |chunk| {
                bytes += chunk.len();
                engine.stop().unwrap();
            }),
            None,
            None,
        )
        .expect("a stopped utterance returns Ok");
    assert!((0..wav.len() - 44).contains(&bytes) && bytes > 0);
    assert_eq!(engine.synth_to_wav(text, None, 1.0, 1.0, 1.0).unwrap(), wav);
}

#[test]
#[ignore = "requires ESPEAK_TEST_DATA"]
fn stopping_from_a_word_callback_suppresses_remaining_events_and_audio() {
    let engine = engine();
    for text in [
        "Hello world, speak clearly.",
        "<speak>Hello world, speak clearly.</speak>",
    ] {
        let mut words = 0;
        let mut audio = 0;
        engine
            .speak_sync(
                text,
                None,
                1.0,
                1.0,
                1.0,
                Some(&mut |chunk| audio += chunk.len()),
                Some(&mut |_, _, _, _, _, _| {
                    words += 1;
                    engine.stop().unwrap();
                }),
                None,
            )
            .unwrap();
        assert_eq!(words, 1);
        assert_eq!(audio, 0);
    }
}
