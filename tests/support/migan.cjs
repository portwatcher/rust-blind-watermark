// Optional local inference for the fixed test fixture in tests/migan.rs.
// The model and its runtime are external to the Rust crate.
const fs = require('node:fs');
const { createHash } = require('node:crypto');
const ort = require('onnxruntime-node');

async function run() {
  const model = fs.readFileSync(process.env.BWM_MIGAN_MODEL);
  const expected = '6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b';
  if (createHash('sha256').update(model).digest('hex') !== expected) {
    throw new Error('Use the MI-GAN pipeline model specified in the README.');
  }
  const width = 1920;
  const height = 800;
  const size = width * height;
  const pixels = fs.readFileSync(0);
  if (pixels.length !== 3 * size) throw new Error('Unexpected fixture size');

  const channels = new Uint8Array(pixels.length);
  for (let i = 0; i < size; i++) {
    for (let c = 0; c < 3; c++) channels[c * size + i] = pixels[3 * i + c];
  }
  const mask = new Uint8Array(size).fill(255);
  for (let y = 300; y < 500; y++) {
    mask.fill(0, y * width + 480, y * width + 1440);
  }
  const session = await ort.InferenceSession.create(model, { intraOpNumThreads: 2 });
  const { result } = await session.run({
    image: new ort.Tensor('uint8', channels, [1, 3, height, width]),
    mask: new ort.Tensor('uint8', mask, [1, 1, height, width]),
  });
  const output = result.data;
  for (let i = 0; i < size; i++) {
    for (let c = 0; c < 3; c++) pixels[3 * i + c] = output[c * size + i];
  }
  await session.release();
  process.stdout.write(pixels);
}

run().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
