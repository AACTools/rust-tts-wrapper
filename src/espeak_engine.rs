use crate::engine::{
    strip_ssml_to_text, OnAudioCallback, OnBoundaryCallback, OnMarkCallback, TtsEngine,
};
use crate::types::{
    locale_display_name, normalize_gender, LanguageCode, TtsError, TtsResult, Voice,
};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

#[derive(Debug)]
pub(crate) struct EspeakEngine {
    executable: PathBuf,
    data_path: Option<PathBuf>,
    voices: Vec<Voice>,
    word_events: bool,
}

impl EspeakEngine {
    pub(crate) fn new(executable: PathBuf, data_path: Option<PathBuf>) -> TtsResult<Self> {
        let mut engine = Self {
            executable,
            data_path,
            voices: Vec::new(),
            word_events: false,
        };
        let output = engine
            .command()
            .arg("--voices")
            .output()
            .map_err(cli_error)?;
        engine.voices = parse_voices(&String::from_utf8_lossy(&checked_output(output)?.stdout));
        if engine.voices.is_empty() {
            return Err(cli_error(
                "no voices found; check the eSpeak NG data directory",
            ));
        }
        engine.word_events = engine.command().arg("--help").output().is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("--word-events")
        });
        Ok(engine)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        if let Some(data_path) = &self.data_path {
            command.arg("--path").arg(data_path);
        }
        command
    }

    fn render(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        word_events: bool,
    ) -> TtsResult<Output> {
        let selection = voice.map_or("en", |id| {
            self.voices
                .iter()
                .find(|voice| voice.id == id)
                .map_or(id, |voice| voice.name.as_str())
        });

        let mut command = self.command();
        if text.trim_start().starts_with("<speak") {
            command.arg("--markup");
        }
        if word_events {
            command.arg("--word-events");
        }
        let mut child = command
            .args(["--stdin", "--stdout", "-b", "1", "-v", selection])
            .arg("-s")
            .arg(format!("{:.0}", (175.0 * rate).clamp(80.0, 450.0)))
            .arg("-p")
            .arg(format!("{:.0}", (50.0 * pitch).clamp(0.0, 99.0)))
            .arg("-a")
            .arg(format!("{:.0}", (100.0 * volume).clamp(0.0, 200.0)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(cli_error)?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| cli_error("missing stdin pipe"))?;
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || input.write_all(text.as_bytes()));
            let output = checked_output(child.wait_with_output().map_err(cli_error)?)?;
            writer
                .join()
                .map_err(|_| cli_error("stdin writer panicked"))?
                .map_err(cli_error)?;
            wav_pcm(&output.stdout)?;
            Ok(output)
        })
    }
}

fn cli_error(error: impl std::fmt::Display) -> TtsError {
    TtsError(format!("espeak-ng-rs: {error}"))
}

