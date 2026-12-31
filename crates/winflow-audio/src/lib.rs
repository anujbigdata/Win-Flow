//! WASAPI microphone capture, 16 kHz mono resampling, and lock-free HUD waveform metering.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod capture;
pub mod meter;
pub mod resample;

pub use capture::{AudioCaptureError, AudioDeviceInfo, CaptureSession, list_capture_devices};
pub use meter::{AudioMeter, BAND_COUNT};
pub use resample::{downmix_to_mono, resample_to_16k, to_16k_mono};
