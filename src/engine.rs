//! Core TTS engine trait.

use crate::types::{SpeakOptions, TtsError, TtsResult, Voice, WordBoundary};
use std::fmt;

/// Callback for streaming audio chunks.
pub type OnAudioCallback<'a> = &'a mut dyn FnMut(&[u8]);

/// Callback for word boundary events.
/// Signature: (word, start_sec, end_sec, byte_offset, byte_len, estimated)
/// `byte_offset` is a byte index into the text as submitted (for
/// SpeechMarkdown input, the caller's original source — highlighting
/// targets the caller's string) and `byte_len` a byte length. When a word cannot be located (normalization mismatch,
/// punctuation artifact), the callback receives the last known offset
/// held (0 if nothing matched yet) with `byte_len` -1 — not a -1 offset.
/// `estimated` is true for proportional estimates (unpatched voices,
/// wpm model), false for measured timings (cloud provider timings).
pub type OnBoundaryCallback<'a> = &'a mut dyn FnMut(&str, f32, f32, i32, i32, bool);

/// Callback for SSML mark/bookmark events.
/// Signature: (name, start_sec, end_sec, char_offset)
/// char_offset is -1 when the engine doesn't report it. Engines that
/// estimated) audio position; consumers map it to their bookmark event
/// (SAPI `SPEI_TTS_BOOKMARK`, SSIP index marks).
pub type OnMarkCallback<'a> = &'a mut dyn FnMut(&str, f32, f32, i32);

/// Callback for speech-started events.
pub type OnStartCallback<'a> = &'a mut dyn FnMut();

/// Callback for speech-finished events.
pub type OnEndCallback<'a> = &'a mut dyn FnMut();

/// Callback for error events.
pub type OnErrorCallback<'a> = &'a mut dyn FnMut(&str);

/// Outcome of a credential check with an explicit "could not verify"
/// state (GH #69): a static voice catalog lists voices without ever
/// authenticating, so enumeration success is not validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialCheck {
    /// The credentials were exercised and accepted.
    Verified,
    /// The credentials were exercised and rejected.
    Rejected,
    /// No authenticated check was possible (static catalog, no
    /// credentials, or an offline engine).
    Unverified,
}

/// Convert SpeechMarkdown to SSML when detected, otherwise return the text
/// unchanged. Returns `(processed_text, is_ssml)`.
///
/// `platform` picks the SSML flavour:
///   - `"azure"` → MicrosoftAzure
///   - `"google"` → GoogleAssistant
///   - `"elevenlabs"` → ElevenLabs pre-v3 prompt markup (`<break>` tags,
///     no SSML document). Not SSML: `is_ssml` is returned false so engines
///     pass the markup through instead of stripping it.
///   - `"elevenlabs-v3"` → Eleven v3 audio-tag dialect (`[whispers]`,
///     `[pause]`, native slash IPA). Eleven v3 parses no SSML at all.
///   - `"sapi"` / `"avsynth"` / anything else → AmazonAlexa (the closest
///     generic SSML baseline; SAPI's own parser accepts the subset that
///     speechmarkdown-rust emits for Alexa)
///
/// Available whenever the `speechmarkdown` feature is on (auto-enabled by
/// `cloud`, `sapi`, and `avsynth`). Without it, this is a no-op stub.
#[cfg(feature = "speechmarkdown")]
#[must_use]
pub fn preprocess_speech_markdown(text: &str, platform: &str) -> (String, bool) {
    use speechmarkdown_rust::{Platform, SpeechMarkdownParser};

    // If the input is already SSML (starts with <speak), pass it through
    // unchanged and flag it so the engine knows not to escape/wrap it.
    if text.trim_start().to_ascii_lowercase().starts_with("<speak") {
        return (text.to_string(), true);
    }

    if !SpeechMarkdownParser::is_speech_markdown(text) {
        return (text.to_string(), false);
    }

    let platform = match platform {
        // Edge speaks the Azure SSML dialect (same Speech platform; it is
        // not an Alexa-family endpoint) — its free endpoint just lacks a
        // few elements, which the engine boundary strips.
        "azure" | "edge" => Platform::MicrosoftAzure,
        "google" => Platform::GoogleAssistant,
        // ElevenLabs prompt markup, not SSML: the dialects must reach the
        // API verbatim (stripping would drop every break/tag, and v3
        // models read stray XML aloud).
        "elevenlabs" => Platform::ElevenLabs,
        "elevenlabs-v3" => Platform::ElevenLabsV3,
        // Gemini 3.8 TTS is likewise a prompt dialect: angle-bracket
        // vocal bursts/pauses and CAPS emphasis — no SSML document.
        "gemini" => Platform::Gemini,

        // Everything else falls back to the Alexa-baseline SSML dialect.
        _ => Platform::AmazonAlexa,
    };

    let is_prompt_dialect = matches!(
        platform,
        Platform::ElevenLabs | Platform::ElevenLabsV3 | Platform::Gemini
    );

    match SpeechMarkdownParser::to_ssml(text, platform) {
        // The prompt dialects are text, not SSML: flag them so engines
        // send the string as-is rather than treating it as SSML.
        Ok(ssml) => (ssml, !is_prompt_dialect),
        Err(_) => (text.to_string(), false),
    }
}

/// Fallback without the `speechmarkdown` feature: text passes through
/// unchanged, never reported as SSML.
#[cfg(not(feature = "speechmarkdown"))]
#[must_use]
pub fn preprocess_speech_markdown(text: &str, _platform: &str) -> (String, bool) {
    (text.to_string(), false)
}

