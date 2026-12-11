// Image input: pictures are shrunk in the page and kept as data URLs on the user's message (`ui.images`); the backend
// sends them to the model as OpenAI `image_url` parts.

/** most pictures one message can carry */
export const MAX_IMAGES = 6;
/** longest side kept: vision models resize to a few hundred pixels anyway, and big pictures only cost memory */
export const MAX_EDGE = 1280;
/** refuse files bigger than this before decoding */
export const MAX_FILE_BYTES = 25 * 1024 * 1024;
/** a PNG larger than this (in characters of its data URL) is sent as a JPEG instead */
const MAX_PNG_CHARS = 1_500_000;

export const isImageFile = (f: { type: string }) => f.type.startsWith("image/") && !f.type.includes("svg");

/** The size that fits `w` by `h` inside `max` on its longest side, never enlarging. */
export function fitSize(w: number, h: number, max = MAX_EDGE): { w: number; h: number } {
  const s = Math.min(1, max / Math.max(w, h, 1));
  return { w: Math.max(1, Math.round(w * s)), h: Math.max(1, Math.round(h * s)) };
}

/** Read an image file, shrink it, and return a data URL: PNG while it is small (screenshots stay crisp), else JPEG. */
export async function readImageFile(file: File): Promise<string> {
  const bmp = await createImageBitmap(file);
  const { w, h } = fitSize(bmp.width, bmp.height);
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no canvas");
  ctx.drawImage(bmp, 0, 0, w, h);
  bmp.close?.();
  const alpha = file.type === "image/png" || file.type === "image/webp" || file.type === "image/gif";
  if (alpha) {
    const png = canvas.toDataURL("image/png");
    if (png.length <= MAX_PNG_CHARS) return png;
  }
  // JPEG has no transparency: put the picture on white
  ctx.globalCompositeOperation = "destination-over";
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, w, h);
  return canvas.toDataURL("image/jpeg", 0.88);
}
