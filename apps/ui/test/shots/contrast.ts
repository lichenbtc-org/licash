// Text that is hard to read: `bun test/shots/contrast.ts [--light] [scenario...]` loads each scenario
// in the dark scheme (or light, with --light) at 1280x800 and 1920x1080 and lists every text whose color
// has less contrast with what is behind it than WCAG AA asks (4.5, or 3 for large text), the worst first.
// What is behind it is the nearest ancestors' backgrounds blended; a gradient or a picture behind text is
// left (no color to say). Inactive components are exempt, as WCAG exempts them: what is disabled, and what
// the view draws faint on purpose to say it is not there (INACTIVE). Needs the mock page built
// (`bun run build.ts mock`, which shots.ts does).

import { join, resolve } from "node:path";
import { chromium } from "playwright";
import { scenarios } from "./scenarios";

const dist = resolve(import.meta.dir, "../../dist/mock");
const server = Bun.serve({
  port: 0,
  async fetch(request) {
    const path = new URL(request.url).pathname;
    const file = Bun.file(join(dist, path === "/" ? "index.html" : path));
    return (await file.exists()) ? new Response(file) : new Response("not found", { status: 404 });
  },
});

const args = process.argv.slice(2);
const scheme = args.includes("--light") ? "light" : "dark";
// `--need=7` asks more than AA does (to see what is nearest to failing, and that the check sees anything).
const asked = Number(args.find((a) => a.startsWith("--need="))?.slice(7) ?? 0);
const wanted = args.filter((a) => !a.startsWith("--"));
const names = Object.keys(scenarios).filter((n) => !wanted.length || wanted.includes(n));
const sizes = [
  { name: "1280x800", width: 1280, height: 800 },
  { name: "1920x1080", width: 1920, height: 1080 },
];

interface Found {
  ratio: number;
  need: number;
  text: string;
  fg: string;
  bg: string;
  where: string;
}

/** What the view draws faint to say it is not available: a grayed button, a hub too full, a way that is closed, a network not yet, a step waiting. */
const INACTIVE = ".button.grayed, .hub-card.faint, .closed-way, .net-chip.off, .catch-row.waiting";