/// Strip all XML/SSML tags from `ssml`, returning the plain-text content with
/// collapsed whitespace. Used to convert incoming W3C SSML (from
/// `tts_speak_ssml`) to plain text for engines that don't accept SSML
/// (OpenAI, ElevenLabs, SherpaOnnx, etc.).
#[must_use]
pub fn strip_ssml_to_text(ssml: &str) -> String {
    let mut out = String::with_capacity(ssml.len());
    let mut in_tag = false;
    for ch in ssml.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extract the `name` attribute from a `<voice name='...'>` (or `"..."`) tag
/// and return the inner SSML content wrapped in a bare `<speak>` element.
///
/// When the C++ adapter calls `tts_speak_ssml` it wraps content in
/// `<speak version='...' xmlns='...'><voice name='...'>INNER</voice></speak>`.
/// Google/Watson/Polly don't use the `<voice>` wrapper (voice is set via API
/// config), so this strips it and returns `(voice_name, "<speak>INNER</speak>")`.
///
/// Returns `(None, original)` when no `<voice>` tag is found.
#[must_use]
pub fn unwrap_voice_tag(ssml: &str) -> (Option<String>, String) {
    // Find <voice ...> opening tag.
    let Some(open_idx) = ssml.find("<voice ") else {
        return (None, ssml.to_string());
    };
    let Some(tag_offset) = ssml[open_idx..].find('>') else {
        return (None, ssml.to_string());
    };
    let tag_end = open_idx + tag_offset;
    let tag_str = &ssml[open_idx..=tag_end];

    let voice_name = extract_name_attr(tag_str);

    // Content between the voice tag's `>` and `</voice>`.
    let content_start = tag_end + 1;
    let content_end = ssml.find("</voice>").unwrap_or(ssml.len());
    let inner = &ssml[content_start..content_end];

    (voice_name, format!("<speak>{inner}</speak>"))
}

/// Pull `name='value'` or `name="value"` out of an XML tag string.
fn extract_name_attr(tag: &str) -> Option<String> {
    for quote in ['\'', '"'] {
        let needle = format!("name={quote}");
        if let Some(start) = tag.find(&needle) {
            let val_start = start + needle.len();
            if let Some(end) = tag[val_start..].find(quote) {
                return Some(tag[val_start..val_start + end].to_string());
            }
        }
    }
    None
}

#[cfg(any(
    feature = "sherpaonnx",
    feature = "floravox",
    feature = "phonon",
    feature = "qwen3-local",
    feature = "omnivoice-local"
))]
/// WSOLA time-stretch of mono f32 samples: `rate > 1` shortens,
/// `rate < 1` lengthens, pitch is preserved. ~20 ms Hann frames with a
/// correlation search (±½ window) around the expected analysis
/// position, scanned outward so the natural continuation wins ties.
///
/// Frames keep running until the last one whose overlap region is
/// fully real (matched on less, the last frames all reach for the same
/// final milliseconds and stutter); the output is then crossfaded over
/// that final overlap to the last frame's own continuation (removing
/// the earlier frames' residual phase offset there — a low-frequency
/// tail step otherwise), and any input tail beyond that frame's end is
/// appended plain after it. The appended tail is uncompressed, which
/// is the length deviation: `len / rate` to within one frame for rates
/// 0.5–2, up to ~2½ frames at the clamps (rate 0.25 comes out ~45 ms
/// short, rate 4 ~15 ms long; proportionally more of a short input: a
/// 100 ms segment at rate 2 is ~20 % long). Event
/// positions land within ~1½ frames of `pos / rate` at every length
/// (the error does not accumulate: the analysis position is fractional,
/// not hop-quantised); the start is an exact copy for the first hop.
/// Short inputs get a proportionally shorter frame; inputs under
/// [`WSOLA_MIN_WINDOW`] samples, empty input, and non-finite rates pass
/// through unchanged. Candidates are visited nearest-first at even
/// sample offsets, with a 2 % distance penalty so near-ties on periodic
/// content keep the natural continuation.
#[must_use]
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
pub(crate) fn time_stretch(samples: &[f32], rate: f64, sample_rate: u32) -> Vec<f32> {
    if samples.is_empty() || (rate - 1.0).abs() < f64::EPSILON || !rate.is_finite() {
        return samples.to_vec();
    }
    let rate = rate.clamp(0.25, 4.0);
    let default_window = ((sample_rate / 50).clamp(256, 2048) as usize) & !1;
    // A frame must fit: short inputs get a proportionally shorter one.
    let window = default_window.min((samples.len() / 2) & !1);
    if window < WSOLA_MIN_WINDOW {
        return samples.to_vec();
    }
    let hop_out = (window / 4).max(1);
    let tolerance = window / 2;
    let overlap = window - hop_out;
    let len = samples.len();
    let hann: Vec<f32> = (0..window)
        .map(|n| {
            let phase = (std::f32::consts::PI * n as f32) / (window - 1) as f32;
            (phase.sin()).powi(2)
        })
        .collect();
    let mut out: Vec<f32> = Vec::with_capacity((len as f64 / rate) as usize + window);
    // Summed window per output sample, for overlap-add normalisation
    // (real samples only, so reading zeros past the end never
    // attenuates the tail).
    let mut wsum: Vec<f32> = Vec::with_capacity(out.capacity());
    // Fractional analysis position (hop_out·rate per frame, rounded
    // per frame): no hop quantisation, so no drift accumulates over
    // long utterances. Monotonic by construction — termination is
    // guaranteed — and advances regardless of where the search lands.
    let mut expected_f = 0.0f64;
    let mut prev_frame: Option<Vec<f32>> = None;
    let mut out_pos: usize = 0;
    // Input samples covered by the last placed frame (its end, capped
    // at `len`); anything past it is appended plain below. Its start
    // and output position anchor the final-overlap crossfade.
    let mut last_frame_end = 0usize;
    let mut last_frame_start = 0usize;
    let mut last_out_pos = 0usize;
    // A frame is only placed when its whole overlap region is real
    // signal: matched on less, the last frames all reach for the same
    // final few milliseconds and paste them at successive output
    // positions (a stutter). The input tail is instead covered by the
    // last frame's contiguous continuation — uncompressed, which is
    // the one-frame length deviation documented above.
    loop {
        let expected = (expected_f.round() as usize).min(len);
        if expected + overlap > len {
            break;
        }
        let frame_start = prev_frame.as_ref().map_or(expected, |prev| {
            // Match the new frame's head against the overlap segment
            // the previous frame already placed there; candidates are
            // visited nearest-first so ties keep the natural
            // continuation.
            let reference = &prev[hop_out..hop_out + overlap];
            let lo = expected.saturating_sub(tolerance) as i64;
            let hi = (expected + tolerance).min(len - overlap) as i64;
            let centre = expected as i64;
            let mut best = centre;
            let mut best_score = f32::MIN;
            let mut visit = |cand: i64| {
                if !(lo..=hi).contains(&cand) {
                    return;
                }
                let start = usize::try_from(cand).unwrap_or(0);
                // Every candidate has a full overlap of real samples
                // (hi <= len - overlap), so a plain sum is comparable.
                let score: f32 = reference
                    .iter()
                    .zip(samples[start..].iter())
                    .map(|(r, &x)| r * x)
                    .sum();
                // A mild penalty for distance from the expected position
                // (2 % at the search edge): on periodic content every
                // period scores alike, and float noise would otherwise
                // decide — now near-ties keep the natural continuation.
                #[allow(clippy::cast_precision_loss)]
                let distance = (cand - centre).unsigned_abs() as f32 / tolerance as f32;
                // Applied to |score|: on the signed score this would be a
                // bonus for anti-correlated candidates.
                let score = score - 0.02 * distance * score.abs();
                if score > best_score {
                    best_score = score;
                    best = cand;
                }
            };
            visit(centre);
            let mut offset = 2i64;
            while offset <= tolerance as i64 {
                visit(centre + offset);
                visit(centre - offset);
                offset += 2;
            }
            usize::try_from(best).unwrap_or(0)
        });
        let mut frame = vec![0.0f32; window];
        for (i, s) in frame.iter_mut().enumerate() {
            if let Some(&v) = samples.get(frame_start + i) {
                *s = v;
            }
        }
        if out.len() < out_pos + window {
            out.resize(out_pos + window, 0.0);
            wsum.resize(out_pos + window, 0.0);
        }
        for i in 0..window {
            if frame_start + i < len {
                out[out_pos + i] += frame[i] * hann[i];
                wsum[out_pos + i] += hann[i];
            }
        }
        last_frame_end = (frame_start + window).min(len);
        last_frame_start = frame_start;
        last_out_pos = out_pos;
        prev_frame = Some(frame);
        out_pos += hop_out;
        expected_f += hop_out as f64 * rate;
    }
    // Normalise the overlap-add by the summed window so the output
    // amplitude equals the input's: four Hann windows at 75 % overlap
    // sum to ~2 in the steady state, and an un-normalised add would
    // lift the audio by +6 dB (clipping anything above -6 dBFS).
    for (o, w) in out.iter_mut().zip(&wsum) {
        if *w > 0.0 {
            *o /= *w;
        }
    }
    // Trim to the real content (no zero tail), restore the very first
    // sample (it sits at the window's zero; frame 0 is the input head).
    let content_end = wsum.iter().rposition(|w| *w > 0.0).map_or(0, |i| i + 1);
    out.truncate(content_end);
    if !out.is_empty() {
        out[0] = samples[0];
    }
    // Crossfade the final overlap to the last frame's own continuation:
    // earlier frames still contribute there with a residual phase
    // offset (a low-frequency sine steps audibly where their weight
    // runs out), so blend them out across the overlap.
    for i in 0..overlap {
        let pos = last_out_pos + i;
        if pos >= out.len() {
            break;
        }
        if let Some(&plain) = samples.get(last_frame_start + i) {
            #[allow(clippy::cast_precision_loss)]
            let alpha = i as f32 / overlap as f32;
            out[pos] = out[pos] * (1.0 - alpha) + plain * alpha;
        }
    }
    // The uncovered input tail (the last frame's search can end it up
    // to a hop before `len`): appended plain after the crossfade, so
    // the join continues the last frame's samples; the deviation is
    // the documented one.
    if last_frame_end < len {
        out.extend_from_slice(&samples[last_frame_end..len]);
    }
    out
}

/// Shortest frame the WSOLA stretch works with (samples): inputs that
/// cannot hold two of these pass through unchanged.
#[cfg(any(
    feature = "sherpaonnx",
    feature = "floravox",
    feature = "phonon",
    feature = "qwen3-local",
    feature = "omnivoice-local"
))]
const WSOLA_MIN_WINDOW: usize = 64;

