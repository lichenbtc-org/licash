// Reading a QR code from pixels, for the desktop app and the web page alike:
// the browser's own BarcodeDetector where it has one, else jsQR (pure
// JavaScript, bundled: the page's policy allows neither eval nor a CDN).
// An image is read here, never sent anywhere, and its pixels are dropped
// once read.

import jsQR from "jsqr";

/** What a person is told of an image without a code in it. */
export const NO_QR = "No QR code found in that image.";

/** The text of the QR code in `data`, RGBA pixels of `width` by `height`, or null. `inverted`: light on dark too (slower). */
export function decodeRgba(data: Uint8ClampedArray, width: number, height: number, inverted = true): string | null {
  const found = jsQR(data, width, height, { inversionAttempts: inverted ? "attemptBoth" : "dontInvert" });
  return found?.data ? found.data : null;
}

type Detector = { detect(source: ImageBitmapSource): Promise<{ rawValue: string }[]> };
type DetectorClass = { new (options: { formats: string[] }): Detector; getSupportedFormats(): Promise<string[]> };

let native: Promise<Detector | null> | undefined;

/** The browser's QR detector, if it has one that reads QR codes. */
function nativeDetector(): Promise<Detector | null> {
  native ??= (async () => {
    const Class = (globalThis as { BarcodeDetector?: DetectorClass }).BarcodeDetector;
    if (!Class) return null;
    try {
      return (await Class.getSupportedFormats()).includes("qr_code") ? new Class({ formats: ["qr_code"] }) : null;
    } catch {
      return null;
    }
  })();
  return native;
}

/** A longer side is scaled down to this: a dense code still reads, a photo's megapixels need not be. */
const MOST = 1600;

/**
 * The text of the QR code in `source` (a decoded image or a video frame),
 * or null. A still `image` is read both ways if the detector finds nothing;
 * a video frame only by the detector, if there is one, else by jsQR, for
 * the next frame is not far.
 */
export async function readQr(source: ImageBitmap | HTMLVideoElement, image: boolean): Promise<string | null> {
  const detector = await nativeDetector();
  if (detector) {
    try {
      const code = (await detector.detect(source))[0]?.rawValue;
      if (code) return code;
    } catch {
      // Not readable by it: tried by jsQR if still.
    }
    if (!image) return null;
  }
  const width = source instanceof HTMLVideoElement ? source.videoWidth : source.width;
  const height = source instanceof HTMLVideoElement ? source.videoHeight : source.height;
  if (!width || !height) return null;
  const scale = Math.min(1, MOST / Math.max(width, height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  try {
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return null;
    context.drawImage(source, 0, 0, canvas.width, canvas.height);
    const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
    return decodeRgba(pixels.data, pixels.width, pixels.height, image);
  } finally {
    canvas.width = canvas.height = 0;
  }
}

/** The text of the QR code in the image file `file`, or null if it is no image or holds none. */
export async function readImage(file: Blob): Promise<string | null> {
  let bitmap: ImageBitmap;
  try {
    // Decoded here, not through an <img> of a blob: URL, which the page's policy refuses.
    bitmap = await createImageBitmap(file);
  } catch {
    return null;
  }
  try {
    return await readQr(bitmap, true);
  } finally {
    bitmap.close();
  }
}
