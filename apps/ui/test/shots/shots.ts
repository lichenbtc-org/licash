// Screenshots of the view in every scenario, phone and desktop, light and
// dark: `bun run shots [scenario...]` writes <scenario>-<phone|desktop|wide>-<light|dark>.png
// to $LICASH_SHOTS_DIR, by default ${TMPDIR:-/tmp}/licash-shots/ui. Phone is 412x915 at 2.625 (Android's 1080 px
// wide shots), desktop 1280x800. Needs `bun run build.ts mock` first (the
// script does it).

import { mkdir } from "node:fs/promises";
import { join, resolve } from "node:path";
import { chromium } from "playwright";
import { scenarios } from "./scenarios";

const out = process.env.LICASH_SHOTS_DIR ?? join(process.env.TMPDIR || "/tmp", "licash-shots/ui");
const dist = resolve(import.meta.dir, "../../dist/mock");

const built = Bun.spawnSync(["bun", "run", "build.ts", "mock"], { cwd: resolve(import.meta.dir, "../.."), stdout: "inherit", stderr: "inherit" });
if (built.exitCode !== 0) process.exit(1);

const server = Bun.serve({
  port: 0,
  async fetch(request) {
    const path = new URL(request.url).pathname;
    const file = Bun.file(join(dist, path === "/" ? "index.html" : path));
    return (await file.exists()) ? new Response(file) : new Response("not found", { status: 404 });
  },
});

const sizes = {
  phone: { viewport: { width: 412, height: 915 }, deviceScaleFactor: 2.625 },
  desktop: { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 },
  // Larger screens too, `SHOTS_WIDE=1`: a laptop's 1440x900 and 1920x1080.
  ...(process.env.SHOTS_WIDE ? { laptop: { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 }, wide: { viewport: { width: 1920, height: 1080 }, deviceScaleFactor: 1 } } : {}),
} as const;

const wanted = process.argv.slice(2);
const names = Object.keys(scenarios).filter((name) => !wanted.length || wanted.includes(name));
if (!names.length) throw new Error(`no such scenario: ${wanted.join(", ")}`);

await mkdir(out, { recursive: true });
const browser = await chromium.launch();
let failed = 0;
for (const name of names) {
  for (const [size, options] of Object.entries(sizes)) {
    for (const scheme of ["light", "dark"] as const) {
      const context = await browser.newContext({ ...options, colorScheme: scheme });
      const page = await context.newPage();
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(e.message));
      page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
      try {
        await page.goto(`http://localhost:${server.port}/index.html?scenario=${name}`);
        // Mounted, not "Opening…" (the placeholder until the core's state arrives, on the next frame): scripts choose their path (a phone's gear or a desktop's rail) by what is on the page at once, and count() does not wait.
        await page.locator("#app > :not(.loading)").first().waitFor();
        await scenarios[name]!.script?.(page);
        // A picture coming in (the tour's) is shot once it has: the one thing that moves on its own.
        await page.waitForFunction(() => !document.querySelector('[data-playing="true"]'));
        // Whatever has a start and an end (a check drawn, a pop) is shot at its end; what goes round for ever (a spinner) is left as it is.
        await page.waitForFunction(() => document.getAnimations().every((a) => a.effect?.getComputedTiming().endTime === Infinity || a.playState !== "running"));
        await page.waitForTimeout(150);
        // Nothing may run wider than the window: the overflow the shots are to catch.
        const wide = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
        if (wide) errors.push("the page scrolls sideways");
        await page.screenshot({ path: join(out, `${name}-${size}-${scheme}.png`) });
      } catch (e) {
        errors.push(String(e));
        // Where the page was, so a failure says what the script found there.
        errors.push(`page: ${await page.evaluate(() => `${innerWidth}x${innerHeight} ${document.getElementById("app")?.innerHTML.slice(0, 240)}`).catch((x) => String(x))}`);
      }
      if (errors.length) {
        failed++;
        console.error(`${name} ${size} ${scheme}: ${errors.join("; ")}`);
      }
      await context.close();
    }
  }
}
await browser.close();
server.stop();
console.log(`${names.length * Object.keys(sizes).length * 2} shots in ${out}${failed ? `, ${failed} with problems` : ""}`);
process.exit(failed ? 1 : 0);