/// Duration-preserving pitch shift: resample by `pitch` (the crude
/// chipmunk operation — band-flat sinc interpolation, low-passed so
/// nothing folds back as aliasing or remains as an interpolation image;
/// the 31-tap Hamming filter's transition is ~1 kHz wide, so content
/// just above the cutoff folds back at −15…−30 dB — fine for speech,
/// and for pitch < 1 the same transition attenuates the top of the
/// original band: a tone at 11 kHz on a 24 kHz voice loses ~2 dB at
/// pitch 0.75, ~6 dB at 11.5 kHz),
/// then WSOLA-stretch back by the same factor so total
/// duration — and therefore word timings — is unchanged. Pitch is
/// exact at every length the stretch can work on (no make-up
/// resampling): the decimated signal must hold two minimum frames
/// ([`WSOLA_MIN_WINDOW`] samples), i.e. inputs of roughly
/// `128 × pitch` samples or more (~11 ms at pitch 2, 24 kHz). Below
/// that floor the stretch passes the decimated blip through and the
/// exact-length resize zero-pads it — length preserved, most of the
/// tail silence. Always
/// returns exactly `samples.len()` samples: the stretch lands within a
/// frame of the ideal length and the difference is padded/truncated —
/// pitch-up leaves up to `overlap × (pitch − 1)` of trailing silence
/// (~15 ms at 2.0, ~45 ms at the 4.0 clamp; nothing is lost), pitch-down
/// cuts that much duplicated tail. Event positions stay within ~1½
/// stretch frames (~20-30 ms) of the original for pitch up to ~2.5 and
/// up to ~3 frames at the 4.0 clamp — a constant offset that does not
/// grow with length. No-op copy at pitch 1.0; empty input and
/// non-finite pitch pass through.
#[cfg(any(
    feature = "sherpaonnx",
    feature = "floravox",
    feature = "qwen3-local",
    feature = "omnivoice-local"
))]
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub(crate) fn pitch_shift(samples: &[f32], pitch: f64, sample_rate: u32) -> Vec<f32> {
    if samples.is_empty() || (pitch - 1.0).abs() < f64::EPSILON || !pitch.is_finite() {
        return samples.to_vec();
    }
    let pitch = pitch.clamp(0.25, 4.0);
    // Anti-aliasing: without a low-pass, decimation folds everything
    // above fs/(2·pitch) back into the band (audible on 16 kHz voices
    // from pitch 1.5 up), so that is the cutoff before decimating.
    // For pitch < 1 the interpolation leaves images above the original
    // band, which after upsampling ends at `pitch` times the new
    // Nyquist — so THAT is the cutoff afterwards (1/pitch would be
    // above Nyquist: the windowed sinc then wraps and boosts the top
    // octave instead of filtering anything).
    let decimated_len = ((samples.len() as f64) / pitch).round().max(1.0) as usize;
    let resampled = if pitch > 1.0 {
        resample(&low_pass(samples, 1.0 / pitch), decimated_len)
    } else {
        low_pass(&resample(samples, decimated_len), pitch)
    };
    let mut shifted = time_stretch(&resampled, 1.0 / pitch, sample_rate);
    // Fit to the exact input length by padding/truncating — NOT by
    // resampling: a make-up resample pulls the pitch back toward 1,
    // audibly so on short segments (a 100 ms segment at pitch 2 came
    // out 3 semitones flat). The stretch lands within a frame of the
    // ideal length: its final frame cannot be compressed, so pitch-up
    // leaves up to overlap × (pitch − 1) of trailing silence (nothing lost) and
    // pitch-down duplicates that much uncompressed tail (cut here).
    shifted.resize(samples.len(), 0.0);
    shifted
}

/// Resample mono f32 samples to exactly `out_len` samples with a
/// 24-tap Blackman-windowed-sinc interpolator: flat to within 0.1 dB
/// up to ~0.42 cycles/sample, where linear interpolation already loses
/// 4 dB and a cubic 2.5 dB (a dull top end on every pitch shift).
/// Weights are normalised per sample (unity at DC); edges are clamped.
#[cfg(any(
    feature = "sherpaonnx",
    feature = "floravox",
    feature = "qwen3-local",
    feature = "omnivoice-local"
))]
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn resample(samples: &[f32], out_len: usize) -> Vec<f32> {
    const TAPS: i64 = 24;
    if samples.is_empty() || out_len == 0 {
        return Vec::new();
    }
    if out_len == samples.len() {
        return samples.to_vec();
    }
    let last = (samples.len() - 1) as i64;
    let at = |i: i64| samples[usize::try_from(i.clamp(0, last)).unwrap_or(0)];
    let step = samples.len() as f64 / out_len as f64;
    (0..out_len)
        .map(|k| {
            let idx = k as f64 * step;
            let i = idx.floor() as i64;
            let frac = idx - i as f64;
            let (mut acc, mut wsum) = (0.0f64, 0.0f64);
            for m in -(TAPS / 2) + 1..=TAPS / 2 {
                // Offset from the sample being read, in input samples.
                let x = m as f64 - frac;
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let w = 2.0 * std::f64::consts::PI * (x + TAPS as f64 / 2.0) / TAPS as f64;
                let window = 0.42 - 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                let weight = sinc * window;
                acc += weight * f64::from(at(i + m));
                wsum += weight;
            }
            (acc / wsum) as f32
        })
        .collect()
}

/// 31-tap Hamming-windowed-sinc low-pass; `cutoff` is relative to the
/// sample rate's Nyquist (0..1). Unity gain at DC, edges replicated
/// (no fade-in/out).
#[cfg(any(
    feature = "sherpaonnx",
    feature = "floravox",
    feature = "qwen3-local",
    feature = "omnivoice-local"
))]
#[must_use]
#[allow(clippy::cast_precision_loss)]
fn low_pass(samples: &[f32], cutoff: f64) -> Vec<f32> {
    const TAPS: usize = 31;
    let mid = (TAPS - 1) / 2;
    let mut kernel = [0.0f64; TAPS];
    for (n, k) in kernel.iter_mut().enumerate() {
        let x = n as f64 - mid as f64;
        let sinc = if n == mid {
            cutoff
        } else {
            // Cutoff relative to Nyquist: f_c = cutoff / 2 cycles per
            // sample, so h = 2 f_c sinc(2 f_c x) = sin(pi cutoff x)/(pi x).
            (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
        };
        let window =
            0.54 - 0.46 * (2.0 * std::f64::consts::PI * n as f64 / (TAPS - 1) as f64).cos();
        *k = sinc * window;
    }
    let gain: f64 = kernel.iter().sum();
    for k in &mut kernel {
        *k /= gain;
    }
    let last = samples.len().saturating_sub(1) as i64;
    samples
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let mut acc = 0.0f64;
            for (n, &k) in kernel.iter().enumerate() {
                let j = (i as i64 + n as i64 - mid as i64).clamp(0, last);
                acc += k * f64::from(samples[j as usize]);
            }
            acc as f32
        })
        .collect()
}

/// Apply an f32-sample transform to a PCM16 LE byte buffer and
/// re-encode as PCM16 LE with the engines' usual encoder (an odd
/// trailing byte, if any, is dropped).
#[cfg(any(feature = "qwen3-local", feature = "omnivoice-local"))]
#[allow(clippy::cast_possible_truncation)]
fn transform_pcm16(pcm: &[u8], transform: impl FnOnce(&[f32]) -> Vec<f32>) -> Vec<u8> {
    let samples: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
        .collect();
    let out = transform(&samples);
    let mut bytes = Vec::with_capacity(out.len() * 2);
    for s in out {
        // 32767-scaled like the engines' PCM16 paths (rounded, as
        // floravox's encoder does; the others truncate — a 1-LSB
        // difference), so a shifted utterance has the level of an
        // unshifted one.
        let v = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// [`pitch_shift`] over a PCM16 LE byte buffer: output length equals
/// input length (exact copy at pitch 1.0).
#[cfg(any(feature = "qwen3-local", feature = "omnivoice-local"))]
#[must_use]
pub(crate) fn pitch_shift_pcm16(pcm: &[u8], pitch: f32, sample_rate: u32) -> Vec<u8> {
    if (pitch - 1.0).abs() <= f32::EPSILON || !pitch.is_finite() {
        return pcm.to_vec();
    }
    transform_pcm16(pcm, |samples| {
        pitch_shift(samples, f64::from(pitch), sample_rate)
    })
}

/// [`time_stretch`] over a PCM16 LE byte buffer: output length scales
/// with ~1/rate (exact copy at rate 1.0).
#[cfg(feature = "qwen3-local")]
#[must_use]
pub(crate) fn time_stretch_pcm16(pcm: &[u8], rate: f32, sample_rate: u32) -> Vec<u8> {
    if (rate - 1.0).abs() <= f32::EPSILON || !rate.is_finite() {
        return pcm.to_vec();
    }
    transform_pcm16(pcm, |samples| {
        time_stretch(samples, f64::from(rate), sample_rate)
    })
}

/// Encode an utterance as 16-bit mono PCM in a RIFF/WAVE container.
#[cfg(any(
    feature = "cloud",
    feature = "sherpaonnx",
    feature = "espeak-ng",
    feature = "phonon"
))]
pub(crate) fn pcm16_mono_to_wav(pcm: &[u8], sample_rate: Option<u32>) -> TtsResult<Vec<u8>> {
    let byte_rate = sample_rate
        .filter(|rate| *rate > 0)
        .and_then(|rate| rate.checked_mul(2))
        .ok_or_else(|| TtsError("Synthesis did not report a valid audio sample rate".into()))?;
    if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
        return Err(TtsError(
            "Synthesis did not return complete PCM16 samples".into(),
        ));
    }
    let data_len = u32::try_from(pcm.len())
        .ok()
        .filter(|len| *len <= u32::MAX - 36)
        .ok_or_else(|| TtsError("Synthesized audio exceeds the WAV size limit".into()))?;

    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&(byte_rate / 2).to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block alignment
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    Ok(wav)
}

/// The delivery-relevant shape of one request, for
/// [`TtsEngine::streams_at`] (#237): what the host registered and the
/// rate/pitch it will ask for.
#[derive(Debug, Clone, Copy)]
pub struct RequestShape<'a> {
    /// Speed multiplier the request will use.
    pub rate: f32,
    /// Pitch multiplier the request will use.
    pub pitch: f32,
    /// The request's voice string.
    pub voice: Option<&'a str>,
    /// An audio callback is registered on the context.
    pub wants_audio: bool,
    /// A boundary callback is registered on the context.
    pub wants_boundaries: bool,
}

