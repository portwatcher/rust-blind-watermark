use std::{env, fs, path::PathBuf, process};

use bwm::{
    geometric, resilient, CapacityInfo, ColorMode, ImageBufferRef, PixelFormat, RobustnessProfile,
    ThreadConfig, WatermarkConfig, WatermarkError, WatermarkKey, WatermarkStrength,
    WatermarkedImage,
};
use image::{codecs::jpeg::JpegEncoder, imageops, ImageReader, RgbImage};

fn main() {
    if let Err(err) = run() {
        eprintln!("bwm: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or_else(usage)?;
    let options = Options::parse(args.collect())?;
    let format = options.format;

    match command.as_str() {
        "embed" => {
            let config = options.config()?;
            let input = options
                .input
                .ok_or_else(|| "--input is required".to_string())?;
            let output = options
                .output
                .ok_or_else(|| "--output is required".to_string())?;
            let text = options
                .text
                .ok_or_else(|| "--text is required".to_string())?;

            let image = load_rgb8(&input)?;
            let image_ref = rgb_ref(&image);
            let available = match format.capacity(image_ref, &config) {
                Some(info) => info.map_err(|err| err.to_string())?.max_payload_bytes,
                None => geometric::MAX_PAYLOAD,
            };
            if text.len() > available {
                return Err(format!(
                    "payload is {} bytes, but robust capacity is {available} bytes",
                    text.len(),
                ));
            }

            let marked = format
                .embed(image_ref, &text, &config)
                .map_err(|err| err.to_string())?;
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, options.quality)
                .encode(
                    &marked.data,
                    marked.width,
                    marked.height,
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|err| format!("failed to encode {}: {err}", output.display()))?;
            if format != Format::Standard {
                let decoded = image::load_from_memory(&jpeg)
                    .map_err(|err| err.to_string())?
                    .into_rgb8();
                if format.extract(rgb_ref(&decoded), &config).as_deref() != Ok(text.as_str()) {
                    return Err("JPEG read-back failed. Try a higher quality or strength.".into());
                }
            }
            fs::write(&output, jpeg)
                .map_err(|err| format!("failed to write {}: {err}", output.display()))?;
        }
        "extract" => {
            let config = options.config()?;
            let input = options
                .input
                .ok_or_else(|| "--input is required".to_string())?;
            let image = load_rgb8(&input)?;
            let text = extract_with_orientation_fallback(&image, &config, format)?;
            print!("{text}");
        }
        "capacity" => {
            let config = options.config()?;
            let input = options
                .input
                .ok_or_else(|| "--input is required".to_string())?;
            let image = load_rgb8(&input)?;
            let Some(info) = format.capacity(rgb_ref(&image), &config) else {
                println!("max_payload_bytes: {}", geometric::MAX_PAYLOAD);
                return Ok(());
            };
            let info = info.map_err(|err| err.to_string())?;
            println!("tiles: {}", info.tile_count);
            println!("repetition_factor: {}", info.repetition_factor);
            println!("max_payload_bytes: {}", info.max_payload_bytes);
        }
        _ => return Err(usage()),
    }

    Ok(())
}

/// Watermark formats. A reader must use the format of the writer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Standard,
    Resilient,
    Geometric,
}

impl Format {
    /// Capacity that depends on the image. The geometric format has none.
    fn capacity(
        self,
        image: ImageBufferRef<'_>,
        config: &WatermarkConfig,
    ) -> Option<Result<CapacityInfo, WatermarkError>> {
        match self {
            Self::Standard => Some(bwm::capacity(image, config)),
            Self::Resilient => Some(resilient::capacity(image, config)),
            Self::Geometric => None,
        }
    }

    fn embed(
        self,
        image: ImageBufferRef<'_>,
        text: &str,
        config: &WatermarkConfig,
    ) -> Result<WatermarkedImage, WatermarkError> {
        match self {
            Self::Standard => bwm::embed_text(image, text, config),
            Self::Resilient => resilient::embed_text(image, text, config),
            Self::Geometric => geometric::embed_text(image, text, config),
        }
    }

    fn extract(
        self,
        image: ImageBufferRef<'_>,
        config: &WatermarkConfig,
    ) -> Result<String, WatermarkError> {
        match self {
            Self::Standard => bwm::extract_text(image, config),
            Self::Resilient => resilient::extract_text(image, config),
            Self::Geometric => geometric::extract_text(image, config),
        }
    }
}