fn checked_output(output: Output) -> TtsResult<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(cli_error(format_args!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

fn parse_voices(table: &str) -> Vec<Voice> {
    table
        .lines()
        .filter_map(|line| {
            let (prefix, suffix) = line.split_once('/')?;
            // Long tags can run directly into the fixed-width age column.
            let age_start = prefix.len().checked_sub(2)?;
            let age = prefix.get(age_start..)?.trim();
            if age != "--" && age.parse::<u8>().is_err() {
                return None;
            }
            let mut prefix_columns = prefix.get(..age_start)?.split_whitespace();
            prefix_columns.next()?.parse::<u8>().ok()?;
            let locale = prefix_columns.next()?;
            let mut suffix_columns = suffix.split_whitespace();
            let gender = suffix_columns.next()?;
            let mut name_and_file: Vec<_> = suffix_columns.collect();
            let file = name_and_file.pop()?;
            if name_and_file.is_empty() || locale == "variant" {
                return None;
            }
            let gender = match gender {
                "M" | "m" => "male",
                "F" | "f" => "female",
                _ => "",
            };
            Some(Voice {
                id: file.to_owned(),
                name: name_and_file.join(" "),
                gender: normalize_gender(gender),
                provider: "espeak-ng".into(),
                language_codes: vec![LanguageCode {
                    bcp47: locale.into(),
                    iso639_3: "und".into(),
                    display: locale_display_name(locale),
                }],
            })
        })
        .collect()
}

fn wav_pcm(wav: &[u8]) -> TtsResult<&[u8]> {
    // The Rust CLI writes a standard 44-byte mono PCM16 WAV header.
    if !wav.starts_with(b"RIFF")
        || wav.get(8..16) != Some(b"WAVEfmt ")
        || wav.get(20..24) != Some(&[1, 0, 1, 0])
        || wav.get(34..40) != Some(b"\x10\x00data")
    {
        return Err(cli_error("unexpected WAV format"));
    }
    wav.get(44..)
        .filter(|pcm| pcm.len().is_multiple_of(2))
        .ok_or_else(|| cli_error("incomplete PCM16 samples"))
}

fn wav_rate(wav: &[u8]) -> TtsResult<u32> {
    let bytes = wav
        .get(24..28)
        .ok_or_else(|| cli_error("missing WAV sample rate"))?;
    let rate = u32::from_le_bytes(bytes.try_into().map_err(cli_error)?);
    if rate == 0 {
        return Err(cli_error("invalid WAV sample rate"));
    }
    Ok(rate)
}

#[derive(Debug)]
struct NativeWord<'a> {
    word: &'a str,
    byte_offset: i32,
    byte_len: i32,
    frame: usize,
}

fn native_word_events<'a>(
    text: &'a str,
    stderr: &[u8],
    frames: usize,
    hz: u32,
) -> Option<Vec<NativeWord<'a>>> {
    // v0.3.0 pairs engine word starts with source spans by index. Decline
    // ambiguous pairings when numbers may expand or source offsets differ.
    if text.chars().any(char::is_numeric) {
        return None;
    }
    let spans: Vec<_> = text
        .split_whitespace()
        .filter_map(|token| {
            let word = token.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '\'');
            let start = word.as_ptr() as usize - text.as_ptr() as usize;
            (!word.is_empty()).then_some((start, word))
        })
        .collect();
    let mut records: Vec<_> = std::str::from_utf8(stderr)
        .ok()?
        .lines()
        .filter_map(|line| line.strip_prefix("espeak-word-v1\t"))
        .collect();
    // The CLI can label the final pause a word at the end of the text.
    if records.last().is_some_and(|record| {
        record.split_once('\t').is_some_and(|(time, offset)| {
            offset.parse::<usize>().ok() == Some(text.len())
                && time.parse::<u128>().ok() == Some((frames as u128) * 1000 / u128::from(hz))
        })
    }) {
        records.pop();
    }
    if records.is_empty() || records.len() != spans.len() {
        return None;
    }

    let mut previous = 0;
    let mut events = Vec::with_capacity(spans.len());
    for (record, (start, word)) in records.into_iter().zip(spans) {
        let (time, offset) = record.split_once('\t')?;
        let frame =
            usize::try_from(time.parse::<u64>().ok()?.checked_mul(u64::from(hz))? / 1000).ok()?;
        if offset.parse::<usize>().ok()? != start || frame < previous || frame >= frames {
            return None;
        }
        events.push(NativeWord {
            word,
            byte_offset: i32::try_from(start).ok()?,
            byte_len: i32::try_from(word.len()).ok()?,
            frame,
        });
        previous = frame;
    }
    Some(events)
}

#[allow(clippy::cast_precision_loss)]
fn deliver_native(
    pcm: &[u8],
    hz: u32,
    events: &[NativeWord],
    on_audio: &mut Option<OnAudioCallback>,
    on_boundary: &mut OnBoundaryCallback,
) {
    let mut handed = 0;
    for (index, event) in events.iter().enumerate() {
        let start = event.frame * 2;
        if start > handed {
            if let Some(callback) = on_audio {
                callback(&pcm[handed..start]);
            }
            handed = start;
        }
        let end = events
            .get(index + 1)
            .map_or(pcm.len() / 2, |next| next.frame);
        on_boundary(
            event.word,
            event.frame as f32 / hz as f32,
            end as f32 / hz as f32,
            event.byte_offset,
            event.byte_len,
            false,
        );
    }
    if handed < pcm.len() {
        if let Some(callback) = on_audio {
            callback(&pcm[handed..]);
        }
    }
}

