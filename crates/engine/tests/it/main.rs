//! The integration tests, one module per file, linked into one test binary.

#[cfg(feature = "denoise")]
mod denoise_cpu;
#[cfg(feature = "denoise")]
mod denoise_real;
mod as_shot_camera_raw;
mod orf_withdrawal;
mod preview_read;
