```text
PROJECT BRIEF FOR CODING AGENT

Repository to evaluate/port:
https://github.com/guofei9987/blind_watermark

High-level objective:
Build a production-ready Rust library for blind image watermarking. The library should accept an image buffer and text, embed a robust blind watermark into the image, and return a watermarked image buffer. It should also support extracting the embedded text from a watermarked image without needing the original image or original text.

Important terminology:
- “Blind” means extraction does not require the original image.
- Extraction should require only:
  1. the watermarked image buffer,
  2. the secret key/config,
  3. a compatible decoder version.
- Extraction should NOT require knowing the original text.
- The current Python repo requires knowing wm_shape / watermark bit length during extraction. The Rust production version should avoid this by embedding a robust self-describing header.
- Do NOT claim the result is absolutely “edit-proof.” That is impossible for arbitrary edits. Instead, target a documented robustness profile: survives defined transformations such as JPEG recompression, mild resizing, brightness/contrast changes, mild cropping, moderate noise, and similar real-world edits.

Current repo summary:
The Python repo implements a DWT-DCT-SVD blind watermark. The rough algorithm is:
1. Convert BGR image to YUV.
2. Apply Haar DWT per channel.
3. Use the CA / low-frequency subband.
4. Split CA into 4x4 blocks.
5. For each block:
   - DCT.
   - Optional coefficient shuffle based on password_img.
   - SVD.
   - Modify singular values according to one watermark bit.
   - Inverse SVD.
   - Inverse DCT.
6. Inverse DWT.
7. Convert YUV back to BGR.
8. Extract by repeating the transform and reading singular value quantization.

Known limitations of the Python repo:
- It is Python/NumPy/OpenCV/PyWavelets based.
- It uses many full-image intermediate arrays and per-block temporary objects.
- It requires wm_shape / watermark bit length during extraction.
- Text payload is essentially raw shuffled bits.
- It uses simple integer random seeds, not a production-grade key schedule.
- It has examples claiming robustness, but real-world edits such as messaging app recompression, screenshots, crops, and social media uploads can break extraction.
- Error handling uses assertions in places.
- Constructor prints notes globally; production library should not do this.

Main product goals:
1. Rust library crate, not just CLI.
2. Low-memory image-buffer API.
3. Fast deterministic embedding/extraction.
4. No dependency on Python.
5. Extraction does not require original text.
6. Extraction does not require original image.
7. Extraction does not require caller-provided watermark length.
8. Production-grade errors, tests, benchmarks, and docs.
9. Configurable robustness/quality tradeoff.
10. Clear documented limits.

Non-goals:
- Do not promise arbitrary edit-proof watermarking.
- Do not build a DRM system.
- Do not depend on the Python implementation at runtime.
- Do not require files on disk for the core API.
- Do not make a stateful class-style API that hides required config.

Recommended crate layout:
- blind_watermark_core
  Pure watermark algorithm over pixel buffers.
- blind_watermark_image
  Optional image decoding/encoding helpers using the Rust image ecosystem.
- blind_watermark_cli
  Optional CLI for manual testing.
- blind_watermark_ffi
  Optional future C/Python/Node/WASM bindings.

Preferred initial implementation can be a single crate with modules:
- src/lib.rs
- src/config.rs
- src/error.rs
- src/payload.rs
- src/ecc.rs
- src/prng.rs
- src/color.rs
- src/haar.rs
- src/dct.rs
- src/svd.rs
- src/embed.rs
- src/extract.rs
- src/attacks.rs for tests only
- benches/

Core public API target:

    pub struct WatermarkConfig {
        pub key: WatermarkKey,
        pub strength: WatermarkStrength,
        pub robustness: RobustnessProfile,
        pub color_mode: ColorMode,
        pub threads: ThreadConfig,
    }

    pub struct WatermarkKey {
        pub bytes: [u8; 32],
    }

    pub enum WatermarkStrength {
        Low,
        Medium,
        High,
        Custom {
            d1: f32,
            d2: Option<f32>,
        },
    }

    pub enum RobustnessProfile {
        Fast,
        Balanced,
        Robust,
    }

    pub enum ColorMode {
        LumaOnly,
        YuvChannels,
    }

    pub enum ThreadConfig {
        Auto,
        Single,
        Fixed(usize),
    }

    pub struct ImageBufferRef<'a> {
        pub data: &'a [u8],
        pub width: u32,
        pub height: u32,
        pub stride: usize,
        pub pixel_format: PixelFormat,
    }

    pub enum PixelFormat {
        Rgb8,
        Rgba8,
    }

    pub struct WatermarkedImage {
        pub data: Vec<u8>,
        pub width: u32,
        pub height: u32,
        pub stride: usize,
        pub pixel_format: PixelFormat,
    }

    pub fn embed_text(
        image: ImageBufferRef<'_>,
        text: &str,
        config: &WatermarkConfig,
    ) -> Result<WatermarkedImage, WatermarkError>;

    pub fn extract_text(
        image: ImageBufferRef<'_>,
        config: &WatermarkConfig,
    ) -> Result<String, WatermarkError>;

Also expose lower-level APIs:
- embed_payload(image, payload_bytes, config)
- extract_payload(image, config)
- capacity(image, config) -> CapacityInfo
- estimate_robust_capacity(image, config) -> CapacityInfo

Payload format:
The production version must not require wm_shape. Embed a robust self-describing payload:

Payload before ECC:
- magic bytes, for example BWMK
- format version, u8
- flags, u16
- payload length, u32
- payload type, u8, initially text_utf8
- nonce or salt, 96 or 128 bits if needed
- payload bytes
- checksum or keyed MAC

Recommended:
- Use a keyed MAC such as HMAC-SHA256 or keyed BLAKE3 over header + payload.
- Add CRC for quick corruption detection if useful.
- Add ECC around header and payload.
- Interleave ECC-coded bits across image blocks so local crops/noise do not destroy contiguous payload regions.
- Repeat the header many times across the image, or use a very robust header profile.

Key schedule:
- Input key should be 32 bytes.
- Derive independent subkeys for:
  1. block permutation,
  2. coefficient shuffling,
  3. payload whitening/encryption if used,
  4. MAC.
- Use a deterministic cryptographic PRNG or stream cipher, not simple integer seeds.
- Candidate approach: HKDF/BLAKE3 derive_key + ChaCha20/ChaCha20Rng.
- Do not use non-cryptographic RNG for production key-dependent placement.
- Ensure deterministic output for the same image/text/config/key unless nonce/randomness is explicitly enabled.

Algorithm implementation guidance:
Start with a faithful DWT-DCT-SVD port, then optimize.

Image geometry:
- Python’s effective capacity is roughly floor(width / 8) * floor(height / 8) raw bits per channel because it uses Haar DWT then 4x4 CA blocks.
- A Rust implementation can operate over 8x8 image tiles with local Haar DWT and 4x4 CA operations.
- Avoid allocating full CA arrays where possible.
- Preserve alpha channel unchanged for RGBA input.
- Output should keep the same width, height, and pixel format as input.

Color:
- Prefer luma-only mode first for less color distortion.
- Add YUV multi-channel mode later for higher robustness/capacity.
- Be explicit about RGB vs BGR. The Python repo uses OpenCV BGR; the Rust library should use RGB/RGBA unless clearly documented otherwise.

Transforms:
- Implement or use a small fixed-size Haar transform.
- Implement or use fixed-size 4x4 DCT/IDCT.
- For 4x4 SVD, benchmark options:
  1. nalgebra fixed-size SVD,
  2. custom small-matrix SVD,
  3. alternative quantization that avoids full SVD if quality/robustness remains acceptable.
- Avoid heap allocation inside per-block loops.
- Use stack arrays or small fixed-size matrices.
- Parallelize independent tiles with Rayon, but keep single-thread deterministic behavior available.

Embedding:
- For each selected block, embed one bit or a small symbol.
- Use quantization index modulation on singular values, similar to current d1/d2 logic.
- Configurable strength:
  - lower strength: less visual distortion, lower robustness;
  - higher strength: more robustness, more distortion.
- Before embedding, check capacity with ECC overhead.
- Return CapacityExceeded instead of silently truncating.

Extraction:
- Decode candidate bits from blocks.
- Deinterleave.
- ECC decode.
- Find and validate repeated header.
- Validate MAC/checksum.
- Return clear errors:
  - NoWatermarkFound
  - WrongKeyOrCorrupted
  - UnsupportedVersion
  - CapacityExceeded
  - InvalidImageDimensions
  - UnsupportedPixelFormat
  - DecodeError

Robustness profile:
Define a test matrix. At minimum:
- round trip no attack
- PNG encode/decode if image module exists
- JPEG recompression quality 95, 85, 75, 65
- resize down/up, for example 0.75x and back
- brightness +10%, -10%
- contrast changes
- small Gaussian noise
- mild crop, for example 5% border crop if geometric resync is implemented
- screenshot-like resampling, if feasible
- rotation only if geometric synchronization/recovery is implemented

Important:
- Do not claim crop/rotation robustness unless the tests prove it.
- For v1, it is acceptable to support JPEG/brightness/noise/resize and document limited crop/rotation support.
- Cropping and rotation are primarily synchronization problems. Consider adding synchronization markers, tiled repeated payload, or search-based alignment later.

Memory requirements:
Target:
- Core API should accept borrowed input buffer.
- Output can be Vec<u8>.
- Do not store multiple full float copies of the image.
- Avoid per-block Vec allocations.
- Per-thread scratch should be small.
- Benchmark peak memory on large images.

Performance requirements:
Measure:
- 1024x1024 RGB image embed/extract time.
- 1920x1080 RGB image embed/extract time.
- 4096x4096 RGB image embed/extract time.
- Single-thread and auto-thread modes.
- Compare against Python baseline if practical.
- Report throughput in megapixels/sec.
- Benchmark with realistic payload sizes, for example 32 bytes, 128 bytes, 1 KB.

Suggested dependencies:
Choose maintained crates after checking current ecosystem status. Candidate categories:
- image decoding/encoding: image crate, optional feature
- parallelism: rayon
- errors: thiserror
- hashing/MAC/KDF: blake3, hmac, sha2, hkdf, or equivalent
- deterministic PRNG: rand_chacha or stream-cipher based generator
- matrix math: nalgebra or custom fixed-size math
- CLI: clap
- benchmarks: criterion
- tests: proptest or similar if useful
- fuzzing: cargo-fuzz optional

Testing:
Create golden tests:
1. embed then extract short ASCII text.
2. embed then extract UTF-8 text, including emoji and CJK characters.
3. wrong key fails cleanly.
4. corrupted image fails cleanly or returns NoWatermarkFound.
5. capacity check rejects too-large payload.
6. alpha channel is preserved for RGBA.
7. deterministic mode returns identical output for same input/config/key.
8. visual distortion metrics are within threshold.

Quality metrics:
Implement optional test helpers:
- PSNR
- SSIM if practical
- bit error rate before ECC
- payload recovery success/failure

Acceptance criteria for v0.1:
- Rust crate builds with cargo test.
- Core API embeds/extracts text from RGB8 and RGBA8 buffers.
- Extraction does not require original text, original image, or wm_shape.
- Header + length + checksum/MAC implemented.
- Capacity check implemented.
- At least one ECC or repeated-payload strategy implemented.
- Round-trip tests pass for ASCII and UTF-8.
- Wrong-key test fails cleanly.
- Basic JPEG recompression test passes if image feature enabled.
- No panics on invalid input.
- Public API documented.
- README explains limits and does not promise edit-proof behavior.

Acceptance criteria for production-readiness:
- Attack test suite with documented pass/fail matrix.
- Benchmarks on multiple image sizes.
- Fuzz tests for decoder input.
- No unsafe code unless justified and audited.
- CI runs fmt, clippy, tests, benches optionally.
- Versioned payload format.
- Stable semantic versioning.
- Clear docs for capacity, robustness, and failure modes.
- Optional CLI for manual embed/extract.
- Optional bindings only after core crate is stable.

CLI target:
Commands:
- bwm embed --key <hex/base64> --text <text> --input in.png --output out.png --strength medium
- bwm extract --key <hex/base64> --input out.png
- bwm capacity --input in.png --profile balanced
- bwm bench --input in.png

CLI should be separate from core API and should not drive architecture.

Migration strategy from Python:
1. Read the Python files:
   - blind_watermark/blind_watermark.py
   - blind_watermark/bwm_core.py
   - blind_watermark/pool.py
2. Reproduce the current algorithm in Rust for a minimal round trip.
3. Create test vectors using Python if needed:
   - fixed image
   - fixed key/password
   - fixed payload
   - compare extraction, not necessarily byte-identical image output.
4. Add production payload/header/ECC.
5. Optimize memory layout.
6. Parallelize.
7. Add robustness tests.

Open design questions to resolve:
1. Should v1 support only RGB/RGBA raw buffers, or also grayscale?
2. Should image decoding/encoding be in the main crate or behind optional features?
3. What is the minimum target robustness profile?
4. What visual distortion is acceptable?
5. What maximum text length should be supported for common image sizes?
6. Should payload be encrypted, authenticated, or only authenticated?
7. Is deterministic output required, or can embedding use random nonce by default?
8. Is WASM support a requirement? If yes, avoid dependencies that block wasm32.

Recommended first task:
Create a new Rust crate with the core API and implement a minimal luma-only embed/extract round trip:
- RGB8/RGBA8 buffer input.
- Preserve alpha.
- Convert RGB to luma.
- Process 8x8 tiles.
- Haar DWT to 4x4 CA.
- 4x4 DCT.
- SVD-based bit embed/extract.
- Simple repeated payload + header first.
- Then replace the simple repetition with real ECC/interleaving.

Important implementation note:
The current Python code uses all three channels and repeated watermark bits over all available blocks. A production Rust implementation can start with luma-only for simplicity and visual quality, then add multi-channel redundancy as a robustness profile.

Documentation language:
Use “robust blind watermark” instead of “edit-proof watermark.”
Example wording:
“This library embeds a blind watermark that can be extracted without the original image. Robustness is probabilistic and depends on image size, payload size, watermark strength, and the transformations applied after embedding. No watermark can survive arbitrary destructive edits.”

Deliverables:
1. Rust crate source code.
2. README with API examples.
3. CLI example if time allows.
4. Unit tests.
5. Robustness tests.
6. Benchmarks.
7. A short report summarizing:
   - algorithm implemented,
   - memory behavior,
   - speed results,
   - robustness matrix,
   - known limitations,
   - next steps.
```