impl TtsEngine for EspeakEngine {
    fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        self.speak_sync(
            text,
            voice,
            rate,
            pitch,
            volume,
            on_audio,
            on_boundary,
            on_mark,
        )
    }

    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        mut on_audio: Option<OnAudioCallback>,
        mut on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        if on_audio.is_none() && on_boundary.is_none() {
            return Err(cli_error(
                "device playback is unavailable; use callbacks or WAV synthesis",
            ));
        }
        let markup = text.trim_start().starts_with("<speak");
        let want_native = self.word_events && !markup && on_boundary.is_some();
        let output = self.render(text, voice, rate, pitch, volume, want_native)?;
        let pcm = wav_pcm(&output.stdout)?;
        let sample_rate = wav_rate(&output.stdout)?;
        if want_native {
            if let (Some(events), Some(callback)) = (
                native_word_events(text, &output.stderr, pcm.len() / 2, sample_rate),
                &mut on_boundary,
            ) {
                deliver_native(pcm, sample_rate, &events, &mut on_audio, callback);
                return Ok(());
            }
        }
        let plain;
        let words = if markup {
            plain = strip_ssml_to_text(text);
            plain.as_str()
        } else {
            text
        };
        crate::estimated_pcm::deliver(
            pcm,
            sample_rate,
            words,
            0,
            0.0,
            &mut on_audio,
            &mut on_boundary,
        );
        Ok(())
    }

    fn synth_to_wav(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<Vec<u8>> {
        Ok(self.render(text, voice, rate, pitch, volume, false)?.stdout)
    }

    fn synth_with_boundaries(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<(Vec<u8>, Vec<crate::types::WordBoundary>)> {
        crate::estimated_pcm::collect_with_boundaries(self, text, voice, rate, pitch, volume)
    }

    fn stop(&self) -> TtsResult<()> {
        Err(cli_error(
            "cancellation is unavailable for buffered synthesis",
        ))
    }

    fn get_voices(&self) -> TtsResult<Vec<Voice>> {
        Ok(self.voices.clone())
    }

    fn engine_id(&self) -> &'static str {
        "espeak-ng"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Gender;

    #[test]
    fn parses_voice_table_with_multiword_names() {
        let voices = parse_voices(
            "Pty Language       Age/Gender VoiceName            File\n\
             5  en-us          --/M       English (America)    gmw/en-US\n\
             5  fr             --/F       French (France)      roa/fr\n\
             5  vi-vn-x-central--/-      Vietnamese (Central) aav/vi-VN-x-central\n",
        );
        assert_eq!(voices.len(), 3);
        assert_eq!(voices[2].primary_language(), "vi-vn-x-central");
        assert_eq!(voices[0].id, "gmw/en-US");
        assert_eq!(voices[0].name, "English (America)");
        assert_eq!(voices[0].gender, Gender::Male);
        assert_eq!(voices[0].primary_language(), "en-us");
    }

    #[test]
    fn native_offsets_validate_utf8_and_filter_the_terminal_pause() {
        let data = b"diagnostic
espeak-word-v1\t0\t0
espeak-word-v1\t300\t6
espeak-word-v1\t500\t11
";
        let events = native_word_events("Hélo world", data, 8_000, 16_000).unwrap();
        assert_eq!(
            (events[1].word, events[1].byte_offset, events[1].frame),
            ("world", 6, 4_800)
        );
        assert!(native_word_events("Hélo world", data, 4_000, 16_000).is_none());
        assert!(native_word_events("One 20", data, 8_000, 16_000).is_none());
        assert!(native_word_events("Hélo world", b"espeak-word-v1\t0\t1", 8_000, 16_000).is_none());
    }
}
