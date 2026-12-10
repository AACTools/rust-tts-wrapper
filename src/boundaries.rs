//! Progressive word-boundary firing, shared by the cloud and sherpa-onnx
//! engines.
//!
//! Engines without real API timing data get 150-wpm estimates. Firing
//! them in one batch after synthesis leaves callers that interleave marks
//! with playback (e.g. the VoiceGarden-SPD speech-dispatcher module)
//! unable to highlight in sync on long utterances. [`EstimateFirer`]
//! anchors the estimates onto the delivered-audio clock instead: estimate
//! *i* fires as soon as the audio handed over reaches its start time.
//!
//! Every boundary is fired before the audio it belongs to is handed over.
//! A caller that blocks inside its audio callback until that audio has
//! played (the SAPI adapter: SAPI raises an engine's event when the engine
//! hands it over) then has each word as it sounds. Two engine shapes get
//! there differently:
//!
//! * A streaming engine hands over small chunks as they arrive. Each
//!   chunk's boundaries fire just before the chunk
//!   ([`EstimateFirer::on_samples`]).
//! * An engine that synthesises a whole sentence before any of it exists
//!   (sherpa-onnx) knows the sentence's real length up front. Its words
//!   are laid over that audio and audio and boundaries are handed over in
//!   step: the audio up to a word, then the word, and so on
//!   ([`EstimateFirer::plan_batch`], [`EstimateFirer::deliver`]). The
//!   estimates keep their order and relative spacing but no longer drift
//!   against a voice faster or slower than 150 wpm, and the last words do
//!   not pile up after the audio.

use crate::engine::{estimate_word_boundaries, sentence_spans};
use crate::types::WordBoundary;

/// One estimated boundary event with source-text position resolved.
#[derive(Debug, Clone)]
pub struct EstimateEvent {
    /// The spoken word.
    pub word: String,
    /// Estimate start time in seconds (rate-1.0 baseline).
    pub start_s: f32,
    /// Estimate end time in seconds (rate-1.0 baseline).
    pub end_s: f32,
    /// Byte offset into the spoken plain text (0 when unresolvable —
    /// the plan holds the last known position). Named `char_offset` for
    /// callback-contract continuity; the value is a byte index.
    pub char_offset: i32,
    /// Byte length of the word (-1 when unresolvable).
    pub char_len: i32,
}

/// Pre-resolved estimated boundaries for an utterance, in firing order.
pub struct EstimatePlan {
    events: Vec<EstimateEvent>,
    /// Events per sentence, in order. A sentence is one span of
    /// [`crate::engine::sentence_spans`]: what sherpa-onnx synthesises and
    /// delivers as one batch.
    sentence_lens: Vec<usize>,
}

impl EstimatePlan {
    /// Build from the crate's 150-wpm estimator, resolving char offsets in
    /// the spoken text. SSML input is stripped first so offsets and word
    /// lists match what is actually spoken.
    #[must_use]
    pub fn build(text: &str) -> Self {
        let plain = if text.trim_start().to_ascii_lowercase().starts_with("<speak") {
            crate::engine::strip_ssml_to_text(text)
        } else {
            text.to_string()
        };
        let estimated = estimate_word_boundaries(&plain);
        Self::from_estimates(&estimated, &plain)
    }

    /// Build from pre-computed boundaries against `plain` text (used by
    /// engines that already have the plain text and estimates in hand).
    #[must_use]
    pub fn from_estimates(estimated: &[WordBoundary], plain: &str) -> Self {
        let mut events = Vec::with_capacity(estimated.len());
        // Byte-true positions via the shared matcher: exact →
        // case/accent-insensitive → hold-last (never a -1 offset, so
        // consumers can pair offset+length to slice the text safely).
        let mut search = crate::word_search::WordSearch::new(plain);
        let spans = sentence_spans(plain);
        let mut sentence_lens = vec![0usize; spans.len().max(1)];
        let mut sentence = 0usize;
        for b in estimated {
            let (char_offset, char_len) = search.find_next(&b.text);
            #[allow(clippy::cast_precision_loss)]
            let start = b.offset as f32 / 1000.0;
            #[allow(clippy::cast_precision_loss)]
            let end = (b.offset + b.duration) as f32 / 1000.0;
            // A word belongs to the last sentence that starts at or before
            // it. Words ahead of the first sentence ("..." before any
            // text) belong to that first sentence.
            while sentence + 1 < spans.len() && spans[sentence + 1].0 <= char_offset.max(0) as usize
            {
                sentence += 1;
            }
            sentence_lens[sentence] += 1;
            events.push(EstimateEvent {
                word: b.text.clone(),
                start_s: start,
                end_s: end,
                char_offset: char_offset.max(0),
                char_len,
            });
        }
        Self {
            events,
            sentence_lens,
        }
    }

