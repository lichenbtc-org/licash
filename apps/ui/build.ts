// Build the view for the desktop app and the web page: `bun run build.ts
// [desktop|web]...`, into dist/<target>, its index, script and style.

import { cp, mkdir, rm } from "node:fs/promises";

const targets = process.argv.slice(2);
for (const target of targets.length ? targets : ["desktop"]) {
  const out = `dist/${target}`;
  await rm(out, { recursive: true, force: true });
  await mkdir(out, { recursive: true });
  const built = await Bun.build({
    entrypoints: [`src/${target}.tsx`],
    outdir: out,
    naming: "app.js",
    target: "browser",
    minify: true,
  });
  if (!built.success) {
    for (const log of built.logs) console.error(log);
    process.exit(1);
  }
  await cp("index.html", `${out}/index.html`);
  await cp("src/style.css", `${out}/style.css`);
  console.log(`${out}: ${built.outputs.map((o) => o.path.split("/").pop()).join(", ")}`);
}
