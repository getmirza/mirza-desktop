//! Cuts a stream of 16 kHz mono s16le audio into speech segments at pauses, so a model
//! that decodes whole utterances can type text while the user is still talking. Plain
//! energy detection against an adaptive noise floor; no model. A port of the Android
//! keyboard's `SegmentCutter.kt`, with the same numbers.

use std::collections::VecDeque;

const WINDOWS_PER_SECOND: usize = 50;
const MIN_SPEECH_RMS: f64 = 300.0;
const NOISE_FACTOR: f64 = 3.0;
const MIN_FLOOR: f64 = 50.0;
const MAX_FLOOR: f64 = 1_500.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutterConfig {
    pub sample_rate: usize,
    /// A pause this long ends the segment.
    pub silence_ms: usize,
    /// Speech without a pause is cut at this length.
    pub max_segment_ms: usize,
    /// Audio kept from before the first loud window, and from the pause at the end.
    pub pre_roll_ms: usize,
    /// A segment with less loud audio than this is noise, not speech.
    pub min_speech_ms: usize,
}

impl Default for CutterConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            silence_ms: 700,
            max_segment_ms: 15_000,
            pre_roll_ms: 200,
            min_speech_ms: 150,
        }
    }
}

#[derive(Debug)]
pub struct SegmentCutter {
    config: CutterConfig,
    window_samples: usize,
    window_ms: usize,
    max_pre_roll: usize,
    carry: Vec<i16>,
    /// The first byte of a sample cut by the end of a block.
    odd_byte: Option<u8>,
    pre_roll: VecDeque<Vec<i16>>,
    segment: Vec<i16>,
    in_speech: bool,
    speech_windows: usize,
    silent_windows: usize,
    noise_floor: f64,
}

impl Default for SegmentCutter {
    fn default() -> Self {
        Self::new(CutterConfig::default())
    }
}

impl SegmentCutter {
    pub fn new(config: CutterConfig) -> Self {
        let window_samples = (config.sample_rate / WINDOWS_PER_SECOND).max(1);
        let window_ms = 1000 / WINDOWS_PER_SECOND;
        Self {
            config,
            window_samples,
            window_ms,
            max_pre_roll: config.pre_roll_ms / window_ms,
            carry: Vec::with_capacity(window_samples),
            odd_byte: None,
            pre_roll: VecDeque::new(),
            segment: Vec::new(),
            in_speech: false,
            speech_windows: 0,
            silent_windows: 0,
            noise_floor: 150.0,
        }
    }

    /// Feeds PCM bytes (little endian); returns the segments that just ended.
    pub fn feed(&mut self, pcm: &[u8]) -> Vec<Vec<i16>> {
        let mut done = Vec::new();
        for &byte in pcm {
            let Some(low) = self.odd_byte.take() else {
                self.odd_byte = Some(byte);
                continue;
            };
            self.carry.push(i16::from_le_bytes([low, byte]));
            if self.carry.len() == self.window_samples {
                let window =
                    std::mem::replace(&mut self.carry, Vec::with_capacity(self.window_samples));
                self.window(window, &mut done);
            }
        }
        done
    }

    /// Audio of the segment being spoken right now (empty between segments).
    pub fn current(&self) -> &[i16] {
        if self.in_speech {
            &self.segment
        } else {
            &[]
        }
    }

    /// Audio heard so far in the current segment, in milliseconds.
    pub fn current_ms(&self) -> usize {
        if self.in_speech {
            self.segment.len() * 1000 / self.config.sample_rate
        } else {
            0
        }
    }

    /// The segment still open when the user stops, or `None` when it holds no real speech.
    pub fn flush(&mut self) -> Option<Vec<i16>> {
        if !self.in_speech {
            return None;
        }
        let speech = self.speech_windows * self.window_ms >= self.config.min_speech_ms;
        let segment = std::mem::take(&mut self.segment);
        self.reset();
        speech.then_some(segment)
    }

    fn window(&mut self, window: Vec<i16>, done: &mut Vec<Vec<i16>>) {
        let level = rms(&window);
        let loud = level > MIN_SPEECH_RMS.max(self.noise_floor * NOISE_FACTOR);
        if !self.in_speech {
            if !loud {
                self.noise_floor =
                    (self.noise_floor * 0.95 + level * 0.05).clamp(MIN_FLOOR, MAX_FLOOR);
                self.pre_roll.push_back(window);
                if self.pre_roll.len() > self.max_pre_roll {
                    self.pre_roll.pop_front();
                }
                return;
            }
            self.in_speech = true;
            for kept in self.pre_roll.drain(..) {
                self.segment.extend_from_slice(&kept);
            }
            self.speech_windows = 0;
            self.silent_windows = 0;
        }
        self.segment.extend_from_slice(&window);
        if loud {
            self.speech_windows += 1;
            self.silent_windows = 0;
        } else {
            self.silent_windows += 1;
        }
        let too_long =
            self.segment.len() * 1000 / self.config.sample_rate >= self.config.max_segment_ms;
        if self.silent_windows * self.window_ms >= self.config.silence_ms || too_long {
            // Keep only a short tail of the silence that ended the segment.
            let keep_silent = self.silent_windows.min(self.max_pre_roll);
            let end =
                self.segment.len() - (self.silent_windows - keep_silent) * self.window_samples;
            if self.speech_windows * self.window_ms >= self.config.min_speech_ms {
                let mut segment = std::mem::take(&mut self.segment);
                segment.truncate(end);
                done.push(segment);
            }
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.segment = Vec::new();
        self.in_speech = false;
        self.speech_windows = 0;
        self.silent_windows = 0;
        self.pre_roll.clear();
    }
}

fn rms(window: &[i16]) -> f64 {
    let sum: f64 = window.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / window.len() as f64).sqrt()
}

