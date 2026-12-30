//! Channel downmixing and 16 kHz resampling for TinyASR.

/// Converts interleaved `f32` PCM frames to mono `f32`.
pub fn downmix_to_mono(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let ch = usize::from(channels.max(1));
    if ch == 1 {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / ch;
    let inv = 1.0 / ch as f32;
    let mut mono = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let sum: f32 = frame.iter().copied().sum();
        mono.push(sum * inv);
    }
    mono
}

/// Converts interleaved `f32` audio at `(sample_rate, channels)` into mono `16_000 Hz`.
pub fn to_16k_mono(interleaved: &[f32], sample_rate: u32, channels: u16) -> Vec<f32> {
    if interleaved.is_empty() {
        return Vec::new();
    }
    let mono = downmix_to_mono(interleaved, channels);
    resample_to_16k(&mono, sample_rate)
}

/// Resamples mono `f32` audio from `from_rate` to TinyASR's `16_000 Hz` sample rate.
pub fn resample_to_16k(samples: &[f32], from_rate: u32) -> Vec<f32> {
    if from_rate == tinyasr::SAMPLE_RATE || samples.is_empty() {
        return samples.to_vec();
    }
    tinyasr::lid::resample(samples, from_rate, tinyasr::SAMPLE_RATE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_and_resample_48k_stereo_to_16k_mono() {
        // 480 stereo frames (10 ms @ 48 kHz) -> 160 mono frames (10 ms @ 16 kHz)
        let mut stereo = Vec::with_capacity(480 * 2);
        for i in 0..480 {
            let v = (i as f32 * 0.05).sin() * 0.5;
            stereo.push(v);
            stereo.push(v);
        }
        let out = to_16k_mono(&stereo, 48_000, 2);
        assert_eq!(out.len(), 160);
    }

    #[test]
    fn passthrough_at_16khz_mono() {
        let input = vec![0.25_f32, -0.5, 0.75];
        assert_eq!(to_16k_mono(&input, 16_000, 1), input);
    }
}