fn extract_with_orientation_fallback(
    image: &RgbImage,
    config: &WatermarkConfig,
    format: Format,
) -> Result<String, String> {
    let first = format.extract(rgb_ref(image), config);
    // The geometric reader finds every rotation itself.
    if first.is_ok() || format == Format::Geometric {
        return first.map_err(|err| err.to_string());
    }

    if let Ok(text) = format.extract(rgb_ref(&imageops::rotate180(image)), config) {
        return Ok(text);
    }

    if let Ok(text) = format.extract(rgb_ref(&imageops::rotate90(image)), config) {
        return Ok(text);
    }

    format
        .extract(rgb_ref(&imageops::rotate270(image)), config)
        .map_err(|err| err.to_string())
}

fn rgb_ref(image: &RgbImage) -> ImageBufferRef<'_> {
    let (width, height) = image.dimensions();
    ImageBufferRef::new(
        image.as_raw(),
        width,
        height,
        (width as usize) * 3,
        PixelFormat::Rgb8,
    )
}

#[derive(Debug)]
struct Options {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    key: Option<WatermarkKey>,
    text: Option<String>,
    strength: WatermarkStrength,
    robustness: RobustnessProfile,
    format: Format,
    quality: u8,
}

impl Options {
    fn parse(args: Vec<String>) -> Result<Self, String> {
        let mut options = Self {
            input: None,
            output: None,
            key: None,
            text: None,
            strength: WatermarkStrength::High,
            robustness: RobustnessProfile::Robust,
            format: Format::Standard,
            quality: 100,
        };

        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--resilient" => options.format = Format::Resilient,
                "--geometric" => options.format = Format::Geometric,
                "--input" => options.input = Some(next_path(&mut args, "--input")?),
                "--output" => options.output = Some(next_path(&mut args, "--output")?),
                "--key" => {
                    let key = next_value(&mut args, "--key")?;
                    options.key =
                        Some(WatermarkKey::from_hex(&key).map_err(|err| err.to_string())?);
                }
                "--text" => options.text = Some(next_value(&mut args, "--text")?),
                "--strength" => {
                    let value = next_value(&mut args, "--strength")?;
                    options.strength = parse_strength(&value)?;
                }
                "--robustness" => {
                    let value = next_value(&mut args, "--robustness")?;
                    options.robustness = parse_robustness(&value)?;
                }
                "--quality" => {
                    let value = next_value(&mut args, "--quality")?;
                    let quality = value
                        .parse::<u8>()
                        .map_err(|_| "--quality must be an integer from 1 to 100".to_string())?;
                    if !(1..=100).contains(&quality) {
                        return Err("--quality must be from 1 to 100".to_string());
                    }
                    options.quality = quality;
                }
                "--help" | "-h" => return Err(usage()),
                unknown => return Err(format!("unknown argument: {unknown}\n{}", usage())),
            }
        }

        Ok(options)
    }

    fn config(&self) -> Result<WatermarkConfig, String> {
        Ok(WatermarkConfig {
            key: self.key.ok_or_else(|| "--key is required".to_string())?,
            strength: self.strength,
            robustness: self.robustness,
            color_mode: ColorMode::LumaOnly,
            threads: ThreadConfig::Single,
        })
    }
}

fn load_rgb8(path: &PathBuf) -> Result<RgbImage, String> {
    Ok(ImageReader::open(path)
        .map_err(|err| format!("failed to open {}: {err}", path.display()))?
        .decode()
        .map_err(|err| format!("failed to decode {}: {err}", path.display()))?
        .into_rgb8())
}

fn next_value(args: &mut impl Iterator<Item = String>, name: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{name} requires a value"))
}

fn next_path(args: &mut impl Iterator<Item = String>, name: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(next_value(args, name)?))
}

fn parse_strength(value: &str) -> Result<WatermarkStrength, String> {
    match value {
        "low" => Ok(WatermarkStrength::Low),
        "medium" => Ok(WatermarkStrength::Medium),
        "high" => Ok(WatermarkStrength::High),
        _ => Err("--strength must be low, medium, or high".to_string()),
    }
}

fn parse_robustness(value: &str) -> Result<RobustnessProfile, String> {
    match value {
        "fast" => Ok(RobustnessProfile::Fast),
        "balanced" => Ok(RobustnessProfile::Balanced),
        "robust" => Ok(RobustnessProfile::Robust),
        _ => Err("--robustness must be fast, balanced, or robust".to_string()),
    }
}

fn usage() -> String {
    "usage:
  bwm embed --key <64-hex> --text <text> --input <in.jpg> --output <out.jpg> [--quality 100]
  bwm extract --key <64-hex> --input <watermarked.jpg>
  bwm capacity --key <64-hex> --input <in.jpg>
  All commands accept [--resilient|--geometric] [--robustness fast|balanced|robust] [--strength low|medium|high]"
        .to_string()
}
