import { describe, expect, test } from "bun:test";
import { inflateSync } from "node:zlib";
import { CAMERA_DENIED, CAMERA_FAILED, cameraPossible, imageOf } from "../src/scanner";
import { NO_QR, decodeRgba } from "../src/qr-decode";
import { png, qrPng } from "./u10-qr-png";

const URI = "bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh?amount=0.0015&label=Coffee%20shop";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";
const INVOICE = "lnbc200u1pjk3x5ypp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzjccqpjrzjq0ql5yr2kd3tx0nd4";

/** The RGBA pixels of a grayscale PNG, its data inflated by zlib: what the fixtures' own stream must satisfy. */
function pixels(file: Uint8Array): { data: Uint8ClampedArray; width: number; height: number } {
  const view = new DataView(file.buffer, file.byteOffset, file.byteLength);
  let at = 8;
  let width = 0;
  let height = 0;
  const parts: Uint8Array[] = [];
  while (at < file.length) {
    const size = view.getUint32(at);
    const type = new TextDecoder().decode(file.subarray(at + 4, at + 8));
    if (type === "IHDR") (width = view.getUint32(at + 8), (height = view.getUint32(at + 12)));
    if (type === "IDAT") parts.push(file.subarray(at + 8, at + 8 + size));
    at += 12 + size;
  }
  const raw = inflateSync(Buffer.concat(parts));
  const data = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y++) {
    expect(raw[y * (width + 1)]).toBe(0);
    for (let x = 0; x < width; x++) {
      const gray = raw[y * (width + 1) + 1 + x]!;
      data.set([gray, gray, gray, 255], (y * width + x) * 4);
    }
  }
  return { data, width, height };
}

/** The text of the QR code in a PNG file, as the scanner reads a picture. */
const read = (file: Uint8Array, inverted = true) => {
  const { data, width, height } = pixels(file);
  return decodeRgba(data, width, height, inverted);
};

describe("a QR code in an image file", () => {
  test("the fixtures are PNG files", () => {
    expect([...qrPng(URI).subarray(0, 8)]).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
  });

  test("a bitcoin: URI is read whole, its amount and label kept", () => {
    expect(read(qrPng(URI))).toBe(URI);
  });

  test("a Licash code is read as it was written", () => {
    expect(read(qrPng(LICASH))).toBe(LICASH);
  });

  test("a Lightning invoice is read as it was written", () => {
    expect(read(qrPng(INVOICE))).toBe(INVOICE);
  });

  test("small modules and big ones both read", () => {
    for (const scale of [3, 4, 10]) expect(read(qrPng(INVOICE, scale))).toBe(INVOICE);
  });

  test("light on dark is read, if allowed", () => {
    expect(read(qrPng(LICASH, 6, true))).toBe(LICASH);
    expect(read(qrPng(LICASH, 6, true), false)).toBeNull();
  });

  test("an image of no code is read as none", () => {
    expect(read(png(new Uint8Array(200 * 200).fill(255), 200, 200))).toBeNull();
    const noise = new Uint8Array(200 * 200).map((_, i) => (i * 7919) % 251);
    expect(read(png(noise, 200, 200))).toBeNull();
  });

  test("what a person is told of one", () => {
    expect(NO_QR).toBe("No QR code found in that image.");
  });
});

describe("the camera", () => {
  test("is not offered where the page cannot ask for one", () => {
    expect(cameraPossible()).toBe(false);
  });

  test("is, where it can", () => {
    const before = Object.getOwnPropertyDescriptor(globalThis, "navigator");
    Object.defineProperty(globalThis, "navigator", { value: { mediaDevices: { getUserMedia: () => {} } }, configurable: true });
    try {
      expect(cameraPossible()).toBe(true);
    } finally {
      if (before) Object.defineProperty(globalThis, "navigator", before);
    }
  });

  test("not allowed or not working is said as Android says it", () => {
    expect(CAMERA_DENIED).toBe("Allow the camera to scan QR codes, or paste instead.");
    expect(CAMERA_FAILED).toBe("The camera is not available: paste instead.");
  });
});

describe("an image pasted or dropped", () => {
  const file = (name: string, type: string) => new File(["x"], name, { type });

  test("is the first image among the files", () => {
    const data = { files: [file("a.txt", "text/plain"), file("b.png", "image/png"), file("c.jpg", "image/jpeg")] } as unknown as DataTransfer;
    expect(imageOf(data)?.name).toBe("b.png");
  });

  test("none if there are no files, or none an image", () => {
    expect(imageOf(null)).toBeNull();
    expect(imageOf({ files: [] } as unknown as DataTransfer)).toBeNull();
    expect(imageOf({ files: [file("a.txt", "text/plain")] } as unknown as DataTransfer)).toBeNull();
  });
});