/// Trait that every TTS engine must implement.
///
/// Mirrors Swift's `TTSClient` protocol.
#[allow(clippy::missing_errors_doc)]
pub trait TtsEngine: Send + Sync + fmt::Debug {
    /// Start speaking `text` asynchronously.
    #[allow(clippy::too_many_arguments)]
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
    ) -> TtsResult<()>;

    /// Speak with full [`SpeakOptions`], matching Swift's `speak(_:options:)`.
    fn speak_with_options(
        &self,
        text: &str,
        options: Option<&SpeakOptions>,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()> {
        let opts = options.cloned().unwrap_or_default();
        self.speak(
            text,
            opts.voice.as_deref(),
            opts.effective_rate(),
            opts.effective_pitch(),
            opts.effective_volume(),
            on_audio,
            on_boundary,
            on_mark,
        )
    }

    /// Speak `text` synchronously, blocking until synthesis completes.
    #[allow(clippy::too_many_arguments)]
    fn speak_sync(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
        on_audio: Option<OnAudioCallback>,
        on_boundary: Option<OnBoundaryCallback>,
        on_mark: Option<OnMarkCallback>,
    ) -> TtsResult<()>;

    /// Stop any in-progress speech.
    fn stop(&self) -> TtsResult<()>;

    /// Pause speech (default: no-op, engines may override).
    fn pause(&self) -> TtsResult<()> {
        Ok(())
    }

    /// Resume speech (default: no-op, engines may override).
    fn resume(&self) -> TtsResult<()> {
        Ok(())
    }

    /// List available voices for this engine.
    fn get_voices(&self) -> TtsResult<Vec<Voice>>;

    /// Return the unique identifier of this engine (e.g. `"system"`, `"sherpaonnx"`).
    fn engine_id(&self) -> &'static str;

    /// Whether a request with this shape hands audio to `on_audio` while
    /// it is being synthesised, rather than only once the whole
    /// utterance is finished (#237).
    ///
    /// Engines that apply rate or pitch to finished audio (a
    /// whole-buffer WSOLA stretch or shift), that deliver one buffer at
    /// the end, that deliver a single JSON document, or that play to an
    /// OS voice and never invoke `on_audio`, answer `false`. A host with
    /// a no-audio watchdog (macOS kills a speech request that has
    /// produced no audio for ten seconds) can then split its text
    /// without knowing each engine's rule. The request's text is not
    /// visible here, so shapes an engine batches anyway (qwen3-local
    /// SSML with `<break>`) are not reflected. Default: `false` — every
    /// engine answers explicitly.
    fn streams_at(&self, _request: RequestShape<'_>) -> bool {
        false
    }

    /// Sample rate in Hz of the PCM16 mono audio this engine delivers —
    /// what `on_audio` receives and `synth_to_bytes` returns — so a host
    /// can size its output (an audio unit's input bus, a converter)
    /// before the first request (#244: a host that sized its converter
    /// from a catalogue value played 22.05 kHz voices as 16 kHz).
    ///
    /// A local-model engine answers with the model's own rate: sherpa-onnx
    /// reports the loaded model's rate once it is loaded and its registry
    /// value before that; phonon, pocket, omnivoice-local, qwen3-local and
    /// espeak-ng are fixed-rate engines (24 000, except espeak-ng at
    /// 22 050). `0` means the engine cannot say in advance — the default,
    /// what cloud engines answer (they deliver whatever the provider
    /// returns) and what floravox answers (its rate is a property of the
    /// voice picked per request). `synth_to_wav` writes the same rate into
    /// its header, which is authoritative either way.
    fn output_sample_rate(&self) -> u32 {
        0
    }

    /// Check whether the configured credentials are valid.
    /// Default: attempt to fetch voices as a validation.
    fn check_credentials(&self) -> TtsResult<bool> {
        match self.get_voices() {
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    /// Credential verification with an explicit "unverified" state
    /// (GH #69).
    ///
    /// [`Self::check_credentials`] cannot express the difference
    /// between "the provider accepted the key" and "we never actually
    /// authenticated" — enumerating a static catalog proves nothing.
    /// This tristate does:
    ///
    /// * [`CredentialCheck::Verified`] — an authenticated round-trip
    ///   (or local engine setup) succeeded.
    /// * [`CredentialCheck::Rejected`] — the provider refused the
    ///   credentials; the user must fix them.
    /// * [`CredentialCheck::Unverified`] — no authenticated check is
    ///   possible (static catalog, no credentials, offline engine).
    ///
    /// `Err` means the check itself failed (e.g. network) — retryable,
    /// distinct from a rejection.
    fn check_credentials_status(&self) -> TtsResult<CredentialCheck> {
        let _ = self.check_credentials()?;
        Ok(CredentialCheck::Unverified)
    }

    /// Synthesize text to audio bytes (full buffer, no playback).
    /// Mirrors Swift's `synthToBytes(_:options:)`.
    fn synth_to_bytes(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<Vec<u8>> {
        let mut buf = Vec::new();
        self.speak(
            text,
            voice,
            rate,
            pitch,
            volume,
            Some(&mut |chunk: &[u8]| {
                buf.extend_from_slice(chunk);
            }),
            None,
            None,
        )?;
        Ok(buf)
    }

    /// Synthesize a complete WAV file without starting playback.
    ///
    /// Engines that can report the actual audio format override this method.
    fn synth_to_wav(
        &self,
        _text: &str,
        _voice: Option<&str>,
        _rate: f32,
        _pitch: f32,
        _volume: f32,
    ) -> TtsResult<Vec<u8>> {
        Err(TtsError(format!(
            "WAV synthesis is not supported by engine '{}'",
            self.engine_id()
        )))
    }

    /// Synthesize with [`SpeakOptions`].
    fn synth_to_bytes_with_options(
        &self,
        text: &str,
        options: Option<&SpeakOptions>,
    ) -> TtsResult<Vec<u8>> {
        let opts = options.cloned().unwrap_or_default();
        self.synth_to_bytes(
            text,
            opts.voice.as_deref(),
            opts.effective_rate(),
            opts.effective_pitch(),
            opts.effective_volume(),
        )
    }

    /// Synthesize text and return word boundary information.
    fn synth_with_boundaries(
        &self,
        text: &str,
        voice: Option<&str>,
        rate: f32,
        pitch: f32,
        volume: f32,
    ) -> TtsResult<(Vec<u8>, Vec<WordBoundary>)> {
        let audio = self.synth_to_bytes(text, voice, rate, pitch, volume)?;
        let boundaries = estimate_word_boundaries(text);
        Ok((audio, boundaries))
    }
}

/// Estimate word boundaries using word-length-adjusted timing with an
/// inter-sentence pause. Originally mirroring Swift's
/// `WordTimingEstimator`, since extended (sentence gaps) beyond it.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn estimate_word_boundaries(text: &str) -> Vec<WordBoundary> {
    estimate_word_boundaries_with_wpm(text, 150.0)
}

/// Estimate word boundaries with configurable words per minute.
/// Abbreviation caveat: token-level detection means "Mr." / "e.g." also
/// get the sentence gap — an accepted trade-off for an estimator.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn estimate_word_boundaries_with_wpm(text: &str, words_per_minute: f64) -> Vec<WordBoundary> {
    // Weighted model: per-word duration tracks syllable count (a far
    // better duration proxy than character length — "strength" is one
    // syllable, "audio" is three), plus tiered pauses after punctuation.
    // Calibration: average English ≈ 1.55 syllables/word, so
    // ms_per_syllable = 60_000 / (wpm × 1.55) reproduces the old wpm.
    // Sentence gap stays a flat 350 ms (existing estimator contract —
    // inline punctuation gets no gap here; the tiered beat model lives
    // in weighted_boundaries_scaled where a real duration is known).
    const SENTENCE_GAP_MS: u64 = 350;

    #[allow(clippy::cast_precision_loss)]
    let ms_per_syllable = 60_000.0 / (words_per_minute * 1.55);

    let words: Vec<&str> = text.split_whitespace().filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }

    let mut boundaries: Vec<WordBoundary> = Vec::with_capacity(words.len());
    let mut current_ms: u64 = 0;

    for (i, word) in words.iter().enumerate() {
        if i > 0 && ends_sentence(words[i - 1]) {
            current_ms += SENTENCE_GAP_MS;
        }
        let duration = ((word_weight(word) * ms_per_syllable) as u64).max(1);
        boundaries.push(WordBoundary {
            text: (*word).to_string(),
            offset: current_ms,
            duration,
            estimated: true,
        });
        current_ms += duration;
    }

    boundaries
}

