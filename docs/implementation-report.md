# Implementation Report

## Summary

The library supports three carriers over borrowed RGB8/RGBA8 buffers. The original and resilient carriers use the same authenticated frame. The geometric carrier has a compact frame for short identifiers.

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
- optional geometric carrier that finds crops, rotations, scale, mirroring and perspective without the original image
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

### Geometric carrier

The writer defines the signal on a canonical canvas. It scales the picture to an area of 512 × 512 pixels with a side of at most 1000 pixels, and never enlarges it. The carrier has two parts.

- **Pilots.** 32 keyed sinusoids with 35% of the signal power. They tell the reader how the picture was transformed.
- **Data.** A keyed pseudorandom field with 65% of the power. Each block of 32 × 32 canonical pixels contains every coded bit, so any sufficiently large part of the picture has the complete identifier.

Writing:

1. Pad the identifier to 8, 12, 16, 20 or 24 bytes. Add a 32-bit keyed BLAKE3 tag that covers the class, the length and the bytes. Apply the key stream.
2. Apply a tail-biting convolutional code with rate 1/4 and constraint length 13.
3. Multiply the field by a visibility mask from the local brightness and gradient.
4. Measure the interference from the picture for each coded bit, before and after a simulated JPEG at quality 30. Use more signal for busy or fragile pictures, and less for smooth ones.
5. Give less amplitude to the bits that the picture already helps, and more to the bits that it disturbs. The mean power stays the same.
6. Add the change to the channels, with a part of the luma weights. Read the result back and return an error if the identifier is not exact.

Reading:

1. Divide local detail by an estimate of the local noise. Edges then do not outvote quiet areas.
2. Search the magnitudes of the spectrum for the pilots. They do not depend on the position. The first search covers all rotations, scales from 0.8 to 3.6, stretches and mirroring.
3. If that fails, undo up to 137 hypotheses for a perspective, from weak to strong, and search again. `WatermarkConfig::threads` applies to this step.
4. Correlate the phases of the pilots for the position. Refine all eight parameters of the projective map with Newton steps.
5. Divide each frequency by its noise power, collect the evidence for each coded bit, decode, and check the tag. Try four sets of weights and five payload classes for each map.

A read checks at most a few hundred candidates against the 32-bit tag. The probability of a false identifier in one image is approximately one in ten million. If you scan many images, also check that the identifier exists in your records.

### Compatibility

Use `resilient::capacity` with the new writer. The top-level capacity function reports the original format only. The geometric reader accepts its own format only. The resilient reader falls back to the original format with the supplied profile. If the old and new profiles differ, also try the original reader with the old configuration. Keep the corresponding key available for each format. Deploy readers before writers. Include the carrier and profile in external cache identifiers.

## Memory Behavior

The API borrows the input and returns an owned output buffer. The original carrier uses stack arrays for each tile. The resilient carrier stores four weight sets per axis, a fixed number of cell observations and bounded Viterbi state. Neither carrier needs a full floating-point copy of the image. The geometric carrier resizes the image while it reads the rows. It works on at most 2.56 million pixels and on fixed canvases of 1024 × 1024 values, so its working memory does not grow with larger images. The CLI also decodes the final JPEG for a read-back check in the resilient and geometric modes.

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
| Shifted crop / arbitrary crop | Geometric fixture tests |
| Arbitrary rotation, mirroring, perspective | Geometric fixture tests |
| Flat, saturated and synthetic pictures | Geometric tests check quality and recovery |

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

## Geometric mode measurements

