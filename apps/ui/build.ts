// Build the view for the desktop app and the web page: `bun run build.ts
// [desktop|web|pages|web-vaults|mock]...`, into dist/<target>, its index,
// script and style. `web-vaults` is the web page over the wasm package built
// with the vaults (apps/web/core/pkg-vaults), for the vaults' test alone. `pages` is the web page for GitHub Pages (docs/web.md): the web
// build with licash-web-serve's policy in a meta tag, as Pages sets no
// headers. `mock` is the screenshot harness's page (test/shots), not shipped.
//
// The env LICASH_RECOMMENDED_HUBS, JSON of hubs by network, names the hubs a
// first run recommends (src/recommended-hubs.ts); unset, none, and the build
// fails if it is not of that shape.

import { cp, mkdir, readFile, rm } from "node:fs/promises";
import type { BunPlugin } from "bun";
import { pagesPolicy, withPolicy } from "./csp";
import { parseRecommended } from "./src/recommended-hubs";

// The web app manifest and the icons it and iOS name, copied beside the page.
const installFiles = ["manifest.webmanifest", "icon-192.png", "icon-512.png", "apple-touch-icon.png"];
const wasmFiles = ["licash_web.js", "licash_web_bg.wasm"];
// What a build of the wasm package with the vaults has besides: the garbling
// workers' script, which the worker starts. Copied where the package has it.
const optionalWasmFiles = ["garble-worker.js"];
const wasmPackages: Record<string, string> = { "web-vaults": "../web/core/pkg-vaults" };
const wasmPackageOf = (target: string) => wasmPackages[target] ?? "../web/core/pkg";

// Preact's generic renderer ships a raw HTML fast path. The web wallet
// only renders nodes and text. Disable that branch in the pinned build,
// and require review if an update changes it.
const noRawHTML: BunPlugin = {
  name: "no-raw-html",
  setup(builder) {
    builder.onLoad({ filter: /[/\\]preact[/\\]dist[/\\]preact\.mjs$/ }, async ({ path }) => {
      const source = await readFile(path, "utf8");
      const branch = '(l||y&&(h.__html==y.__html||h.__html==t.innerHTML)||(t.innerHTML=h.__html),r.__k=[])';
      if (!source.includes(branch)) throw new Error("Preact changed its raw HTML branch. Review the web wallet build.");
      return {
        contents: source.replace(branch, '(()=>{throw new Error("Raw HTML is disabled")})()'),
        loader: "js",
      };
    });
  },
};

// The version and commit the About page says, read at build time.
const version = /^version\s*=\s*"([^"]+)"/m.exec(await Bun.file("../desktop/app/Cargo.toml").text())?.[1] ?? "unknown";
const commit = Bun.spawnSync(["git", "rev-parse", "--short", "HEAD"]).stdout.toString().trim() || "unknown";

// The hubs recommended to start with, checked before anything is built. The harness's page, with the env unset, has an example one.
let recommended: ReturnType<typeof parseRecommended>;
try {
  recommended = parseRecommended(process.env.LICASH_RECOMMENDED_HUBS);
} catch (e) {
  console.error((e as Error).message);
  process.exit(1);
}
const example = { mutinynet: [{ url: "https://hub.example.org", name: "hub.example.org" }] };

const targets = process.argv.slice(2);
for (const target of targets.length ? targets : ["desktop"]) {
  if (target !== "desktop" && target !== "web" && target !== "pages" && target !== "web-vaults" && target !== "mock") {
    console.error(`Unknown build target: ${target}. Choose desktop, web, pages, web-vaults or mock.`);
    process.exit(1);
  }
  const web = target === "web" || target === "pages" || target === "web-vaults";
  const wasmPackage = wasmPackageOf(target);
  if (web && !(await Promise.all(wasmFiles.map((file) => Bun.file(`${wasmPackage}/${file}`).exists()))).every(Boolean)) {
    console.error("WebAssembly package missing. Run apps/web/core/build.sh from the repository root.");
    process.exit(1);
  }
  const out = `dist/${target}`;
  // The optional files of the wasm package this build copied.
  const present: string[] = [];
  await rm(out, { recursive: true, force: true });
  await mkdir(out, { recursive: true });
  const built = await Bun.build({
    entrypoints: [web ? "src/web-entry.ts" : `src/${target}.tsx`],
    outdir: out,
    naming: "app.js",
    target: "browser",
    format: "esm",
    minify: true,
    define: {
      __VERSION__: JSON.stringify(version),
      __COMMIT__: JSON.stringify(commit),
      __RECOMMENDED_HUBS__: JSON.stringify(target === "mock" && !process.env.LICASH_RECOMMENDED_HUBS?.trim() ? example : recommended),
    },
    plugins: web ? [noRawHTML] : [],
  });
  if (!built.success) {
    for (const log of built.logs) console.error(log);
    process.exit(1);
  }
  if (web) {
    const worker = await Bun.build({
      entrypoints: ["src/worker.ts"],
      outdir: out,
      naming: "worker.js",
      target: "browser",
      format: "esm",
      minify: true,
      plugins: [{
        name: "wasm-bindgen-import",
        setup(builder) {
          builder.onResolve({ filter: /^\.\/licash_web\.js$/ }, ({ path }) => ({ path, external: true }));
        },
      }],
    });
    if (!worker.success) {
      for (const log of worker.logs) console.error(log);
      process.exit(1);
    }
    for (const file of wasmFiles) await cp(`${wasmPackage}/${file}`, `${out}/${file}`);
    for (const file of optionalWasmFiles) {
      if (!(await Bun.file(`${wasmPackage}/${file}`).exists())) continue;
      await cp(`${wasmPackage}/${file}`, `${out}/${file}`);
      present.push(file);
    }
    for (const file of ["app.js", "worker.js", "licash_web.js", ...present]) {
      const source = await readFile(`${out}/${file}`, "utf8");
      if (/innerHTML|\beval\s*\(|\bnew\s+Function\b/.test(source)) {
        console.error(`${out}/${file} contains a code path incompatible with the web wallet CSP.`);
        process.exit(1);
      }
    }
  }
  if (target === "pages") await Bun.write(`${out}/index.html`, withPolicy(await Bun.file("index.html").text(), await pagesPolicy()));
  else await cp("index.html", `${out}/index.html`);
  await cp("src/style.css", `${out}/style.css`);
  await cp("icon.svg", `${out}/icon.svg`);
  // What makes the web page installable (Add to Dock, Add to Home Screen: a standalone app, which Safari keeps the data of).
  if (web) for (const file of installFiles) await cp(file, `${out}/${file}`);
  console.log(`${out}: ${web ? ["app.js", "worker.js", ...wasmFiles, ...present].join(", ") : "app.js"}`);
}
