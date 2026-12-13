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

export class AvatarError extends Error {}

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