/// Rough syllable count for duration weighting: contiguous vowel groups
/// (English-centric), every digit spoken individually, minimum one.
#[must_use]
pub fn syllable_count(word: &str) -> usize {
    let mut count = 0usize;
    let mut in_vowel_run = false;
    for ch in word.chars() {
        if ch.is_ascii_digit() {
            // digits read individually ("2026" -> four syllables)
            count += 1;
            in_vowel_run = false;
        } else {
            let vowel = matches!(ch.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
            if vowel && !in_vowel_run {
                count += 1;
            }
            in_vowel_run = vowel;
        }
    }
    count.max(1)
}

/// Duration weight of a word in syllable-equivalents: syllables plus a
/// small constant for onsets/codas so "a" is not zero-length.
#[must_use]
pub fn word_weight(word: &str) -> f64 {
    let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
    f64::from(syllable_count(bare) as u32) + 0.3
}

/// Pause weight AFTER a word, in syllable-equivalents, from its trailing
/// punctuation. Sentence ends breathe longest; commas/semicolons beat.
#[must_use]
pub fn trailing_pause_weight(word: &str) -> f64 {
    // look past closing quotes/brackets, like ends_sentence()
    let trimmed = word
        .trim_end()
        .trim_end_matches(['"', '\'', '”', '’', ')', ']', '»']);
    let Some(last) = trimmed.chars().last() else {
        return 0.0;
    };
    match last {
        '.' | '!' | '?' | '…' => 1.4, // sentence breathe (≥ the 350 ms gap)
        ';' | ':' | '—' | '–' => 0.75,
        ',' => 0.55,
        _ => 0.0,
    }
}

/// Word boundaries with RELATIVE durations mapped onto a known total
/// duration (engines that know the audio length but not per-word times —
/// e.g. qwen3-local). The word shape comes from the syllable/pause
/// weights; the timeline is linearly rescaled so the last word ends
/// exactly at `total_secs`. Offsets/durations are absolute seconds.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn weighted_boundaries_scaled(text: &str, total_secs: f32) -> Vec<WordBoundary> {
    let words: Vec<&str> = text.split_whitespace().filter(|w| !w.is_empty()).collect();
    if words.is_empty() || total_secs <= 0.0 {
        return Vec::new();
    }

    // cumulative weight marks: word i occupies (after_i - before_i)
    let mut before: Vec<f64> = Vec::with_capacity(words.len());
    let mut after: Vec<f64> = Vec::with_capacity(words.len());
    let mut cum = 0.0f64;
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            cum += trailing_pause_weight(words[i - 1]);
        }
        before.push(cum);
        cum += word_weight(word);
        after.push(cum);
    }
    let total_w = cum.max(1e-9);

    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            let start = f64::from(total_secs) * before[i] / total_w;
            let end = f64::from(total_secs) * after[i] / total_w;
            WordBoundary {
                text: (*word).to_string(),
                offset: (start * 1000.0) as u64,
                duration: (((end - start) * 1000.0) as u64).max(1),
                estimated: true,
            }
        })
        .collect()
}

/// Whether `word` ends a sentence for estimation purposes: terminal
/// sentence punctuation (possibly before a closing quote or bracket).
/// Semicolons, colons and commas stay inline — they read as short beats,
/// not sentence breaks.
fn ends_sentence(word: &str) -> bool {
    let trimmed = word.trim_end_matches(['"', '\'', ')', ']', '”', '’']);
    trimmed.ends_with('.')
        || trimmed.ends_with('!')
        || trimmed.ends_with('?')
        || trimmed.ends_with('…')
}

/// Byte spans of the sentences in `text`: the unit sherpa-onnx synthesises
/// in one batch (the wrapper sets its `max_num_sentences` to 1).
///
/// A sentence ends at `. ! ? ; :` or a line break. A `.` between two digits
/// is a decimal or thousands separator, not an end ("1.5", "3.500"), and a
/// span with no letter or digit in it is dropped ("...", a blank line). The
/// synthesising front-end and the word-boundary estimates both use this, so
/// the words of a span are the words of a batch.
#[must_use]
pub fn sentence_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0;
    let mut has_word_char = false;
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        let between_digits =
            prev.is_some_and(|p| p.is_ascii_digit()) && next.is_some_and(|n| n.is_ascii_digit());
        let is_end = match ch {
            '.' if between_digits => false,
            '.' | '!' | '?' | ';' | ':' | '\n' | '\r' | '。' | '！' | '？' | '；' | '：' => {
                true
            }
            _ => false,
        };
        let end = i + ch.len_utf8();
        has_word_char |= ch.is_alphanumeric();
        if is_end {
            if has_word_char {
                spans.push((start, end));
            }
            start = end;
            has_word_char = false;
        }
        prev = Some(ch);
    }
    if has_word_char {
        spans.push((start, text.len()));
    }
    spans
}

#[cfg(test)]
mod tests {
    #[test]
    fn estimator_adds_sentence_gap_between_sentences() {
        let b = estimate_word_boundaries("One. Two words here.");
        assert_eq!(b.len(), 4);
        assert_eq!(b[0].offset, 0);
        // Without a gap, word 2 would start exactly after word 1's
        // duration; with it, at least SENTENCE_GAP_MS later.
        assert!(b[1].offset >= b[0].offset + b[0].duration + 350);
        // No gap inside the second sentence (word 3 follows word 2
        // directly).
        assert_eq!(b[2].offset, b[1].offset + b[1].duration);
    }

    #[test]
    fn estimator_no_gap_without_sentence_punctuation() {
        let b = estimate_word_boundaries("one two three");
        for w in b.windows(2) {
            assert_eq!(w[1].offset, w[0].offset + w[0].duration);
        }
    }

    #[test]
    fn estimator_gap_applies_before_closing_quote() {
        let b = estimate_word_boundaries("He said \"stop.\" Then left.");
        // "Then" follows the quoted sentence end: gap applied.
        let then = &b[3];
        let stop = &b[2];
        assert!(then.offset >= stop.offset + stop.duration + 350);
    }

    #[test]
    fn estimator_inline_punctuation_gets_no_gap() {
        let b = estimate_word_boundaries("first, second; third:");
        for w in b.windows(2) {
            assert_eq!(w[1].offset, w[0].offset + w[0].duration);
        }
    }

    #[test]
    fn sentence_spans_end_at_terminal_punctuation_and_line_breaks() {
        assert_eq!(
            sentence_spans("One. Two words here!"),
            vec![(0, 4), (4, 20)]
        );
        assert_eq!(
            sentence_spans("First line\nsecond: third; fourth"),
            vec![(0, 11), (11, 18), (18, 25), (25, 32)]
        );
        // CJK terminators split too (#231 frontend batching)
        assert_eq!(
            sentence_spans("你好世界。今天天气。"),
            vec![(0, 15), (15, 30)]
        );
    }

    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn sine(freq: f64, sr: u32, secs: f64) -> Vec<f32> {
        let n = (f64::from(sr) * secs) as usize;
        (0..n)
            .map(|i| {
                let phase = 2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(sr);
                phase.sin() as f32
            })
            .collect()
    }

    /// Silence carrying 20 ms bursts of a 1 kHz sine at the given
    /// input positions — event markers whose travel through a stretch
    /// or shift can be measured.
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn burst_markers(len: usize, sr: u32, positions: &[usize]) -> Vec<f32> {
        let burst = sr as usize / 50;
        let mut v = vec![0.0f32; len];
        for &p in positions {
            for (i, slot) in v.iter_mut().enumerate().take((p + burst).min(len)) {
                if i >= p {
                    let phase = 2.0 * std::f64::consts::PI * 1000.0 * i as f64 / f64::from(sr);
                    *slot = phase.sin() as f32;
                }
            }
        }
        v
    }

    /// Runs of samples above `thresh`, merging gaps shorter than `gap`:
    /// one `(start, end)` per burst.
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn runs(samples: &[f32], thresh: f32, gap: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < samples.len() {
            if samples[i].abs() > thresh {
                let start = i;
                let mut end = i;
                while i < samples.len() && (samples[i].abs() > thresh || i - end < gap) {
                    if samples[i].abs() > thresh {
                        end = i;
                    }
                    i += 1;
                }
                out.push((start, end + 1));
            } else {
                i += 1;
            }
        }
        out
    }

    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn estimated_freq(samples: &[f32], sr: u32) -> f64 {
        // Zero-crossing rate over the steady middle half.
        let mid = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let crossings = mid
            .windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count();
        #[allow(clippy::cast_precision_loss)]
        let secs = mid.len() as f64 / f64::from(sr);
        crossings as f64 / (2.0 * secs)
    }

