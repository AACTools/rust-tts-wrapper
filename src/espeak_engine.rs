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
}

impl EspeakEngine {
    pub(crate) fn new(executable: PathBuf, data_path: Option<PathBuf>) -> TtsResult<Self> {
        let mut engine = Self {
            executable,
            data_path,
            voices: Vec::new(),
        };
        let output = engine
            .command()
            .arg("--voices")
            .output()
            .map_err(cli_error)?;
        engine.voices = parse_voices(&String::from_utf8_lossy(&checked_output(output)?));
        if engine.voices.is_empty() {
            return Err(cli_error(
                "no voices found; check the eSpeak NG data directory",
            ));
        }
        Ok(engine)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        if let Some(data_path) = &self.data_path {
            command.arg("--path").arg(data_path);
        }
        command
    }
}

fn cli_error(error: impl std::fmt::Display) -> TtsError {
    TtsError(format!("espeak-ng-rs: {error}"))
}

fn checked_output(output: Output) -> TtsResult<Vec<u8>> {
    if output.status.success() {
        Ok(output.stdout)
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
        on_audio: Option<OnAudioCallback>,
        mut on_boundary: Option<OnBoundaryCallback>,
        _on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        let callback = on_audio.ok_or_else(|| {
            cli_error("device playback is unavailable; use an audio callback or WAV synthesis")
        })?;
        let wav = self.synth_to_wav(text, voice, rate, pitch, volume)?;
        let pcm = wav_pcm(&wav)?;
        let rate = u32::from_le_bytes(wav[24..28].try_into().map_err(cli_error)?);
        if rate == 0 {
            return Err(cli_error("invalid WAV sample rate"));
        }
        let plain;
        let words = if text.trim_start().starts_with("<speak") {
            plain = strip_ssml_to_text(text);
            plain.as_str()
        } else {
            text
        };
        crate::estimated_pcm::deliver(
            pcm,
            rate,
            words,
            0,
            0.0,
            &mut Some(callback),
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
        let output = std::thread::scope(|scope| -> TtsResult<Vec<u8>> {
            let writer = scope.spawn(move || input.write_all(text.as_bytes()));
            let output = checked_output(child.wait_with_output().map_err(cli_error)?)?;
            writer
                .join()
                .map_err(|_| cli_error("stdin writer panicked"))?
                .map_err(cli_error)?;
            Ok(output)
        })?;
        wav_pcm(&output)?;
        Ok(output)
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
}
