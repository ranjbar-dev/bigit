// Run from web/ with node scripts/icons.mjs. Sharp ships with Next.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import sharp from "sharp";

const svg = await readFile("src/app/icon.svg", "utf8");
const indigo = "#4f39f6";
const render = (size, source = svg) =>
  sharp(Buffer.from(source)).resize(size, size).png().toBuffer();

await mkdir("public/icons", { recursive: true });
for (const size of [192, 512]) {
  await writeFile(`public/icons/bigit-${size}.png`, await render(size));
}
await writeFile(
  "src/app/apple-icon.png",
  await render(180, svg.replace('rx="4"', 'rx="0"')),
);

// Keep the glyph well within the central 80% diameter safe circle.
await sharp({
  create: { width: 512, height: 512, channels: 3, background: indigo },
})
  .composite([{ input: await render(384) }])
  .png()
  .toFile("public/icons/bigit-maskable.png");

// ICO directory with PNG payloads, one 16-byte record per resolution.
const sizes = [16, 32, 48];
const directory = Buffer.alloc(6 + sizes.length * 16);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(sizes.length, 4);
const frames = [];
let offset = directory.length;
for (const [i, size] of sizes.entries()) {
  const frame = await render(size);
  const record = 6 + i * 16;
  directory[record] = directory[record + 1] = size;
  directory.writeUInt16LE(1, record + 4);
  directory.writeUInt16LE(32, record + 6);
  directory.writeUInt32LE(frame.length, record + 8);
  directory.writeUInt32LE(offset, record + 12);
  offset += frame.length;
  frames.push(frame);
}
await writeFile("src/app/favicon.ico", Buffer.concat([directory, ...frames]));

// Draw the social card lettering as paths so generation needs no system fonts.
const card = `<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630">
  <rect width="1200" height="630" fill="#09090b"/>
  <g transform="translate(526 239) scale(2)" fill="none" stroke="#fafafa" stroke-width="12">
    <path d="M6 38H30a16 16 0 0 0 0-32H6v64h26a16 16 0 0 0 0-32H30
      M69 24v52 M140 16a32 32 0 1 0 0 44V40h-23 M166 24v52
      M193 10v49q0 13 15 11 M181 30h28"/>
    <path stroke-linecap="round" stroke-width="14" d="M69 8h0M166 8h0"/>
  </g>
</svg>`;
await sharp(Buffer.from(card))
  .composite([{ input: await render(224), top: 203, left: 246 }])
  .png()
  .toFile("src/app/opengraph-image.png");