    /// Peak amplitude over the steady middle half (the overlap-add
    /// must preserve it: an un-normalised add lifted output by +6 dB).
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn peak(samples: &[f32]) -> f32 {
        samples[samples.len() / 4..samples.len() * 3 / 4]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()))
    }

    /// Largest sample-to-sample step anywhere in the signal — a
    /// discontinuity at a frame join shows up here as a step far above
    /// the slope of the underlying wave.
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn max_step(samples: &[f32]) -> f32 {
        samples
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max)
    }

    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn window_samples(sr: u32) -> usize {
        ((sr / 50).clamp(256, 2048) as usize) & !1
    }

    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn time_stretch_scales_duration_keeps_pitch() {
        let sr = 22_050;
        let input = sine(200.0, sr, 1.0);
        let faster = time_stretch(&input, 2.0, sr);
        assert!(
            (faster.len() as f64 / f64::from(sr) - 0.5).abs() < 0.03,
            "2x stretch len {}",
            faster.len()
        );
        assert!((estimated_freq(&faster, sr) - 200.0).abs() < 15.0);
        // Amplitude is preserved (normalised overlap-add).
        assert!(
            (peak(&faster) - 1.0).abs() < 0.1,
            "stretched peak {}",
            peak(&faster)
        );
        // No click anywhere: the wave's own slope (a 200 Hz sine at
        // this rate steps <= ~0.057/sample) bounds every step,
        // including the joins between frames.
        assert!(
            max_step(&faster) < max_step(&input) * 2.0,
            "stretch introduces a discontinuity: step {} vs input {}",
            max_step(&faster),
            max_step(&input)
        );
        let slower = time_stretch(&input, 0.5, sr);
        assert!(
            (slower.len() as f64 / f64::from(sr) - 2.0).abs() < 0.06,
            "0.5x stretch len {}",
            slower.len()
        );
        assert!((estimated_freq(&slower, sr) - 200.0).abs() < 15.0);
        assert!(
            (peak(&slower) - 1.0).abs() < 0.1,
            "stretched peak {}",
            peak(&slower)
        );
        assert!(
            max_step(&slower) < max_step(&input) * 2.0,
            "slow stretch introduces a discontinuity: step {}",
            max_step(&slower)
        );
        // Identity + silence + tiny input pass through.
        assert_eq!(time_stretch(&input, 1.0, sr), input);
        let silence = vec![0.0f32; sr as usize];
        assert!(time_stretch(&silence, 1.7, sr).iter().all(|s| *s == 0.0));
        let tiny = vec![0.5f32; 100];
        assert_eq!(time_stretch(&tiny, 2.0, sr), tiny);
    }

    /// Events keep their place through a stretch: every burst lands
    /// within 1½ frames of `pos / rate`, the error does not grow with
    /// the utterance (no hop-quantisation drift), the length is
    /// `len / rate` to within a frame, and the last burst runs to the
    /// very end — nothing is cut off. Measured over two sample rates,
    /// six rates and 1 s / 5 s / 10 s.
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn time_stretch_maps_positions_without_drift() {
        for sr in [22_050u32, 24_000] {
            let bound = window_samples(sr) * 3 / 2;
            // Full rate grid at 1 s; subsets at 5 s/10 s — drift is a
            // length property, and the long cases are the expensive
            // ones under coverage instrumentation.
            for (secs, rates) in [
                (1usize, &[0.5f64, 0.667, 1.3, 1.5, 2.0, 4.0][..]),
                (5, &[0.5, 1.5, 4.0][..]),
                (10, &[0.5, 2.0][..]),
            ] {
                let len = secs * sr as usize;
                let burst = sr as usize / 50;
                let positions = [0, len / 4, len / 2, 3 * len / 4, len - burst];
                let input = burst_markers(len, sr, &positions);
                for &rate in rates {
                    let out = time_stretch(&input, rate, sr);
                    let ideal = (len as f64 / rate).round() as usize;
                    assert!(
                        out.len().abs_diff(ideal) <= bound + window_samples(sr),
                        "sr {sr} {secs}s rate {rate}: len {} vs ideal {ideal}",
                        out.len()
                    );
                    let found = runs(&out, 0.2, sr as usize / 100);
                    assert_eq!(
                        found.len(),
                        positions.len(),
                        "sr {sr} {secs}s rate {rate}: every burst survives"
                    );
                    for ((start, end), &p) in found.iter().zip(&positions) {
                        let want = (p as f64 / rate).round() as usize;
                        assert!(
                            start.abs_diff(want) <= bound,
                            "sr {sr} {secs}s rate {rate}: burst at {p} -> {start}, want {want} (±{bound})"
                        );
                        // Nothing cut off at the tail: the last burst
                        // runs to the output end at its stretched length.
                        if p == len - burst {
                            assert_eq!(end, &out.len(), "tail burst runs to the end");
                            let want = (burst as f64 / rate).round() as usize;
                            assert!(
                                (end - start).abs_diff(want) <= window_samples(sr),
                                "tail burst keeps its stretched length: {} vs {want}",
                                end - start
                            );
                        }
                    }
                }
            }
        }
        // The clamps: length stays within ~2½ frames of ideal (rate
        // 0.25 comes out ~45 ms short — its final frame cannot be
        // compressed — rate 4 ~15 ms long).
        for sr in [22_050u32, 24_000] {
            let len = sr as usize;
            let input = sine(200.0, sr, 1.0);
            for (rate, clamped) in [(0.1f64, 0.25), (10.0, 4.0)] {
                let out = time_stretch(&input, rate, sr);
                let ideal = (len as f64 / clamped).round() as usize;
                assert!(
                    out.len().abs_diff(ideal) <= window_samples(sr) * 3,
                    "sr {sr} rate {rate}: {} vs ideal {ideal}",
                    out.len()
                );
            }
        }
    }

    /// No step near the end of a low-frequency stretch: earlier
    /// frames overlapping the last frame's tail with a residual phase
    /// offset used to step audibly there (0.14 full-scale on a 60 Hz
    /// sine at rate 0.25). The final overlap crossfades to the last
    /// frame's own continuation.
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn time_stretch_tail_has_no_low_frequency_step() {
        let sr = 24_000u32;
        for freq in [60.0f64, 80.0] {
            let input = sine(freq, sr, 1.0);
            let in_step = max_step(&input);
            for rate in [0.25f64, 0.5, 1.3] {
                let out = time_stretch(&input, rate, sr);
                let tail = &out[out.len() * 9 / 10..];
                assert!(
                    max_step(tail) < in_step * 3.0,
                    "{freq} Hz rate {rate}: tail step {} vs input slope {in_step}",
                    max_step(tail)
                );
                assert!(
                    max_step(&out) < in_step * 3.0,
                    "{freq} Hz rate {rate}: step {} vs input slope {in_step}",
                    max_step(&out)
                );
            }
        }
    }

    /// Short inputs still scale: a frame is fitted to the input, and
    /// the result is within a frame of the ideal (the final frame
    /// cannot be compressed). Inputs too short to hold two minimum
    /// frames pass through.
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn time_stretch_scales_short_inputs() {
        let sr = 22_050u32;
        let window = window_samples(sr);
        for ms in [20usize, 50, 100, 300, 500] {
            let len = sr as usize * ms / 1000;
            let input = sine(200.0, sr, ms as f64 / 1000.0);
            assert_eq!(input.len(), len);
            for rate in [2.0f64, 4.0] {
                let out = time_stretch(&input, rate, sr);
                let ideal = (len as f64 / rate).round() as usize;
                assert!(
                    out.len() < input.len(),
                    "{ms}ms rate {rate}: must get shorter ({} vs {len})",
                    out.len()
                );
                assert!(
                    // ±1½ frames: the final frame plus the plain tail
                    // appended after it (see time_stretch docs).
                    out.len().abs_diff(ideal) <= window * 3 / 2,
                    "{ms}ms rate {rate}: {} vs ideal {ideal} (±{})",
                    out.len(),
                    window * 3 / 2
                );
            }
        }
        // One default frame: the frame shrinks to fit, so rate applies
        // (regression: this used to come out identical at every rate).
        let one = sine(200.0, sr, window as f64 / f64::from(sr));
        assert!(time_stretch(&one, 2.0, sr).len() < one.len());
        assert!(time_stretch(&one, 0.5, sr).len() > one.len());
        // Too short to stretch: unchanged.
        let blip = vec![0.5f32; WSOLA_MIN_WINDOW - 1];
        assert_eq!(time_stretch(&blip, 2.0, sr), blip);
    }

    /// The input tail is never dropped: a distinct marker in the last
    /// 60 samples of white noise survives every rate (the last frame's
    /// searched start can leave up to a hop of input uncovered, which
    /// is appended plain — regression test).
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "phonon",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn time_stretch_never_drops_the_tail() {
        let sr = 22_050u32;
        // Deterministic white noise (LCG).
        let mut state = 0x1234_5678u32;
        let mut input: Vec<f32> = (0..sr as usize / 2)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                #[allow(clippy::cast_precision_loss)]
                let v = (state >> 9) as f32 / 8_388_608.0 - 1.0;
                v
            })
            .collect();
        let marker_start = input.len() - 60;
        for (i, s) in input[marker_start..].iter_mut().enumerate() {
            *s = if i % 2 == 0 { 0.9 } else { -0.9 };
        }
        let marker = &input[marker_start..];
        for rate in [0.5f64, 0.75, 1.3, 2.0, 4.0] {
            let out = time_stretch(&input, rate, sr);
            // Best correlation of the marker against any output window.
            let mut best = f32::MIN;
            for w in out.windows(marker.len()) {
                let dot: f32 = w.iter().zip(marker.iter()).map(|(a, b)| a * b).sum();
                let na: f32 = w.iter().map(|a| a * a).sum::<f32>().sqrt();
                let nb: f32 = marker.iter().map(|b| b * b).sum::<f32>().sqrt();
                best = best.max(dot / (na * nb));
            }
            assert!(
                best > 0.9,
                "rate {rate}: tail marker survives (best correlation {best:.3})"
            );
        }
    }

    /// Clamps and guards: rates/pitches beyond [0.25, 4] behave as the
    /// clamp; non-finite values are a no-op copy (a NaN rate would
    /// otherwise produce a 100x buffer, a NaN pitch all zeros).
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    fn stretch_and_shift_clamp_and_guard() {
        let sr = 22_050u32;
        let input = sine(200.0, sr, 0.5);
        assert_eq!(
            time_stretch(&input, 0.1, sr),
            time_stretch(&input, 0.25, sr)
        );
        assert_eq!(
            time_stretch(&input, 10.0, sr),
            time_stretch(&input, 4.0, sr)
        );
        assert_eq!(
            time_stretch(&input, f64::INFINITY, sr),
            input,
            "non-finite is a no-op copy, like NaN"
        );
        assert_eq!(time_stretch(&input, f64::NAN, sr), input);
        assert_eq!(time_stretch(&[], 2.0, sr), Vec::<f32>::new());
        assert_eq!(pitch_shift(&input, 10.0, sr), pitch_shift(&input, 4.0, sr));
        assert_eq!(pitch_shift(&input, f64::NAN, sr), input);
        assert_eq!(pitch_shift(&[], 1.5, sr), Vec::<f32>::new());
    }

    /// Pitch keeps every event within 1½ frames of its place at every
    /// length (constant error, no drift), returns exactly the input
    /// length with the last burst whole, and preserves amplitude. At
    /// the 4.0 clamp (two octaves up) only the length and level are
    /// claimed: positions there drift up to ~3 frames.
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn pitch_shift_keeps_positions_and_length() {
        for sr in [22_050u32, 24_000] {
            let bound = window_samples(sr) * 3 / 2;
            for (secs, pitches) in [
                (1usize, &[0.25f64, 0.5, 1.3, 1.5, 2.0][..]),
                (5, &[0.5, 1.3, 2.0][..]),
                (10, &[1.3, 2.0][..]),
            ] {
                let len = secs * sr as usize;
                let burst = sr as usize / 50;
                let positions = [0, len / 4, len / 2, 3 * len / 4, len - burst];
                let input = burst_markers(len, sr, &positions);
                for &pitch in pitches {
                    let out = pitch_shift(&input, pitch, sr);
                    assert_eq!(
                        out.len(),
                        len,
                        "exact length (sr {sr} {secs}s pitch {pitch})"
                    );
                    let found = runs(&out, 0.2, sr as usize / 100);
                    assert_eq!(
                        found.len(),
                        positions.len(),
                        "sr {sr} {secs}s pitch {pitch}: every burst survives: {found:?}"
                    );
                    for ((start, end), &p) in found.iter().zip(&positions) {
                        assert!(
                            start.abs_diff(p) <= bound,
                            "sr {sr} {secs}s pitch {pitch}: burst at {p} -> {start} (±{bound})"
                        );
                        if p == len - burst {
                            // Pitch-up: the burst is whole, then the
                            // documented trailing silence (<= overlap ×
                            // (pitch - 1)); pitch-down: it runs to the end.
                            let slack =
                                (window_samples(sr) as f64 * (pitch.max(1.0) - 1.0)) as usize;
                            assert!(
                                len - end <= slack + window_samples(sr) / 4,
                                "tail burst whole, little silence after it: {} of {} (pitch {pitch})",
                                len - end,
                                len
                            );
                            let want = burst;
                            assert!(
                                (end - start).abs_diff(want) <= window_samples(sr),
                                "tail burst keeps its length (shift, not stretch): {} vs {want}",
                                end - start
                            );
                        }
                    }
                }
                // The clamp: exact length, finite, level kept.
                let out = pitch_shift(&input, 4.0, sr);
                assert_eq!(out.len(), len);
                assert!(out.iter().all(|s| s.is_finite()));
                let first = runs(&out, 0.2, sr as usize / 100);
                assert!(!first.is_empty(), "bursts survive at the clamp");
            }
        }
    }

    /// Pitch is exact at every length the stretch can work on — a
    /// make-up resample used to pull short segments back toward 1
    /// (3 semitones flat on 100 ms at pitch 2). Measured by
    /// zero-crossings on a 1 kHz tone over the body of the output
    /// (the trailing silence pitch-up leaves is excluded).
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn pitch_shift_is_exact_above_the_stretch_floor() {
        let sr = 24_000u32;
        // A 1 kHz tone: enough cycles in the shortest body for the
        // zero-crossing estimate to resolve a fifth of a semitone.
        for ms in [200usize, 300, 500, 1000] {
            let input = sine(1000.0, sr, ms as f64 / 1000.0);
            let body = input.len() * 7 / 10;
            for pitch in [0.5f64, 0.75, 1.5, 2.0, 4.0] {
                let out = pitch_shift(&input, pitch, sr);
                let crossings = out[..body]
                    .windows(2)
                    .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                    .count();
                let f = crossings as f64 / (2.0 * body as f64 / f64::from(sr));
                let semitones = 12.0 * (f / (1000.0 * pitch)).log2();
                assert!(
                    semitones.abs() < 0.2,
                    "{ms}ms pitch {pitch}: {semitones:+.2} semitones off (f {f:.1})"
                );
            }
        }
    }

    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn pitch_shift_preserves_duration_and_shifts_freq() {
        let sr = 22_050;
        let input = sine(200.0, sr, 1.0);
        let up = pitch_shift(&input, 1.5, sr);
        assert_eq!(up.len(), input.len());
        assert!(
            (estimated_freq(&up, sr) - 300.0).abs() < 25.0,
            "1.5x pitch freq {}",
            estimated_freq(&up, sr)
        );
        assert!((peak(&up) - 1.0).abs() < 0.1, "shifted peak {}", peak(&up));
        let down = pitch_shift(&input, 0.75, sr);
        assert_eq!(down.len(), input.len());
        assert!((estimated_freq(&down, sr) - 150.0).abs() < 15.0);
        assert_eq!(pitch_shift(&input, 1.0, sr), input);
        let tiny = sine(200.0, sr, 0.005);
        assert_eq!(pitch_shift(&tiny, 1.5, sr).len(), tiny.len());
        // Below the stretch floor (decimated < 2*WSOLA_MIN_WINDOW):
        // the resampled blip passes through, the rest is padding.
        let blip = pitch_shift(&tiny, 2.0, sr);
        assert!(
            blip[..40].iter().any(|s| s.abs() > 0.3),
            "blip content kept"
        );
        assert!(blip[80..].iter().all(|s| *s == 0.0), "tail is padding");
    }

    /// Magnitude of the `cycles`-per-window component of `x` (a direct
    /// DFT bin; exact for integer-cycle frequencies on a rectangular
    /// window, so a tone leaks nothing into the bins tested around it).
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss)]
    fn dft_bin(x: &[f32], cycles: usize) -> f64 {
        let n = x.len();
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (k, &s) in x.iter().enumerate() {
            let phase = -2.0 * std::f64::consts::PI * cycles as f64 * k as f64 / n as f64;
            re += f64::from(s) * phase.cos();
            im += f64::from(s) * phase.sin();
        }
        2.0 * (re * re + im * im).sqrt() / n as f64
    }

    /// Pitch > 1 low-passes before decimating (a 9 kHz tone on 24 kHz
    /// would fold onto 6 kHz at full level at pitch 2); pitch < 1
    /// low-passes the interpolation images (a 10 kHz tone at pitch 0.5
    /// leaves an image at 7 kHz) without the top-band boost a
    /// cutoff-above-Nyquist filter used to give; and the band-flat
    /// interpolator keeps tones near Nyquist at their level (linear
    /// interpolation lost 4 dB there).
    #[test]
    #[cfg(any(
        feature = "sherpaonnx",
        feature = "floravox",
        feature = "qwen3-local",
        feature = "omnivoice-local"
    ))]
    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn pitch_shift_filters_and_stays_flat() {
        let sr = 24_000;
        let rms = |x: &[f32]| {
            let n = x.len() as f64;
            (x.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>() / n).sqrt()
        };
        let db = |x: &[f32]| 20.0 * (rms(x) / std::f64::consts::FRAC_1_SQRT_2).log10();
        // Pitch 2: the over-Nyquist tone is removed; in-band content keeps.
        let removed = pitch_shift(&sine(9000.0, sr, 1.0), 2.0, sr);
        assert!(
            rms(&removed) < 0.1 * std::f64::consts::FRAC_1_SQRT_2,
            "aliased tone filtered"
        );
        let low = pitch_shift(&sine(500.0, sr, 1.0), 2.0, sr);
        assert!(
            db(&low).abs() < 0.5,
            "in-band level kept: {:.2} dB",
            db(&low)
        );
        // Pitch 0.5: the tone lands at 5 kHz; its image at 7 kHz is
        // at least 30 dB down (it sat at -14 dB before the fix).
        let halved = pitch_shift(&sine(10_000.0, sr, 1.0), 0.5, sr);
        let (main, image) = (dft_bin(&halved, 5000), dft_bin(&halved, 7000));
        assert!(main > 0.6, "the tone survives: {main:.3}");
        assert!(
            image < 0.03 * main,
            "interpolation image rejected: {image:.3} vs {main:.3}"
        );
        // Pitch 0.75 (mild upsampling): no top-band boost, and tones
        // close to Nyquist keep their level (interpolator flatness).
        for freq in [9000.0, 10_000.0] {
            let out = pitch_shift(&sine(freq, sr, 1.0), 0.75, sr);
            let level = db(&out);
            assert!(
                level.abs() < 0.6,
                "tone {freq} at pitch 0.75 keeps its level: {level:+.2} dB"
            );
        }
        // Near the band edge the pitch<1 filter's transition bites
        // (documented): an 11 kHz tone at pitch 0.75 loses ~2 dB —
        // attenuated, neither boosted nor gone.
        let edge = pitch_shift(&sine(11_000.0, sr, 1.0), 0.75, sr);
        let level = db(&edge);
        assert!(
            (-4.0..-0.5).contains(&level),
            "11 kHz at pitch 0.75 sits in the transition: {level:+.2} dB"
        );
    }

    #[cfg(any(feature = "qwen3-local", feature = "omnivoice-local"))]
    fn to_pcm16(samples: &[f32]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    #[cfg(any(feature = "qwen3-local", feature = "omnivoice-local"))]
    fn pcm_peak(pcm: &[u8]) -> f32 {
        pcm.as_chunks::<2>()
            .0
            .iter()
            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32767.0)
            .fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    #[cfg(feature = "qwen3-local")]
    #[allow(clippy::cast_precision_loss)]
    fn pcm16_helpers_preserve_or_scale_length() {
        let sr = 22_050;
        let input = sine(200.0, sr, 1.0);
        let pcm = to_pcm16(&input);
        // Exact copies at identity.
        assert_eq!(pitch_shift_pcm16(&pcm, 1.0, sr), pcm);
        assert_eq!(time_stretch_pcm16(&pcm, 1.0, sr), pcm);
        // A real pass through the transform keeps the level (within
        // the encoder's 1 LSB) — not just the length.
        let up = pitch_shift_pcm16(&pcm, 1.5, sr);
        assert_eq!(up.len(), pcm.len());
        assert_ne!(up, pcm);
        assert!((pcm_peak(&up) - pcm_peak(&pcm)).abs() < 0.02, "level kept");
        let fast = time_stretch_pcm16(&pcm, 2.0, sr);
        assert!(
            (fast.len() as f64 / pcm.len() as f64 - 0.5).abs() < 0.05,
            "2x stretch {} vs {}",
            fast.len(),
            pcm.len()
        );
        assert!(
            (pcm_peak(&fast) - pcm_peak(&pcm)).abs() < 0.02,
            "level kept"
        );
        // An odd trailing byte is dropped.
        let mut odd = pcm.clone();
        odd.push(0);
        assert_eq!(pitch_shift_pcm16(&odd, 1.5, sr).len(), pcm.len());
    }

    #[test]
    fn sentence_spans_keep_numbers_whole_and_drop_punctuation_only_chunks() {
        assert_eq!(sentence_spans("It costs 1.5 coins."), vec![(0, 19)]);
        assert_eq!(sentence_spans("Wait ... what?"), vec![(0, 6), (8, 14)]);
        assert_eq!(sentence_spans("Hi.\n\n---\n\nBye."), vec![(0, 3), (10, 14)]);
        assert_eq!(sentence_spans("... ---\n"), vec![]);
        assert_eq!(sentence_spans(""), vec![]);
    }

    use super::*;

    #[test]
    fn test_strip_ssml_to_text_basic() {
        assert_eq!(
            strip_ssml_to_text("<speak>Hello world</speak>"),
            "Hello world"
        );
    }

    #[test]
    fn test_strip_ssml_to_text_with_tags() {
        let ssml = "<speak><voice name='en-US-Aria'>Hello <phoneme alphabet='ipa' ph='wɜːld'>world</phoneme></voice></speak>";
        assert_eq!(strip_ssml_to_text(ssml), "Hello world");
    }

    #[test]
    fn test_strip_ssml_to_text_collapses_whitespace() {
        assert_eq!(
            strip_ssml_to_text("<speak>\n  Hello\n  world\n</speak>"),
            "Hello world"
        );
    }

    #[test]
    fn test_strip_ssml_to_text_plain_passthrough() {
        assert_eq!(strip_ssml_to_text("just plain text"), "just plain text");
    }

    #[test]
    fn test_unwrap_voice_tag_extracts_voice_and_inner() {
        let ssml = "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis'>\
                    <voice name='en-US-Wavenet-D'>Hello <prosody rate='+20%'>fast</prosody></voice>\
                    </speak>";
        let (voice, inner) = unwrap_voice_tag(ssml);
        assert_eq!(voice.as_deref(), Some("en-US-Wavenet-D"));
        assert!(inner.starts_with("<speak>"));
        assert!(inner.contains("Hello"));
        assert!(inner.contains("<prosody"));
        assert!(!inner.contains("<voice"));
    }

    #[test]
    fn test_unwrap_voice_tag_double_quotes() {
        let ssml = "<speak><voice name=\"en-US-AriaNeural\">Hi</voice></speak>";
        let (voice, inner) = unwrap_voice_tag(ssml);
        assert_eq!(voice.as_deref(), Some("en-US-AriaNeural"));
        assert!(inner.contains("Hi"));
    }

    #[test]
    fn test_unwrap_voice_tag_no_voice_returns_original() {
        let ssml = "<speak>Hello world</speak>";
        let (voice, inner) = unwrap_voice_tag(ssml);
        assert!(voice.is_none());
        assert_eq!(inner, ssml);
    }
}

