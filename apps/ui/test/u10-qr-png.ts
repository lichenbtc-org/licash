// QR code fixtures as PNG files (8-bit grayscale), made with the encoder
// Receive draws its codes with (qrcode-generator, error correction M). The
// shots' page bundles the scenarios, so this file needs nothing of Node:
// the image data is stored, not compressed.

import qrcode from "qrcode-generator";

const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (const b of bytes) c = crcTable[(c ^ b) & 0xff]! ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

/** A zlib stream of `data` in stored (uncompressed) blocks. */
function stored(data: Uint8Array): Uint8Array {
  const blocks = Math.max(1, Math.ceil(data.length / 0xffff));
  const out = new Uint8Array(2 + data.length + blocks * 5 + 4);
  out.set([0x78, 0x01]);
  let at = 2;
  for (let i = 0; i < blocks; i++) {
    const part = data.subarray(i * 0xffff, (i + 1) * 0xffff);
    out.set([i === blocks - 1 ? 1 : 0, part.length & 0xff, part.length >> 8, ~part.length & 0xff, (~part.length >> 8) & 0xff], at);
    out.set(part, at + 5);
    at += 5 + part.length;
  }
  let a = 1;
  let b = 0;
  for (const byte of data) {
    a = (a + byte) % 65521;
    b = (b + a) % 65521;
  }
  new DataView(out.buffer).setUint32(at, ((b << 16) | a) >>> 0);
  return out;
}

function chunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  out.set(new TextEncoder().encode(type), 4);
  out.set(data, 8);
  view.setUint32(8 + data.length, crc(out.subarray(4, 8 + data.length)));
  return out;
}

/** A grayscale PNG of `gray` (one byte a pixel, rows of `width`). */
export function png(gray: Uint8Array, width: number, height: number): Uint8Array {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, width);
  view.setUint32(4, height);
  header.set([8, 0, 0, 0, 0], 8);
  const rows = new Uint8Array((width + 1) * height);
  for (let y = 0; y < height; y++) rows.set(gray.subarray(y * width, (y + 1) * width), y * (width + 1) + 1);
  const parts = [new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", header), chunk("IDAT", stored(rows)), chunk("IEND", new Uint8Array())];
  const file = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) (file.set(p, at), (at += p.length));
  return file;
}

/** A QR code of `text` as a PNG: each module `scale` pixels, a quiet zone of 4 modules, `invert` for light on dark. */
export function qrPng(text: string, scale = 6, invert = false): Uint8Array {
  const code = qrcode(0, "M");
  code.addData(text);
  code.make();
  const side = (code.getModuleCount() + 8) * scale;
  const gray = new Uint8Array(side * side).fill(invert ? 0 : 255);
  for (let row = 0; row < code.getModuleCount(); row++) {
    for (let col = 0; col < code.getModuleCount(); col++) {
      if (!code.isDark(row, col)) continue;
      for (let y = 0; y < scale; y++) gray.fill(invert ? 255 : 0, ((row + 4) * scale + y) * side + (col + 4) * scale, ((row + 4) * scale + y) * side + (col + 5) * scale);
    }
  }
  return png(gray, side, side);
}