    /// Number of events in the plan.
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// The event at `idx` (firing order).
    #[must_use]
    pub fn event(&self, idx: usize) -> Option<&EstimateEvent> {
        self.events.get(idx)
    }

    /// True when the plan has no events.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Number of sentences the events are split into.
    #[must_use]
    pub fn sentences(&self) -> usize {
        self.sentence_lens.len()
    }

    /// Events in sentence `index` (0 when out of range).
    #[must_use]
    pub fn sentence_len(&self, index: usize) -> usize {
        self.sentence_lens.get(index).copied().unwrap_or(0)
    }
}

/// Fires [`EstimatePlan`] events as cumulative delivered audio crosses
/// each estimate's start time (scaled by `time_scale` to account for the
/// engine's actual speech rate). Owns the plan so it can be moved into
/// 'static callbacks.
pub struct EstimateFirer {
    plan: Box<EstimatePlan>,
    next: usize,
    samples: u64,
    rate: Option<u32>,
    time_scale: f32,
}

impl EstimateFirer {
    /// Create a firer for `plan`. `time_scale` converts estimate seconds
    /// into delivered-audio seconds (e.g. `1/speed` for engines whose
    /// rate parameter compresses duration; 1.0 when estimates already
    /// match delivery).
    #[must_use]
    pub fn new(plan: EstimatePlan, time_scale: f32) -> Self {
        Self {
            plan: Box::new(plan),
            next: 0,
            samples: 0,
            rate: None,
            time_scale,
        }
    }

