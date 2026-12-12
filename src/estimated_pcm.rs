//! Deliver decoded PCM with word estimates scaled to the actual audio length.

use crate::boundaries::EstimatePlan;
use crate::engine::{weighted_boundaries_scaled, OnAudioCallback, OnBoundaryCallback};

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub(crate) fn deliver(
    pcm: &[u8],
    sample_rate: u32,
    text: &str,
    text_offset: usize,
    audio_offset: f32,
    on_audio: &mut Option<OnAudioCallback>,
    on_boundary: &mut Option<OnBoundaryCallback>,
) {
    let mut emit = |audio: &[u8]| {
        if !audio.is_empty() {
            if let Some(callback) = on_audio {
                callback(audio);
            }
        }
    };
    if let Some(boundary) = on_boundary {
        let duration = (pcm.len() / 2) as f32 / sample_rate as f32;
        let words = weighted_boundaries_scaled(text, duration);
        let plan = EstimatePlan::from_estimates(&words, text);
        let text_offset = i32::try_from(text_offset).unwrap_or(i32::MAX);
        let mut sent = 0;
        for event in (0..plan.len()).filter_map(|index| plan.event(index)) {
            let at = ((event.start_s * sample_rate as f32) as usize)
                .saturating_mul(2)
                .clamp(sent, pcm.len());
            emit(&pcm[sent..at]);
            sent = at;
            boundary(
                &event.word,
                event.start_s + audio_offset,
                event.end_s + audio_offset,
                event.char_offset.saturating_add(text_offset),
                event.char_len,
                true,
            );
        }
        emit(&pcm[sent..]);
    } else {
        emit(pcm);
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn collect_with_boundaries(
    engine: &dyn crate::engine::TtsEngine,
    text: &str,
    voice: Option<&str>,
    rate: f32,
    pitch: f32,
    volume: f32,
) -> crate::types::TtsResult<(Vec<u8>, Vec<crate::types::WordBoundary>)> {
    let mut pcm = Vec::new();
    let mut words = Vec::new();
    engine.speak_sync(
        text,
        voice,
        rate,
        pitch,
        volume,
        Some(&mut |chunk| pcm.extend_from_slice(chunk)),
        Some(&mut |word, start, end, _, _, estimated| {
            let offset = (start * 1000.0).round() as u64;
            let end = (end * 1000.0).round() as u64;
            words.push(crate::types::WordBoundary {
                text: word.to_owned(),
                offset,
                duration: end.saturating_sub(offset),
                estimated,
            });
        }),
        None,
    )?;
    Ok((pcm, words))
}
