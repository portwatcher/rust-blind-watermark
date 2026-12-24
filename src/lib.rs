#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod color;
mod config;
mod dct;
mod embed;
mod error;
mod extract;
pub mod geometric;
mod haar;
mod payload;
mod prng;
pub mod resilient;

pub use config::{
    CapacityInfo, ColorMode, ImageBufferRef, PixelFormat, RobustnessProfile, ThreadConfig,
    WatermarkConfig, WatermarkKey, WatermarkStrength, WatermarkedImage,
};
pub use embed::{capacity, embed_payload, embed_text, estimate_robust_capacity};
pub use error::WatermarkError;
pub use extract::{extract_payload, extract_text};