    /// Estimates not fired yet.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.plan.events.len() - self.next
    }

    /// Record `samples` newly-produced PCM16-mono samples and fire every
    /// estimate whose (scaled) start time has been reached.
    ///
    /// Call this *before* handing that audio over, so that a caller which
    /// blocks inside its audio callback receives each boundary before the
    /// audio it belongs to has played.
    pub fn on_samples(
        &mut self,
        samples: u64,
        rate_now: Option<u32>,
        fire: &mut dyn FnMut(&EstimateEvent),
    ) {
        self.samples += samples;
        if let Some(r) = rate_now {
            self.rate = Some(r);
        }
        let Some(rate) = self.rate else { return };
        #[allow(clippy::cast_precision_loss)]
        let rate_f = rate as f32;
        while self.next < self.plan.events.len() {
            let e = &self.plan.events[self.next];
            #[allow(clippy::cast_precision_loss)]
            let threshold = (e.start_s * self.time_scale * rate_f) as u64;
            if self.samples >= threshold {
                fire(e);
                self.next += 1;
            } else {
                break;
            }
        }
    }

    /// Where the pending estimates go in one generated batch.
    ///
    /// `index` is the batch's position in the utterance and `num_batches`
    /// its total when known. The batch is `batch_samples` of newly
    /// synthesised audio whose speech ends at `speech_samples` (what
    /// follows is a trailing pause). The result pairs each estimate fired
    /// in this batch with its sample position in it, for [`Self::deliver`].
    ///
    /// When the utterance has one batch per sentence (sherpa-onnx fed by
    /// the wrapper's own front-end), the sentence's estimates are laid
    /// over its batch: same order and relative spacing, and their times
    /// become positions in the audio that was actually generated.
    /// Otherwise the estimates keep their 150-wpm times and fire where
    /// those fall in the batch. Either way the last batch takes every
    /// estimate still pending, spreading over its remaining speech any
    /// whose time has run past the audio, so none is left for after it.
    #[must_use]
    pub fn plan_batch(
        &mut self,
        index: usize,
        num_batches: Option<usize>,
        batch_samples: u64,
        speech_samples: u64,
        rate_now: Option<u32>,
    ) -> Vec<(u64, EstimateEvent)> {
        if rate_now.is_some() {
            self.rate = rate_now;
        }
        let speech = speech_samples.min(batch_samples);
        if num_batches == Some(self.plan.sentence_lens.len()) {
            let last = index + 1 >= self.plan.sentence_lens.len();
            let count = if last {
                self.pending()
            } else {
                self.plan.sentence_len(index).min(self.pending())
            };
            self.fitted_batch(0, count, 0, speech)
        } else {
            let mut planned = self.due_batch(batch_samples);
            if num_batches == Some(index + 1) {
                // The last batch: estimates whose time already ran past
                // the audio go over what is left of its speech.
                let from = planned.last().map_or(0, |(at, _)| (*at).min(speech));
                let rest =
                    self.fitted_batch(planned.len(), self.pending() - planned.len(), from, speech);
                planned.extend(rest);
            }
            planned
        }
    }

    /// Hand one generated batch to `hand_over` and fire its planned
    /// estimates in step with it.
    ///
    /// `hand_over(from, to)` receives the batch's samples in rising order.
    /// Each planned estimate is fired once the audio before it has been
    /// handed over, never after audio that covers it.
    pub fn deliver(
        &mut self,
        planned: &[(u64, EstimateEvent)],
        batch_samples: u64,
        fire: &mut dyn FnMut(&EstimateEvent),
        hand_over: &mut dyn FnMut(u64, u64),
    ) {
        let mut handed = 0u64;
        for (at, event) in planned {
            let at = (*at).min(batch_samples);
            if at > handed {
                hand_over(handed, at);
                handed = at;
            }
            fire(event);
        }
        if batch_samples > handed {
            hand_over(handed, batch_samples);
        }
        self.samples += batch_samples;
        self.next += planned.len();
    }

    /// `count` pending estimates, skipping the first `skip`, laid over the
    /// batch's speech from sample `from` on.
    fn fitted_batch(
        &self,
        skip: usize,
        count: usize,
        from: u64,
        speech: u64,
    ) -> Vec<(u64, EstimateEvent)> {
        let skip = skip.min(self.pending());
        let count = count.min(self.pending() - skip);
        let events = &self.plan.events[self.next + skip..self.next + skip + count];
        let Some(first) = events.first() else {
            return Vec::new();
        };
        // The estimates span their words from the first one's start to the
        // last one's end; that span is laid over [from, speech).
        let span_est = f64::from(events[count - 1].end_s - first.start_s).max(f64::EPSILON);
        // Sample counts sit far inside f64's mantissa.
        #[allow(clippy::cast_precision_loss)]
        let (from, span) = (from as f64, speech.saturating_sub(from) as f64);
        // Rate-1.0 seconds per sample; unknown until the sample rate is.
        let seconds_per_sample = self.rate.and_then(|rate| {
            (rate > 0).then(|| 1.0 / (f64::from(self.time_scale) * f64::from(rate)))
        });
        events
            .iter()
            .map(|e| {
                let fraction = |t: f32| (f64::from(t - first.start_s) / span_est).clamp(0.0, 1.0);
                let at = from + fraction(e.start_s) * span;
                let fitted = |t: f32| match seconds_per_sample {
                    None => t,
                    Some(seconds) => {
                        #[allow(clippy::cast_precision_loss)]
                        let seconds_in = self.samples as f64 + from + fraction(t) * span;
                        (seconds_in * seconds) as f32
                    }
                };
                (
                    at.round() as u64,
                    EstimateEvent {
                        word: e.word.clone(),
                        start_s: fitted(e.start_s),
                        end_s: fitted(e.end_s),
                        char_offset: e.char_offset,
                        char_len: e.char_len,
                    },
                )
            })
            .collect()
    }

    /// The pending estimates whose estimated time falls inside the batch,
    /// at those positions.
    fn due_batch(&self, batch_samples: u64) -> Vec<(u64, EstimateEvent)> {
        let Some(rate) = self.rate else {
            return Vec::new();
        };
        let mut planned = Vec::new();
        for e in &self.plan.events[self.next..] {
            let due = f64::from(e.start_s) * f64::from(self.time_scale) * f64::from(rate);
            let due = due.max(0.0) as u64;
            if due > self.samples + batch_samples {
                break;
            }
            let at = due.saturating_sub(self.samples);
            planned.push((at, e.clone()));
        }
        planned
    }

    /// Fire every remaining estimate (stream ended before their times).
    pub fn flush(&mut self, fire: &mut dyn FnMut(&EstimateEvent)) {
        while self.next < self.plan.events.len() {
            fire(&self.plan.events[self.next]);
            self.next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimate_event(word: &str, start_s: f32, end_s: f32) -> EstimateEvent {
        EstimateEvent {
            word: word.into(),
            start_s,
            end_s,
            char_offset: -1,
            char_len: word.len() as i32,
        }
    }

    /// A plan of `events` that are all one sentence.
    fn one_sentence(events: Vec<EstimateEvent>) -> EstimatePlan {
        let count = events.len();
        EstimatePlan {
            events,
            sentence_lens: vec![count],
        }
    }

    /// Hand `planned` over, recording what the caller sees, in order.
    fn deliver_recording(
        firer: &mut EstimateFirer,
        planned: &[(u64, EstimateEvent)],
        batch_samples: u64,
    ) -> Vec<String> {
        let seen = std::cell::RefCell::new(Vec::new());
        firer.deliver(
            planned,
            batch_samples,
            &mut |e| seen.borrow_mut().push(format!("word {}", e.word)),
            &mut |from, to| seen.borrow_mut().push(format!("audio {from}-{to}")),
        );
        seen.into_inner()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn firer_fires_at_scaled_thresholds() {
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 0.5, 1.0),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 1.0);
        let mut seen: Vec<String> = Vec::new();
        firer.on_samples(6000, Some(24_000), &mut |e| seen.push(e.word.clone()));
        assert_eq!(seen, vec!["one"], "0.25s of audio → only first word");
        firer.on_samples(6000, None, &mut |e| seen.push(e.word.clone()));
        assert_eq!(seen, vec!["one", "two"], "0.5s total → second word");
    }

    #[test]
    fn firer_applies_time_scale() {
        // Speed 2× → audio half as long → estimates scale by 1/2.
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 0.5, 1.0),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 0.5);
        let mut count = 0usize;
        firer.on_samples(6000, Some(24_000), &mut |_| count += 1);
        assert_eq!(count, 2, "0.25s audio at 2× covers both estimates");
    }

    #[test]
    fn firer_flush_fires_remainder() {
        let events = vec![estimate_event("one", 10.0, 10.5)];
        let mut firer = EstimateFirer::new(one_sentence(events), 1.0);
        let mut count = 0usize;
        firer.on_samples(1000, Some(8000), &mut |_| count += 1);
        assert_eq!(count, 0);
        firer.flush(&mut |_| count += 1);
        assert_eq!(count, 1);
    }

    #[test]
    fn plan_from_estimates_resolves_offsets() {
        use crate::types::WordBoundary;
        let est = vec![
            WordBoundary {
                text: "hello".into(),
                offset: 0,
                duration: 400,
                estimated: false,
            },
            WordBoundary {
                text: "world".into(),
                offset: 400,
                duration: 400,
                estimated: false,
            },
        ];
        let plan = EstimatePlan::from_estimates(&est, "hello world");
        assert_eq!(plan.len(), 2);
        assert_eq!(plan.events[0].char_offset, 0);
        assert_eq!(plan.events[1].char_offset, 6);
        assert_eq!(plan.sentences(), 1, "no sentence end: one sentence");
        assert_eq!(plan.sentence_len(0), 2);
    }

    #[test]
    fn plan_splits_its_words_into_sentences() {
        // Three spans: "Wait ." / " what?" / " Next one." — the lone "..."
        // is dropped as a sentence but is still a word, and belongs to the
        // sentence it follows.
        let plan = EstimatePlan::build("Wait ... what? Next one.");
        assert_eq!(plan.len(), 5);
        assert_eq!(plan.sentences(), 3);
        assert_eq!(plan.sentence_len(0), 2);
        assert_eq!(plan.sentence_len(1), 1);
        assert_eq!(plan.sentence_len(2), 2);

        let plan = EstimatePlan::build("one two three");
        assert_eq!(plan.sentences(), 1);
        assert_eq!(plan.sentence_len(0), 3);
    }

    #[test]
    fn batch_lays_a_sentences_estimates_over_its_audio() {
        // Estimated 2.5 s of speech; really 0.8 s, then a 0.2 s pause.
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 1.0, 1.5),
            estimate_event("three", 2.0, 2.5),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 1.0);
        let planned = firer.plan_batch(0, Some(1), 1000, 800, Some(1000));
        let at: Vec<u64> = planned.iter().map(|(at, _)| *at).collect();
        assert_eq!(at, vec![0, 320, 640], "positions keep the relative spacing");
        let times: Vec<f32> = planned.iter().map(|(_, e)| e.start_s).collect();
        assert!(near(times[0], 0.0) && near(times[1], 0.32) && near(times[2], 0.64));
        assert!(near(planned[1].1.end_s, 0.48), "ends are fitted too");

        let seen = deliver_recording(&mut firer, &planned, 1000);
        assert_eq!(
            seen,
            vec![
                "word one",
                "audio 0-320",
                "word two",
                "audio 320-640",
                "word three",
                "audio 640-1000",
            ],
            "each word is handed over once the audio before it has gone"
        );
        assert_eq!(firer.pending(), 0, "nothing is left for after the audio");
    }

    #[test]
    fn batches_follow_sentences_and_times_run_on_across_them() {
        let plan = EstimatePlan::build("One. Two three.");
        assert_eq!(plan.sentences(), 2);
        assert_eq!(plan.sentence_len(0), 1);
        let mut firer = EstimateFirer::new(plan, 1.0);

        let planned = firer.plan_batch(0, Some(2), 100, 100, Some(1000));
        assert_eq!(planned.len(), 1, "the first sentence has one word");
        assert_eq!(planned[0].0, 0);
        assert!(near(planned[0].1.start_s, 0.0));
        let seen = deliver_recording(&mut firer, &planned, 100);
        assert_eq!(seen, vec!["word One.", "audio 0-100"]);

        let planned = firer.plan_batch(1, Some(2), 300, 240, Some(1000));
        assert_eq!(planned.len(), 2, "the last batch takes what is left");
        let at: Vec<u64> = planned.iter().map(|(at, _)| *at).collect();
        assert_eq!(at[0], 0);
        assert!(at[1] > 0 && at[1] < 240);
        // The second sentence starts where its audio starts (0.1 s in),
        // not 350 ms later as the unfitted estimate would have it.
        assert!(near(planned[0].1.start_s, 0.1));
        assert!(planned[1].1.start_s > planned[0].1.start_s);
        let seen = deliver_recording(&mut firer, &planned, 300);
        assert_eq!(seen.len(), 4, "word, audio, word, audio");
        assert!(
            seen[0].starts_with("word Two") && seen[2].starts_with("word three"),
            "{seen:?}"
        );
        assert_eq!(firer.pending(), 0);
    }

    #[test]
    fn estimates_keep_their_times_when_batches_do_not_match_sentences() {
        // Two sentences in the plan, but the audio comes in another number
        // of batches: fall back to the 150-wpm positions.
        let plan = EstimatePlan {
            events: vec![
                estimate_event("one", 0.0, 0.5),
                estimate_event("two", 1.0, 1.5),
            ],
            sentence_lens: vec![1, 1],
        };
        let mut firer = EstimateFirer::new(plan, 1.0);

        let planned = firer.plan_batch(0, Some(3), 750, 750, Some(1000));
        assert_eq!(
            planned.len(),
            1,
            "'two' is estimated at 1.0 s, past this batch"
        );
        assert_eq!(planned[0].0, 0);
        assert!(near(planned[0].1.start_s, 0.0), "unfitted time");
        let seen = deliver_recording(&mut firer, &planned, 750);
        assert_eq!(seen, vec!["word one", "audio 0-750"]);

        let planned = firer.plan_batch(1, Some(3), 500, 500, Some(1000));
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].0, 250);
        let seen = deliver_recording(&mut firer, &planned, 500);
        assert_eq!(seen, vec!["audio 0-250", "word two", "audio 250-500"]);
    }

    #[test]
    fn an_estimate_at_the_end_of_a_batch_follows_its_audio() {
        let plan = EstimatePlan {
            events: vec![estimate_event("late", 0.5, 0.8)],
            sentence_lens: vec![1],
        };
        let mut firer = EstimateFirer::new(plan, 1.0);
        // One sentence but two batches: the estimate stays where it is.
        let planned = firer.plan_batch(0, Some(2), 500, 500, Some(1000));
        assert_eq!(planned.len(), 1);
        let seen = deliver_recording(&mut firer, &planned, 500);
        assert_eq!(seen, vec!["audio 0-500", "word late"]);
    }

    #[test]
    fn the_last_batch_spreads_estimates_that_ran_past_the_audio() {
        // One sentence in the plan, two batches in the audio, and a voice
        // much faster than 150 wpm: after the first batch only "one" is
        // due. The second batch is the last, so the rest go over its
        // speech rather than after its audio.
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 1.0, 1.5),
            estimate_event("three", 2.0, 2.5),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 1.0);
        let planned = firer.plan_batch(0, Some(2), 300, 300, Some(1000));
        assert_eq!(planned.len(), 1);
        assert!(
            near(planned[0].1.start_s, 0.0),
            "due on time: its own estimate"
        );
        let _ = deliver_recording(&mut firer, &planned, 300);

        let planned = firer.plan_batch(1, Some(2), 400, 320, Some(1000));
        let at: Vec<u64> = planned.iter().map(|(at, _)| *at).collect();
        assert_eq!(at, vec![0, 213]);
        assert!(
            near(planned[0].1.start_s, 0.3),
            "fitted: this batch starts 0.3 s in"
        );
        let expected = 0.3 + ((2.0f64 - 1.0) / 1.5 * 320.0 / 1000.0) as f32;
        assert!(near(planned[1].1.start_s, expected));
        let seen = deliver_recording(&mut firer, &planned, 400);
        assert_eq!(
            seen,
            vec!["word two", "audio 0-213", "word three", "audio 213-400"]
        );
        assert_eq!(firer.pending(), 0, "nothing is left for after the audio");
    }

    #[test]
    fn fitting_stops_at_the_end_of_the_speech() {
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 1.0, 1.5),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 1.0);
        let planned = firer.plan_batch(0, Some(1), 1000, 600, Some(1000));
        assert_eq!(
            planned[1].0, 400,
            "the last word ends with the speech, not the pause"
        );
    }

    #[test]
    fn fitting_honours_the_time_scale() {
        // Speed 2×: 500 samples at 1000 Hz are 0.5 s of audio, which is
        // 1.0 s on the rate-1.0 baseline the times are reported on. The
        // estimates' 1.5 s span maps onto it, so 'two' lands at 2/3.
        let events = vec![
            estimate_event("one", 0.0, 0.5),
            estimate_event("two", 1.0, 1.5),
        ];
        let mut firer = EstimateFirer::new(one_sentence(events), 0.5);
        let planned = firer.plan_batch(0, Some(1), 500, 500, Some(1000));
        assert_eq!(planned[1].0, 333, "position in the audio as generated");
        assert!(near(planned[1].1.start_s, 2.0 / 3.0));
    }
}
