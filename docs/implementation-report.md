# Implementation Report

## Summary

The library supports two carriers over borrowed RGB8/RGBA8 buffers. Both use the same authenticated frame.

Implemented:

- core public API from the design brief
- `WatermarkConfig`, `WatermarkKey`, strength/profile/color/thread config types
- raw `ImageBufferRef` input and owned `WatermarkedImage` output
- RGB8 and RGBA8 support
- exact RGBA alpha preservation
- capacity reporting
- self-describing payload header with embedded length
- keyed BLAKE3 MAC over header and payload
- key-derived payload whitening
- deterministic key-derived tile permutation
- repeated-bit recovery controlled by `RobustnessProfile`
- luma-only local Haar + 4x4 DCT coefficient-pair embedding
- optional relative grid with convolutional coding, spatial interleaving and soft-decision recovery
- no unsafe code
- unit and integration tests for round trip, UTF-8, binary payloads, wrong key, capacity, alpha, determinism, invalid images, brightness, small noise, and fixture JPEG editing through the `bwm` binary

## Algorithm

The original implementation processes 8x8 tiles. For each selected tile, it converts RGB/RGBA to luma, runs a one-level local Haar transform, applies a 4x4 DCT to the low-frequency subband, and embeds one bit by enforcing a margin between two mid-frequency coefficients. The inverse transforms produce a target luma tile, and RGB channels are shifted by the resulting luma delta.

### Resilient carrier

The encoder splits each axis into 72 equal intervals in relative coordinates. A full-frame resize retains these coordinates. A crop or new border moves them. The writer needs four pixels per interval. The reader needs at least three.

1. Pad the whitened frame to the profile's fixed frame size. The original authenticated length still identifies the payload.
2. Apply a rate 1/3 convolutional code with constraint length 7, octal generators 171, 133 and 165, and six zero tail bits.
3. Spread the coded bits across a keyed permutation of the grid. The profile selects one, two or three placements per coded bit. The net capacity excludes the tail and the 28-byte frame header.
4. Project luma onto a separable sinusoidal pattern. Vary its phase by cell to reduce visible repetition. Estimate texture after subtracting the projected energy. Adjust the target for cell size, texture and clipping. Skip strong edges and limit each channel change to 20 levels.
5. Verify the exact payload and type in the output buffer. Return an error on a failed check.

The reader combines the signed evidence from each group of cells. Strong, conflicting edges can contribute zero evidence. The 64-state Viterbi decoder reconstructs one frame. If authentication fails, a second pass accounts for signal attenuation. Both passes require the original header and MAC checks.

### Compatibility

Use `resilient::capacity` with the new writer. The top-level capacity function reports the original format only. The resilient reader falls back to the original format with the supplied profile. If the old and new profiles differ, also try the original reader with the old configuration. Keep the corresponding key available for each format. Deploy readers before writers. Include the carrier and profile in external cache identifiers.

## Memory Behavior

The API borrows the input and returns an owned output buffer. The original carrier uses stack arrays for each tile. The resilient carrier stores four weight sets per axis, a fixed number of cell observations and bounded Viterbi state. Neither carrier needs a full floating-point copy of the image. The CLI also decodes the final JPEG for a resilient read-back check.

## Robustness Matrix

Current tests:

| Transformation | Status |
| --- | --- |
| No attack | Covered |
| UTF-8 payload | Covered |
| Wrong key | Covered |
| Mild brightness increase | Covered |
| Small deterministic noise | Covered |
| JPEG recompression | Covered by fixture test at quality 85 |
| Full-frame downscale | Resilient fixture test at 50% of each dimension after central replacement and JPEG encoding |
| MI-GAN local inpainting | Optional resilient fixture test, with JPEG and 75% downscale |
| Saturated backgrounds | Resilient tests cover black and white images with JPEG quality 80 |
| Old images | Resilient reader tests cover original text, binary and JPEG images |
| Same-canvas border crop damage | Covered by fixture test at 10% width/height loss |
| Visible occlusion | Covered by fixture test with diagonal scars and a dark rectangle |
| 180-degree rotation | Covered by CLI orientation fallback |
| Shifted crop / arbitrary crop | Not claimed |
| Arbitrary rotation | Not claimed |

## Local recovery measurements

An application-level comparison used a 38-byte synthetic text payload, high strength and progressive JPEG quality 95. It added a visible mark first. [MI-GAN](https://github.com/Picsart-AI-Research/MI-GAN) then filled the rectangle around that mark. The test encoded the result as JPEG at quality 95. A separate output used triangle filtering to resize both dimensions to 75% before that final encoding.

The first set combined the repository fixture, two synthetic textures and six [scikit-image samples](https://scikit-image.org/docs/stable/api/skimage.data.html) called astronaut, brick, camera, chelsea, coffee and rocket. Each image had two mark positions and ten test keys. A separate set used grass, gravel, Hubble Deep Field and moon, with a fixed key, ten identifiers and both positions. The table counts exact authenticated message matches over all attempts, including any initial read failure.

| Set and output | Original Balanced | Resilient Balanced | Resilient Robust |
| --- | ---: | ---: | ---: |
| First set, before editing | 179/180 | 180/180 | 180/180 |
| First set, inpainting and JPEG | 33/180 | 180/180 | 180/180 |
| First set, inpainting, resize and JPEG | 0/180 | 178/180 | 180/180 |
| Separate set, inpainting and JPEG | 14/80 | Not measured | 80/80 |
| Separate set, inpainting, resize and JPEG | 0/80 | Not measured | 80/80 |

These are repeated trials on 13 source images with a single inpainting model. The optional repository test exercises one fixed mask independently of the application. It does not reproduce the complete table.

Two trade-offs matter for deployment.

- Image quality varies with content. On the 1920 × 800 illustration with a center mark, pre-encoding PSNR against the visible-only pixels was about 45.8 dB with original Balanced and 40.3 dB with resilient Robust. Lower PSNR means more pixel changes.
- The model can change pixels outside the mask. In a separate stress test, the [TAESD neural autoencoder](https://github.com/madebyollin/taesd) reconstructed the full image after inpainting. Resilient Robust recovered 4/4 messages on the illustration, 0/3 on a 512 × 512 photograph and 0/3 on a 1024 × 1024 synthetic texture after JPEG encoding. A neural codec round trip does not test full diffusion generation.

## Known Limitations

- no general registration after shifted crops, borders or arbitrary rotations
- full-frame neural reconstruction can destroy evidence outside an edit mask
- very dense textures and small cells can reduce reliability
- image decoding/encoding currently exists only in the `bwm` binary path
- the original `RobustnessProfile::Robust` uses 75 placements per bit. The resilient profile of the same name uses three placements per coded bit
- no Rayon parallelism yet
- no criterion benchmarks yet
- `ColorMode::YuvChannels` is reserved and returns a config error

## Next Steps

1. Move image decoding/encoding helpers behind an optional library feature.
2. Measure recovery on additional editing models and independently sourced images.
3. Benchmark 1024x1024, 1920x1080, and 4096x4096 images.
4. Add optional parallel tile processing while preserving single-thread determinism.
5. Evaluate an SVD-based embedder against the current DCT pair quantizer.