The reference is [Pixel Seal](https://github.com/facebookresearch/videoseal), a neural watermark from Meta, at its default strength of 0.2. Its 256 raw bits carried the same 128 bits (a 96-bit identifier and a 32-bit tag) with a tail-biting convolutional code of rate 1/2 and constraint length 13. Its reader tried eight orientations. All reads were blind. The table counts exact identifiers.

The main set has 42 images: the 24 Kodak photographs and 18 other photographs, wallpapers and illustrations. They were used to tune the carrier. The second set has 29 other images, and 19 of them have a side of only 354 to 356 pixels. They did not influence the carrier or the strength. Their failures did lead to a better search for perspective.

| Set, strength | Edits | Geometric | Pixel Seal |
| --- | --- | ---: | ---: |
| Main, Medium (equal PSNR) | 28 standard | 1142/1176 | 1112/1176 |
| Main, Medium (equal PSNR) | 7 more geometric | 290/294 | 294/294 |
| Second, lowered to equal PSNR | 28 standard | 735/812 | 727/812 |
| Second, lowered to equal PSNR | 7 more geometric | 199/203 | 203/203 |
| Second, equal SSIMULACRA2 | 28 standard | 756/812 | 727/812 |
| Second, equal SSIMULACRA2 | 7 more geometric | 200/203 | 203/203 |
| Second, Medium | 28 standard | 764/812 | 727/812 |
| Second, Medium | 7 more geometric | 202/203 | 203/203 |

Edits with different results on the main set:

| Edit | Geometric | Pixel Seal |
| --- | ---: | ---: |
| Noise with a standard deviation of 10 | 42/42 | 40/42 |
| JPEG quality 30 | 41/42 | 40/42 |
| Crop to 50% of each side | 39/42 | 28/42 |
| Crop to 71%, resize to 70%, JPEG 60 | 38/42 | 35/42 |
| Half brightness, crop to 71%, JPEG 40 | 16/42 | 3/42 |
| Random perspective, corners move by up to 15% | 39/42 | 42/42 |
| Rotation by 33° | 41/42 | 42/42 |

These counts use one key. With two other keys, the combination of a crop to 71%, a resize to 70% and JPEG 60 gave 33/42 and 39/42. Differences of a few images are thus not significant.

Image quality, median and worst image. Higher is better for PSNR, SSIM and SSIMULACRA2. Lower is better for Butteraugli.

| Set and method | PSNR | SSIM | SSIMULACRA2 | Butteraugli (3-norm) |
| --- | ---: | ---: | ---: | ---: |
| Main, geometric Medium | 47.05 / 42.24 | 0.9945 / 0.9907 | 85.6 / 71.5 | 0.749 / 1.159 |
| Main, Pixel Seal | 47.03 / 42.23 | 0.9975 / 0.9943 | 84.9 / 74.9 | 0.770 / 0.926 |
| Second, geometric at equal PSNR | 46.65 / 43.19 | 0.9942 / 0.9615 | 87.6 / 78.0 | 0.632 / 0.934 |
| Second, geometric at equal SSIMULACRA2 | 45.55 / 42.07 | 0.9931 / 0.9529 | 85.6 / 74.9 | 0.724 / 1.069 |
| Second, Pixel Seal | 46.73 / 42.58 | 0.9963 / 0.9674 | 85.4 / 74.7 | 0.707 / 0.957 |
| Second, geometric Medium | 44.83 / 41.32 | 0.9922 / 0.9463 | 84.1 / 72.3 | 0.791 / 1.172 |

The writer uses more signal for small images, so their PSNR is lower at the same strength. Pixel Seal has the better SSIM on both sets.

No read of 126 attempts on unmarked images and 84 attempts with a wrong key returned an identifier.

Processor time and peak memory for one thread on an Apple silicon Mac. The memory includes the input and output pixels.

| Image | Embed | Read, marked | Read, not marked |
| --- | ---: | ---: | ---: |
| 1600 × 1200 | 0.3 s, 87 MB | 0.4 s, 50 MB | 6 s |
| 4032 × 3024 | 0.5 s, 170 MB | 0.4 s, 79 MB | 6 s |
| 8000 × 6000 | 0.8 s, 386 MB | 0.5 s, 188 MB | 6 s |

Limits:

- Of 42 photographs with a short side of 200 pixels, 34 were readable after JPEG 75. All were readable from 320 pixels.
- Strips with a ratio of 7:1 survived a crop to one half. Strips with a ratio of 10:1 did not.
- Identifiers of 24 bytes recovered 91 of 98 difficult cases, compared with 96 of 98 for 12 bytes.
- On the main set, a payload of 20 bytes recovered 1120 of 1176 standard edits at a median PSNR of 46.6 dB. The original carrier with 38 bytes of text, high strength and the balanced profile recovered 376 of 1176 at 41.1 dB. It cannot read any crop, resize, free rotation or mirrored copy.
- These tests do not include neural regeneration of the image, deliberate attacks on the watermark, or photographs of a screen with a real camera.

## Known Limitations

- the original and resilient carriers have no registration after shifted crops, borders or arbitrary rotations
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
