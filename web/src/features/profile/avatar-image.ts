/** Limits enforced by PATCH /user for avatar_png. */
export const MAX_AVATAR_BYTES = 512 * 1024;
export const MAX_AVATAR_SIDE = 512;
/** Largest source file accepted for in-browser decoding. */
export const MAX_SOURCE_BYTES = 10 * 1024 * 1024;
export const ACCEPTED_TYPES = [
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
] as const;

/** Limits enforced by PATCH /user for avatar_gif (animated avatars). */
export const MAX_GIF_BYTES = 2 * 1024 * 1024;
export const MAX_GIF_FRAMES = 120;
export const MAX_GIF_PIXELS = 64 * 512 * 512;
export const MAX_GIF_DURATION_MS = 60_000;
/** Frame delays under 20 ms are played at 20 ms by the server's copy. */
const MIN_DELAY_MS = 20;

export class AvatarError extends Error {}

export interface GifInfo {
  width: number;
  height: number;
  frames: number;
  /** Frame pixels in total. */
  pixels: number;
  durationMs: number;
}

/**
 * Walks a GIF's blocks without decoding pixels: canvas size, frame count,
 * frame area and playback length. Returns undefined when the stream is not a
 * well-formed GIF (the server then refuses it too).
 */
export function inspectGif(bytes: Uint8Array): GifInfo | undefined {
  const ascii = String.fromCharCode(...bytes.subarray(0, 6));
  if (ascii !== "GIF89a" && ascii !== "GIF87a") return undefined;
  if (bytes.length < 14) return undefined;
  /** The byte at `at`, or undefined past the end (the stream is truncated). */
  const byte = (at: number): number | undefined =>
    at < bytes.length ? bytes[at] : undefined;
  const u16 = (at: number) => (byte(at) ?? 0) | ((byte(at + 1) ?? 0) << 8);
  const info: GifInfo = {
    width: u16(6),
    height: u16(8),
    frames: 0,
    pixels: 0,
    durationMs: 0,
  };
  const table = (packed: number) =>
    packed & 0x80 ? 3 * (1 << ((packed & 7) + 1)) : 0;
  let at = 13 + table(bytes[10]);
  let delay = 0;
  const skipSubBlocks = () => {
    for (;;) {
      const size = byte(at);
      if (size === undefined) return false;
      at += 1 + size;
      if (size === 0) return true;
    }
  };
  while (at < bytes.length) {
    const kind = bytes[at];
    if (kind === 0x3b) return at === bytes.length - 1 ? info : undefined;
    if (kind === 0x21) {
      if (bytes[at + 1] === 0xf9 && bytes[at + 2] === 4)
        delay = u16(at + 4) * 10;
      at += 2;
      if (!skipSubBlocks()) return undefined;
    } else if (kind === 0x2c) {
      if (at + 10 > bytes.length) return undefined;
      info.frames += 1;
      info.pixels += u16(at + 5) * u16(at + 7);
      info.durationMs += Math.max(delay, MIN_DELAY_MS);
      delay = 0;
      at += 10 + table(byte(at + 9) ?? 0) + 1;
      if (!skipSubBlocks()) return undefined;
    } else return undefined;
  }
  return undefined;
}

/** The first limit an animated GIF breaks, as a message for the form. */
export function checkGif(size: number, info: GifInfo) {
  if (size > MAX_GIF_BYTES) return "Animated GIFs must be 2 MB or smaller.";
  if (!info.width || !info.height || info.width > 512 || info.height > 512)
    return "Animated GIFs must be at most 512 × 512 pixels.";
  if (info.frames > MAX_GIF_FRAMES)
    return "Animated GIFs can have at most 120 frames.";
  if (info.pixels > MAX_GIF_PIXELS)
    return "This animation has too many pixels: use fewer or smaller frames.";
  if (info.durationMs > MAX_GIF_DURATION_MS)
    return "Animated GIFs can play for at most 60 seconds.";
  return undefined;
}

/** Checks a chosen file before it is decoded. Returns an error message. */
export function checkAvatarFile(file: Pick<File, "type" | "size">) {
  if (!ACCEPTED_TYPES.some((type) => type === file.type))
    return "Choose a PNG, JPEG, WebP or GIF image.";
  if (file.size === 0) return "The selected file is empty.";
  if (file.size > MAX_SOURCE_BYTES)
    return "Choose an image smaller than 10 MB.";
  return undefined;
}

/**
 * Center square crop of a width × height image, scaled to at most `limit`
 * pixels per side.
 */
export function squareCrop(width: number, height: number, limit: number) {
  const side = Math.min(width, height);
  return {
    sx: Math.floor((width - side) / 2),
    sy: Math.floor((height - side) / 2),
    side,
    target: Math.max(1, Math.min(side, limit)),
  };
}

function toPng(canvas: HTMLCanvasElement) {
  return new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new AvatarError("This image could not be converted."));
    }, "image/png");
  });
}

export async function toBase64(blob: Blob) {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000)
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

/**
 * Decodes an image in the browser, crops it to a centered square, scales it
 * to at most 512 px and re-encodes it as PNG within the 512 KiB limit.
 */
export async function encodeAvatar(file: File) {
  const problem = checkAvatarFile(file);
  if (problem) throw new AvatarError(problem);
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new AvatarError("This file could not be read as an image.");
  }
  try {
    const { sx, sy, side, target } = squareCrop(
      bitmap.width,
      bitmap.height,
      MAX_AVATAR_SIDE,
    );
    for (let size = target; size >= 64; size = Math.floor(size * 0.75)) {
      const canvas = document.createElement("canvas");
      canvas.width = size;
      canvas.height = size;
      const context = canvas.getContext("2d");
      if (!context)
        throw new AvatarError("Your browser cannot process images here.");
      context.imageSmoothingQuality = "high";
      context.drawImage(bitmap, sx, sy, side, side, 0, 0, size, size);
      const blob = await toPng(canvas);
      if (blob.size <= MAX_AVATAR_BYTES)
        return { blob, base64: await toBase64(blob), size };
    }
  } finally {
    bitmap.close();
  }
  throw new AvatarError("This image is too detailed to fit in 512 KB.");
}