/// Test audio: tones and silence as PCM s16le at 16 kHz.
#[cfg(test)]
pub(crate) mod test_audio {
    pub fn pcm(ms: usize, sample: impl Fn(usize) -> i32) -> Vec<u8> {
        (0..16 * ms)
            .flat_map(|i| (sample(i) as i16).to_le_bytes())
            .collect()
    }

    pub fn tone(ms: usize) -> Vec<u8> {
        tone_at(ms, 8000.0)
    }

    pub fn tone_at(ms: usize, amplitude: f64) -> Vec<u8> {
        pcm(ms, |i| {
            (amplitude * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 16000.0).sin()) as i32
        })
    }

    pub fn silence(ms: usize) -> Vec<u8> {
        pcm(ms, |_| 0)
    }
}

#[cfg(test)]
mod tests {
    use super::test_audio::*;
    use super::*;

    fn feed_all(cutter: &mut SegmentCutter, chunks: &[Vec<u8>]) -> Vec<Vec<i16>> {
        chunks.iter().flat_map(|chunk| cutter.feed(chunk)).collect()
    }

    // The cases of the Android keyboard's SegmentCutterTest.
    #[test]
    fn silence_alone_produces_nothing() {
        let mut cutter = SegmentCutter::default();
        assert!(feed_all(&mut cutter, &[silence(3000)]).is_empty());
        assert!(cutter.flush().is_none());
    }

    #[test]
    fn a_phrase_ends_after_a_pause_and_keeps_only_a_short_tail_of_it() {
        let mut cutter = SegmentCutter::default();
        let segments = feed_all(&mut cutter, &[silence(500), tone(1000), silence(1000)]);
        assert_eq!(segments.len(), 1);
        let ms = segments[0].len() / 16;
        assert!((1000..=1500).contains(&ms), "segment was {ms} ms");
        // Exactly: 200 ms before the speech, the speech, 200 ms of the pause.
        assert_eq!(ms, 1400);
    }

    #[test]
    fn two_phrases_separated_by_a_pause_are_two_segments() {
        let mut cutter = SegmentCutter::default();
        let chunks = [tone(800), silence(900), tone(800), silence(900)];
        assert_eq!(feed_all(&mut cutter, &chunks).len(), 2);
    }

    #[test]
    fn a_short_gap_inside_a_phrase_does_not_split_it() {
        let mut cutter = SegmentCutter::default();
        let chunks = [tone(800), silence(300), tone(800), silence(900)];
        assert_eq!(feed_all(&mut cutter, &chunks).len(), 1);
    }

    #[test]
    fn non_stop_speech_is_cut_at_the_maximum_length() {
        let mut cutter = SegmentCutter::default();
        let segments = feed_all(&mut cutter, &[tone(40_000)]);
        assert!(segments.len() >= 2);
        assert!(segments.iter().all(|s| s.len() / 16 <= 15_100));
    }

    #[test]
    fn flush_returns_speech_still_open_when_the_user_stops() {
        let mut cutter = SegmentCutter::default();
        assert!(feed_all(&mut cutter, &[tone(1200)]).is_empty());
        assert!(cutter.current_ms() > 1000);
        assert_eq!(cutter.current().len(), 1200 * 16);
        assert!(cutter.flush().is_some());
        assert!(cutter.flush().is_none());
        assert_eq!(cutter.current_ms(), 0);
    }

    #[test]
    fn a_click_is_not_speech() {
        let mut cutter = SegmentCutter::default();
        feed_all(&mut cutter, &[tone(40)]);
        assert!(cutter.flush().is_none());
        // Nor when a pause follows it.
        let mut cutter = SegmentCutter::default();
        assert!(feed_all(&mut cutter, &[tone(40), silence(1000)]).is_empty());
    }

    #[test]
    fn blocks_of_any_size_give_the_same_segments() {
        let audio: Vec<u8> = [
            silence(300),
            tone(900),
            silence(1000),
            tone(600),
            silence(900),
        ]
        .concat();
        let mut whole = SegmentCutter::default();
        let expected = whole.feed(&audio);
        assert_eq!(expected.len(), 2);
        // Odd sizes cut samples in half; nothing may be lost or shifted.
        for size in [1, 7, 333, 3200] {
            let mut cutter = SegmentCutter::default();
            let got: Vec<Vec<i16>> = audio.chunks(size).flat_map(|c| cutter.feed(c)).collect();
            assert_eq!(got, expected, "block size {size}");
        }
    }

    #[test]
    fn steady_noise_raises_the_floor_and_is_not_speech() {
        let mut cutter = SegmentCutter::default();
        // A fan at RMS ~280 for 5 s lifts the floor from 150 towards 280: speech must
        // then be three times louder than the fan, so a tone at RMS ~570 is not speech.
        assert!(feed_all(&mut cutter, &[tone_at(5000, 400.0), tone_at(1000, 800.0)]).is_empty());
        assert_eq!(cutter.current_ms(), 0);
        // In a quiet room the same tone is speech.
        let mut quiet = SegmentCutter::default();
        feed_all(&mut quiet, &[silence(5000), tone_at(1000, 800.0)]);
        assert!(quiet.current_ms() >= 1000);
    }

    #[test]
    fn a_longer_limit_keeps_a_long_phrase_whole() {
        let mut cutter = SegmentCutter::new(CutterConfig {
            max_segment_ms: 60_000,
            ..CutterConfig::default()
        });
        assert!(feed_all(&mut cutter, &[tone(40_000)]).is_empty());
        assert_eq!(feed_all(&mut cutter, &[silence(800)]).len(), 1);
    }
}
