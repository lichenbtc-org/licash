// Precompress a built bundle for licash-web-serve: `bun run precompress.ts
// DIR` writes `NAME.br` (brotli, the best quality) and `NAME.gz` beside each
// file the browser reads as text or code (wasm, js, css, html, json, svg, the
// web manifest), where that is smaller. The server sends a copy to a client
// that takes its coding, and the file as it is, compressed as it goes, to any
// other. Run it last, after the files are final: a copy older than its file
// is never served. Not for the GitHub Pages bundle (docs/web.md), which Pages
// compresses itself and cannot serve a `.br` from.

import { constants, brotliCompressSync, gzipSync } from "node:zlib";
import { readdir, readFile, stat, writeFile } from "node:fs/promises";
import { extname, join } from "node:path";

const TYPES = new Set([".wasm", ".js", ".mjs", ".css", ".html", ".json", ".svg", ".webmanifest"]);
/** Below this a copy saves nothing worth a request's difference. */
const LEAST = 256;

const dir = process.argv[2];
if (!dir) {
  console.error("usage: bun run precompress.ts DIR");
  process.exit(1);
}

let originals = 0;
let wrote = 0;
for (const name of await readdir(dir)) {
  const path = join(dir, name);
  if (!TYPES.has(extname(name)) || !(await stat(path)).isFile()) continue;
  const body = await readFile(path);
  if (body.length < LEAST) continue;
  originals++;
  const copies: [string, Uint8Array][] = [
    [
      `${path}.br`,
      brotliCompressSync(body, {
        params: {
          [constants.BROTLI_PARAM_QUALITY]: 11,
          [constants.BROTLI_PARAM_LGWIN]: 24,
          [constants.BROTLI_PARAM_SIZE_HINT]: body.length,
        },
      }),
    ],
    [`${path}.gz`, gzipSync(body, { level: 9 })],
  ];
  for (const [to, copy] of copies) {
    if (copy.length >= body.length) continue;
    await writeFile(to, copy);
    wrote++;
    console.log(`${to}: ${body.length} -> ${copy.length}`);
  }
}
console.log(`${dir}: ${wrote} copies of ${originals} files`);