/** In the page: the texts with too little contrast. */
function lowContrast([asked, inactive]: [number, string]): Found[] {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
  type Rgba = [number, number, number, number];
  const parse = (css: string): Rgba => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "#000";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0]!, d[1]!, d[2]!, d[3]! / 255];
  };
  const over = (top: Rgba, under: Rgba): Rgba => {
    const a = top[3] + under[3] * (1 - top[3]);
    if (a === 0) return [0, 0, 0, 0];
    const c = (i: 0 | 1 | 2) => (top[i] * top[3] + under[i] * under[3] * (1 - top[3])) / a;
    return [c(0), c(1), c(2), a];
  };
  const lum = ([r, g, b]: Rgba) => {
    const f = (v: number) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  };
  const hex = (c: Rgba) => `#${[0, 1, 2].map((i) => Math.round(c[i]!).toString(16).padStart(2, "0")).join("")}`;
  const describe = (el: Element) => {
    const id = el.getAttribute("data-testid");
    return `${el.tagName.toLowerCase()}${id ? `[${id}]` : el.className ? `.${String(el.className).split(" ")[0]}` : ""}`;
  };
  /** What is behind `el`: its ancestors' backgrounds, nearest first, until one is opaque; null where a picture or gradient is. */
  const behind = (el: Element): Rgba | null => {
    const layers: Rgba[] = [];
    for (let p: Element | null = el; p; p = p.parentElement) {
      const st = getComputedStyle(p);
      if (st.backgroundImage !== "none") return null;
      const bg = parse(st.backgroundColor);
      if (bg[3] > 0) layers.push(bg);
      if (bg[3] >= 1) break;
    }
    let result: Rgba = parse(getComputedStyle(document.body).backgroundColor);
    if (result[3] === 0) result = [255, 255, 255, 1];
    for (const layer of layers.reverse()) result = over(layer, result);
    return result;
  };
  const found: Found[] = [];
  const seen = new Set<string>();
  for (const el of document.querySelectorAll("body *")) {
    const st = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    if (st.display === "none" || st.visibility === "hidden" || rect.width === 0 || rect.height === 0) continue;
    if (el.closest("svg, [aria-hidden='true'], .sr, :disabled, [aria-disabled='true']") || el.closest(inactive)) continue;
    const own = [...el.childNodes].filter((n) => n.nodeType === 3 && (n.textContent ?? "").trim()).map((n) => (n.textContent ?? "").trim()).join(" ");
    if (!own) continue;
    // Not seen at all (opacity down the chain, or off the page).
    let opacity = 1;
    for (let p: Element | null = el; p; p = p.parentElement) opacity *= Number(getComputedStyle(p).opacity);
    if (opacity < 0.05 || rect.bottom < 0 || rect.right < 0) continue;
    const bg = behind(el);
    if (!bg) continue;
    const fgRaw = parse(st.color);
    // The text's own alpha and the element's opacity let what is behind show through.
    const fg = over([fgRaw[0], fgRaw[1], fgRaw[2], fgRaw[3] * opacity], bg);
    const a = lum(fg);
    const b = lum(bg);
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    const size = parseFloat(st.fontSize);
    const bold = Number(st.fontWeight) >= 700;
    const need = asked || (size >= 24 || (bold && size >= 18.66) ? 3 : 4.5);
    if (ratio >= need) continue;
    const key = `${hex(fg)}/${hex(bg)}/${own.slice(0, 20)}`;
    if (seen.has(key)) continue;
    seen.add(key);
    found.push({ ratio: Math.round(ratio * 100) / 100, need, text: own.slice(0, 40), fg: hex(fg), bg: hex(bg), where: describe(el) });
  }
  return found;
}

const browser = await chromium.launch();
const all = new Map<string, { found: Found; scenarios: Set<string> }>();
let problems = 0;
for (const name of names) {
  for (const size of sizes) {
    const context = await browser.newContext({ viewport: { width: size.width, height: size.height }, colorScheme: scheme });
    const page = await context.newPage();
    try {
      await page.goto(`http://localhost:${server.port}/index.html?scenario=${name}`);
      await page.locator("#app > :not(.loading)").first().waitFor();
      await scenarios[name]!.script?.(page);
      await page.waitForFunction(() => !document.querySelector('[data-playing="true"]'));
      await page.waitForFunction(() => document.getAnimations().every((a) => a.effect?.getComputedTiming().endTime === Infinity || a.playState !== "running"));
      await page.waitForTimeout(150);
      for (const f of await page.evaluate(lowContrast, [asked, INACTIVE] as [number, string])) {
        // The same pair, in the same place, is one finding, with the scenarios it is in.
        const key = `${f.where}|${f.fg}|${f.bg}`;
        const kept = all.get(key) ?? { found: f, scenarios: new Set<string>() };
        kept.scenarios.add(`${name}@${size.name}`);
        all.set(key, kept);
      }
    } catch (e) {
      problems++;
      console.error(`${name} ${size.name}: ${String(e).slice(0, 160)}`);
    }
    await context.close();
  }
}
await browser.close();
server.stop();
const list = [...all.values()].sort((a, b) => a.found.ratio - b.found.ratio);
for (const { found: f, scenarios: where } of list) {
  console.log(`${f.ratio} (needs ${f.need}) ${f.where} "${f.text}" ${f.fg} on ${f.bg}  [${where.size}: ${[...where].slice(0, 3).join(", ")}]`);
}
console.log(`${list.length} low-contrast pairs in ${names.length} scenarios (${scheme})${problems ? `, ${problems} scenarios failed to load` : ""}`);
