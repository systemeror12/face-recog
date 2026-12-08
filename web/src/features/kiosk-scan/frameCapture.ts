/** Longest side of a sent frame. Smaller frames keep `YuNet` fast on CPU (NFR-008). */
const MAX_SIDE = 640;
const JPEG_QUALITY = 0.8;

let canvas: HTMLCanvasElement | null = null;

/**
 * Draws the current camera frame onto an offscreen canvas and encodes it
 * as JPEG. Returns `null` while the video has no frame yet or when the
 * encoded frame is over `maxBytes`. The frame goes only to the scan socket:
 * nothing is stored in the browser (NFR-004).
 */
export async function captureFrame(
  video: HTMLVideoElement,
  maxBytes: number,
): Promise<ArrayBuffer | null> {
  const width = video.videoWidth;
  const height = video.videoHeight;
  if (video.readyState < HTMLMediaElement.HAVE_CURRENT_DATA || width === 0 || height === 0) {
    return null;
  }
  const scale = Math.min(1, MAX_SIDE / Math.max(width, height));
  canvas ??= document.createElement("canvas");
  canvas.width = Math.round(width * scale);
  canvas.height = Math.round(height * scale);
  const context = canvas.getContext("2d");
  if (!context) {
    return null;
  }
  context.drawImage(video, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((resolve) =>
    canvas?.toBlob(resolve, "image/jpeg", JPEG_QUALITY),
  );
  if (!blob || blob.size > maxBytes) {
    return null;
  }
  return blob.arrayBuffer();
}
