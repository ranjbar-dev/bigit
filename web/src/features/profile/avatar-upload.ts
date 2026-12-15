import {
  AvatarError,
  checkAvatarFile,
  checkGif,
  encodeAvatar,
  inspectGif,
  toBase64,
} from "./avatar-image";

export type EncodedAvatar =
  | { kind: "png"; blob: Blob; base64: string; size: number }
  | { kind: "gif"; blob: Blob; base64: string; width: number; height: number };

/**
 * An animated GIF is sent as it is (the server decodes every frame and writes
 * a new GIF); any other image, a one-frame GIF included, becomes a PNG here.
 */
export async function prepareAvatar(file: File): Promise<EncodedAvatar> {
  const problem = checkAvatarFile(file);
  if (problem) throw new AvatarError(problem);
  if (file.type === "image/gif") {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const info = inspectGif(bytes);
    if (!info) throw new AvatarError("This file is not a valid GIF image.");
    if (info.frames > 1) {
      const limit = checkGif(bytes.length, info);
      if (limit) throw new AvatarError(limit);
      return {
        kind: "gif",
        blob: file,
        base64: await toBase64(file),
        width: info.width,
        height: info.height,
      };
    }
  }
  return { kind: "png", ...(await encodeAvatar(file)) };
}
