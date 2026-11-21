//! Turns what the microphone gives (any rate, any channel count) into what the
//! server takes: 16 kHz, mono, signed 16-bit little-endian PCM.

/// Mixes the channels to one and converts the rate by averaging: every output sample is
/// the mean of the input it covers, which also filters what the lower rate cannot carry.
/// Enough for speech; it keeps its place between calls, so blocks of any size can be fed.
#[derive(Debug)]
pub struct MonoResampler {
    channels: usize,
    /// Input samples per output sample.
    ratio: f64,
    sum: f64,
    filled: f64,
    /// Samples of a frame cut by the end of a block.
    frame: Vec<f32>,
}

impl MonoResampler {
    pub fn new(in_rate: u32, channels: u16, out_rate: u32) -> Self {
        Self {
            channels: usize::from(channels.max(1)),
            ratio: f64::from(in_rate.max(1)) / f64::from(out_rate.max(1)),
            sum: 0.0,
            filled: 0.0,
            frame: Vec::new(),
        }
    }

    /// Takes interleaved samples in `-1.0..=1.0` and appends PCM s16le bytes to `out`.
    pub fn push(&mut self, interleaved: &[f32], out: &mut Vec<u8>) {
        for &sample in interleaved {
            self.frame.push(sample);
            if self.frame.len() == self.channels {
                let mono =
                    self.frame.iter().map(|s| f64::from(*s)).sum::<f64>() / self.channels as f64;
                self.frame.clear();
                self.push_mono(mono, out);
            }
        }
    }

    fn push_mono(&mut self, sample: f64, out: &mut Vec<u8>) {
        let mut left = 1.0;
        while self.filled + left >= self.ratio - 1e-9 {
            let take = (self.ratio - self.filled).max(0.0);
            self.sum += sample * take;
            out.extend_from_slice(&to_s16(self.sum / self.ratio).to_le_bytes());
            self.sum = 0.0;
            self.filled = 0.0;
            left -= take;
        }
        if left > 0.0 {
            self.sum += sample * left;
            self.filled += left;
        }
    }
}

/// A WAV file (a 44-byte header, then the samples) of 16 kHz mono 16-bit PCM: the whole
/// recording of a dictation, for the one-file send.
pub fn wav_file(pcm: &[u8]) -> Vec<u8> {
    use crate::protocol::{BYTES_PER_SECOND, SAMPLE_RATE};
    let size = pcm.len().min(u32::MAX as usize - 36) as u32;
    let mut file = Vec::with_capacity(44 + pcm.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + size).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    file.extend_from_slice(&(BYTES_PER_SECOND as u32).to_le_bytes());
    // Bytes per sample frame, bits per sample.
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&size.to_le_bytes());
    file.extend_from_slice(pcm);
    file
}

fn to_s16(sample: f64) -> i16 {
    (sample.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16
}

/// Signed 16-bit samples as floats.
pub fn i16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|s| f32::from(*s) / 32768.0).collect()
}

/// Unsigned 16-bit samples as floats.
pub fn u16_to_f32(samples: &[u16]) -> Vec<f32> {
    samples
        .iter()
        .map(|s| (f32::from(*s) - 32768.0) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    #[test]
    fn the_wav_file_is_a_header_and_then_the_samples() {
        let pcm: Vec<u8> = (0..32_000u32).map(|i| (i % 251) as u8).collect();
        let wav = wav_file(&pcm);
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()),
            36 + 32_000
        );
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        // PCM, mono, 16 kHz, 32 000 bytes a second, 2 bytes a frame, 16 bits.
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 32_000);
        assert_eq!(&wav[44..], &pcm[..]);
    }

    #[test]
    fn sixteen_kilohertz_mono_passes_through() {
        let mut resampler = MonoResampler::new(16_000, 1, 16_000);
        let mut out = Vec::new();
        resampler.push(&[0.0, 0.5, -0.5, 1.0, -1.0], &mut out);
        assert_eq!(samples(&out), [0, 16384, -16384, 32767, -32767]);
    }

    #[test]
    fn forty_eight_kilohertz_gives_a_third_of_the_samples() {
        let mut resampler = MonoResampler::new(48_000, 1, 16_000);
        let mut out = Vec::new();
        resampler.push(&vec![0.25; 48_000], &mut out);
        let pcm = samples(&out);
        assert_eq!(pcm.len(), 16_000);
        assert!(pcm.iter().all(|s| *s == 8192));
    }

    #[test]
    fn each_output_sample_is_the_mean_of_its_input() {
        let mut resampler = MonoResampler::new(48_000, 1, 16_000);
        let mut out = Vec::new();
        resampler.push(&[0.0, 0.3, 0.6, 1.0, 1.0, 1.0], &mut out);
        assert_eq!(samples(&out), [to_s16(0.3), 32767]);
    }

    #[test]
    fn a_rate_that_does_not_divide_keeps_the_length_of_the_audio() {
        let mut resampler = MonoResampler::new(44_100, 1, 16_000);
        let mut out = Vec::new();
        // Fed in uneven blocks, as a sound card does.
        let input = vec![0.5f32; 44_100];
        for block in input.chunks(441) {
            resampler.push(block, &mut out);
        }
        let pcm = samples(&out);
        assert!((15_999..=16_000).contains(&pcm.len()), "{}", pcm.len());
        assert!(pcm.iter().all(|s| (*s - 16384).abs() <= 1));
    }

    #[test]
    fn stereo_is_mixed_to_mono_even_when_a_block_cuts_a_frame() {
        let mut resampler = MonoResampler::new(16_000, 2, 16_000);
        let mut out = Vec::new();
        resampler.push(&[1.0, 0.0, 0.5], &mut out);
        resampler.push(&[-0.5, -1.0, -1.0], &mut out);
        assert_eq!(samples(&out), [16384, 0, -32767]);
    }

    #[test]
    fn a_lower_rate_is_stretched() {
        let mut resampler = MonoResampler::new(8_000, 1, 16_000);
        let mut out = Vec::new();
        resampler.push(&[0.5, -0.5], &mut out);
        assert_eq!(samples(&out), [16384, 16384, -16384, -16384]);
    }

    #[test]
    fn too_loud_input_is_clamped() {
        let mut resampler = MonoResampler::new(16_000, 1, 16_000);
        let mut out = Vec::new();
        resampler.push(&[3.0, -3.0, f32::NAN], &mut out);
        assert_eq!(samples(&out)[..2], [32767, -32767]);
    }

    #[test]
    fn integer_formats_become_floats() {
        assert_eq!(i16_to_f32(&[0, 16384, -32768]), [0.0, 0.5, -1.0]);
        assert_eq!(u16_to_f32(&[32768, 0, 49152]), [0.0, -1.0, 0.5]);
    }
}
