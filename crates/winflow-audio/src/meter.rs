//! Lock-free audio level and multi-bar waveform meter for the HUD pill.

use std::sync::atomic::{AtomicU32, Ordering};

/// Number of equalizer bars rendered in the Wispr Flow-style HUD pill.
pub const BAND_COUNT: usize = 12;

/// Bell-shaped gain weights so center bars peak naturally higher than outer bars.
const ENVELOPE_WEIGHTS: [f32; BAND_COUNT] = [
    0.46, 0.58, 0.72, 0.86, 0.96, 1.00, 1.00, 0.96, 0.86, 0.72, 0.58, 0.46,
];

/// Lock-free, zero-allocation meter updated on the audio callback thread and read at
/// monitor refresh rate by the Rune overlay.
#[derive(Debug)]
pub struct AudioMeter {
    bands: [AtomicU32; BAND_COUNT],
    rms: AtomicU32,
    peak: AtomicU32,
}

impl Default for AudioMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioMeter {
    pub fn new() -> Self {
        Self {
            bands: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            rms: AtomicU32::new(0.0_f32.to_bits()),
            peak: AtomicU32::new(0.0_f32.to_bits()),
        }
    }

    /// Updates RMS, peak, and 12 smoothed waveform bands from a mono `f32` PCM chunk.
    pub fn update_from_mono(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }

        let mut sum_sq = 0.0_f32;
        let mut peak = 0.0_f32;
        for &s in samples {
            let abs = s.abs();
            if abs > peak {
                peak = abs;
            }
            sum_sq += s * s;
        }
        let rms = (sum_sq / samples.len() as f32).sqrt();
        self.rms.store(rms.to_bits(), Ordering::Release);
        self.peak.store(peak.to_bits(), Ordering::Release);

        // Compute dynamic slice energies so bars ripple organically with speech syllables.
        let slice_len = samples.len().checked_div(BAND_COUNT).unwrap_or(1).max(1);
        for (i, (&weight, band_atom)) in ENVELOPE_WEIGHTS.iter().zip(self.bands.iter()).enumerate() {
            let start = (i.saturating_mul(slice_len)).min(samples.len());
            let end = if i.saturating_add(1) == BAND_COUNT {
                samples.len()
            } else {
                (i.saturating_add(1).saturating_mul(slice_len)).min(samples.len())
            };

            let slice_rms = match samples.get(start..end) {
                Some(window) if !window.is_empty() => {
                    let sq: f32 = window.iter().map(|&x| x * x).sum();
                    (sq / window.len() as f32).sqrt()
                }
                _ => rms,
            };

            // Logarithmic-feel boost tailored for typical speech amplitudes (0.01..0.25).
            let blended = (slice_rms * 0.65 + rms * 0.35) * 6.5;
            let shaped = (blended.sqrt() * weight).clamp(0.0, 1.0);

            let prev = f32::from_bits(band_atom.load(Ordering::Acquire));
            let smoothed = if shaped >= prev {
                prev + (shaped - prev) * 0.68
            } else {
                prev * 0.78 + shaped * 0.22
            };
            band_atom.store(smoothed.clamp(0.0, 1.0).to_bits(), Ordering::Release);
        }
    }

    /// Reads all 12 smoothed band values (`0.0..=1.0`).
    pub fn snapshot(&self) -> [f32; BAND_COUNT] {
        std::array::from_fn(|i| {
            self.bands
                .get(i)
                .map_or(0.0, |atom| f32::from_bits(atom.load(Ordering::Acquire)))
        })
    }

    pub fn rms(&self) -> f32 {
        f32::from_bits(self.rms.load(Ordering::Acquire))
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Acquire))
    }

    /// Resets all bands and levels to zero (called when capture stops).
    pub fn reset(&self) {
        let zero = 0.0_f32.to_bits();
        self.rms.store(zero, Ordering::Release);
        self.peak.store(zero, Ordering::Release);
        for band in &self.bands {
            band.store(zero, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_reacts_to_signal_and_resets() {
        let meter = AudioMeter::new();
        let signal: Vec<f32> = (0..512).map(|i| (i as f32 * 0.12).sin() * 0.2).collect();
        meter.update_from_mono(&signal);
        let snap = meter.snapshot();
        assert!(meter.rms() > 0.05);
        assert!(snap[5] > snap[0], "center bars weight higher than edges");

        meter.reset();
        assert_eq!(meter.rms(), 0.0);
        assert_eq!(meter.snapshot(), [0.0; BAND_COUNT]);
    }
}
