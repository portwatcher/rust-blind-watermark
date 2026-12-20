# bwm

`bwm` is a Rust library for embedding and extracting a blind text or byte payload from raw RGB8/RGBA8 image buffers.

## Quick Start

Add the crate from crates.io:

```sh
cargo add bwm
```

In Rust code, import it as `bwm`:

```rust
use bwm::{
    embed_text, extract_text, ColorMode, ImageBufferRef, PixelFormat, RobustnessProfile,
    ThreadConfig, WatermarkConfig, WatermarkKey, WatermarkStrength,
};

let width = 384;
let height = 384;
let stride = width * 3;
let image = vec![128u8; stride * height];

let config = WatermarkConfig {
    key: WatermarkKey::from_bytes([7u8; 32]),
    strength: WatermarkStrength::High,
    robustness: RobustnessProfile::Balanced,
    color_mode: ColorMode::LumaOnly,
    threads: ThreadConfig::Single,
};

let input = ImageBufferRef {
    data: &image,
    width: width as u32,
    height: height as u32,
    stride,
    pixel_format: PixelFormat::Rgb8,
};

let watermarked = embed_text(input, "hello watermark", &config)?;
let recovered = extract_text(watermarked.as_ref(), &config)?;
assert_eq!(recovered, "hello watermark");
# Ok::<(), bwm::WatermarkError>(())
```

Blind means extraction requires only the watermarked image buffer and the same key/config. It does not require the original image, original text, or caller-provided watermark length.

The top-level API uses the original Haar and DCT carrier. For short identifiers that must survive local edits and full-frame resizing, this source tree also provides an opt-in `resilient` module. It does not require a model at runtime.

## Resilient mode

Use the same key, strength and profile for reading and writing. Install the new reader before enabling the new writer. The new reader also checks the original format. Existing readers cannot read the new carrier. An upgrade does not change the protection on previously issued images.

```rust
use bwm::{resilient, ImageBufferRef, PixelFormat, WatermarkConfig, WatermarkKey, WatermarkStrength};

let pixels = vec![128; 384 * 384 * 3];
let image = ImageBufferRef::new(&pixels, 384, 384, 384 * 3, PixelFormat::Rgb8);
let mut config = WatermarkConfig::new(WatermarkKey::from_bytes([7; 32])); // Test key only
config.strength = WatermarkStrength::High;
let info = resilient::capacity(image, &config)?;
assert_eq!(info.max_payload_bytes, 79);
let marked = resilient::embed_text(image, "example-id", &config)?;
assert_eq!(resilient::extract_text(marked.as_ref(), &config)?, "example-id");
# Ok::<(), bwm::WatermarkError>(())
```

Use `resilient::embed_payload` and `resilient::extract_payload` for binary data. Check length in bytes, including for UTF-8. A fixed grid gives each profile a fixed net capacity.

| Profile | Copies per coded bit | Maximum payload |
| --- | ---: | ---: |
| Fast | 1 | 187 bytes |
| Balanced | 2 | 79 bytes |
| Robust | 3 | 43 bytes |

Both input dimensions must be at least 288 pixels. The reader can attempt recovery down to 216 pixels per side. These limits specify when processing can start. Recovery depends on the image and the edits. Higher strength can introduce texture on smooth areas. Test visual quality and recovery together.

The encoder reads back the output pixels and returns `DecodeError` if it cannot recover the exact payload. If your application encodes JPEG or another lossy format, decode and check the final bytes too. The CLI does this for resilient JPEGs before it opens the output file.

## API Surface

- `embed_text(image, text, config) -> Result<WatermarkedImage, WatermarkError>`
- `extract_text(image, config) -> Result<String, WatermarkError>`
- `embed_payload(image, payload_bytes, config) -> Result<WatermarkedImage, WatermarkError>`
- `extract_payload(image, config) -> Result<Vec<u8>, WatermarkError>`
- `capacity(image, config) -> Result<CapacityInfo, WatermarkError>`
- `estimate_robust_capacity(image, config) -> Result<CapacityInfo, WatermarkError>`

The core API works on borrowed input buffers and returns an owned output buffer. RGBA alpha bytes are preserved exactly.

## CLI

The crate also builds a small `bwm` binary for JPEG-oriented smoke tests:

```sh
cargo run --bin bwm -- embed \
  --key 0707070707070707070707070707070707070707070707070707070707070707 \
  --input tests/fixtures/test.jpg \
  --output tests/artifacts/test-watermarked.jpg \
  --text 'bwm-ok-2026'

cargo run --bin bwm -- extract \
  --key 0707070707070707070707070707070707070707070707070707070707070707 \
  --input tests/artifacts/test-watermarked.jpg
```

Pass `--resilient` to `embed`, `extract` and `capacity` to select the new mode. The CLI defaults to `--strength high --robustness robust`. The library constructor defaults to medium strength and the balanced profile.

`bwm extract` tries the original image orientation plus 180, 90, and 270 degree rotations. It does not perform arbitrary crop resynchronization.

### Optional local AI test

The regular Rust tests run without a model. The optional test uses the [MI-GAN ONNX pipeline](https://github.com/Picsart-AI-Research/MI-GAN) to replace the central 12.5% of the fixture. It checks the entire message after JPEG encoding, at the original size and at 75% of each dimension. The test checks the model digest and runs inference locally. Its results apply to this fixture and edit only.

```sh
mkdir -p target/migan
npm install --prefix "$PWD/target/migan" --ignore-scripts --no-save --no-package-lock onnxruntime-node@1.24.3
export NODE_PATH="$PWD/target/migan/node_modules"
export BWM_MIGAN_MODEL="$PWD/target/migan/migan.onnx"
curl -fL https://huggingface.co/andraniksargsyan/migan/resolve/406830d0fa60666da0071c342ad2fbc8f30c5c64/migan_pipeline_v2.onnx -o "$BWM_MIGAN_MODEL"
cargo test --locked --release --test resilient migan -- --ignored
```

## CI And Release

GitHub Actions are configured for:

- CI on pushes, pull requests, and manual dispatch: format check, Clippy, full tests, and the explicit JPEG robustness test.
- Release on `v*.*.*` tags: verify, build `bwm` release binaries for Linux x86_64, macOS x86_64, macOS aarch64, and Windows x86_64, attach them to the GitHub release, and publish the crate to crates.io.

crates.io publishing prefers crates.io Trusted Publishing through GitHub Actions OIDC. For first-time publishing, create a fresh crates.io API token and store it as a repository secret named `CARGO_REGISTRY_TOKEN`.

## Payload Format

Before embedding, payload bytes are framed as:

- magic bytes: `BWMK`
- format version: `1`
- flags: `u16`
- payload length: `u32`
- payload type: text UTF-8 or binary
- keyed BLAKE3 MAC truncated to 128 bits
- payload bytes

Both modes use the same authenticated frame. Extraction recovers the frame, removes whitening, then checks the header and MAC before returning data.

## Robustness Profile

Robustness is probabilistic and depends on image size, payload size, strength, and the transformations applied after embedding.

Current tested behavior covers:

- no-attack RGB/RGBA round trips
- UTF-8 text round trips
- wrong-key failures
- capacity rejection
- alpha preservation
- deterministic output
- mild brightness and small deterministic noise tests
- fixture JPEG embed/edit/extract through the `bwm` binary, including JPEG quality-85 re-encoding, 10% same-canvas border crop damage, visible diagonal and rectangular occlusion, stronger brightness/contrast/noise changes, and a 180-degree rotated edited JPEG

The original `Robust` profile uses 75 copies per bit. It has much lower payload capacity than `Fast` or `Balanced`. Evaluate both modes on your own image set and export pipeline.

## Implementation Notes

For each selected 8x8 tile, the original implementation:

1. converts RGB/RGBA pixels to luma,
2. applies one local Haar transform,
3. applies a 4x4 DCT to the low-frequency subband,
4. embeds one bit by enforcing an ordering margin between two mid-frequency DCT coefficients,
5. applies inverse DCT and inverse Haar,
6. shifts RGB channels by the resulting luma delta while leaving alpha unchanged.

The resilient carrier uses a 72 × 72 grid in relative coordinates. It spreads convolutionally coded bits across the grid and adjusts the local luma signal for texture and clipping. The reader combines confidence values and runs a Viterbi decoder. See [the implementation report](docs/implementation-report.md) for the format and test limits.

## Limits

Localized inpainting and whole-image regeneration have different effects. Regeneration can change the signal in every cell. Cropping, padding, rotation, strong blur, clipping and heavy compression can also prevent recovery. A failed extraction does not establish that the original was unmarked.

Use the capacity function for your selected mode. Prefer a short opaque identifier if the application can resolve it on the server.