#[cfg(test)]
mod weighted_timing_tests {
    use super::*;

    #[test]
    fn syllable_counts() {
        assert_eq!(syllable_count("friend"), 1);
        assert_eq!(syllable_count("friendship"), 2);
        assert_eq!(syllable_count("banana"), 3);
        assert_eq!(syllable_count("strength"), 1);
        assert_eq!(syllable_count("2026"), 4); // digits read individually
        assert_eq!(syllable_count("hmm"), 1); // no vowels -> minimum
    }

    #[test]
    fn scaled_covers_exactly_and_orders_monotonically() {
        let b = weighted_boundaries_scaled("Hello, this is a timing test.", 10.0);
        assert_eq!(b.len(), 6);
        assert_eq!(b[0].offset, 0);
        let last = b.last().unwrap();
        // last word ends at the audio end (10 s)
        assert!(last.offset + last.duration >= 9_990);
        for w in b.windows(2) {
            assert!(w[1].offset >= w[0].offset + w[0].duration - 1);
        }
    }

    #[test]
    fn long_words_get_more_time_than_short() {
        let b = weighted_boundaries_scaled("a antidisestablishmentarianism", 10.0);
        let short = b[0].duration;
        let long = b[1].duration;
        assert!(long > short * 4, "long {long} vs short {short}");
    }

    #[test]
    fn punctuation_beats_pause() {
        // comma between the words: the gap counts toward neither word
        let b = weighted_boundaries_scaled("Hello, world", 10.0);
        let gap = b[1].offset - (b[0].offset + b[0].duration);
        assert!(gap > 10, "expected comma pause, got {gap} ms");
        // and a comma pause is shorter than a sentence pause
        let s = weighted_boundaries_scaled("Hello. World", 10.0);
        let sgap = s[1].offset - (s[0].offset + s[0].duration);
        assert!(sgap > gap);
    }

    #[test]
    fn estimator_long_word_longer_than_short() {
        let b = estimate_word_boundaries("strength audio");
        // 1 syllable vs 3: the weighted model must reflect that
        assert!(b[1].duration > b[0].duration);
    }
}
