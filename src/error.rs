use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WatermarkError {
    #[error("invalid image dimensions: {0}")]
    InvalidImageDimensions(String),

    #[error("unsupported pixel format")]
    UnsupportedPixelFormat,

    #[error(
        "payload capacity exceeded: required {required_bits} bits, available {available_bits} bits"
    )]
    CapacityExceeded {
        required_bits: usize,
        available_bits: usize,
    },

    #[error("no watermark found")]
    NoWatermarkFound,

    #[error("wrong key or corrupted watermark")]
    WrongKeyOrCorrupted,

    #[error("unsupported payload version {0}")]
    UnsupportedVersion(u8),

    #[error("decode error: {0}")]
    DecodeError(String),

    #[error("invalid config: {0}")]
    InvalidConfig(String),
}
