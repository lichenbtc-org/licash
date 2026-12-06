// What a screenshot does not say: `bun test/shots/audit.ts [--keys] [scenario...]`
// loads each scenario at desktop sizes (1280x800, 1440x900, 1920x1080; --phone: 390 and 360 px) and lists
//   - text running outside its box or the window, or cut with no ellipsis;
// and, with --keys, on its end state:
//   - what can be pressed or typed in and cannot be reached with Tab;
//   - what takes focus and shows none (no outline or shadow of its own, nor a change);
//   - a sheet that Escape does not close.
// Needs the mock page built (`bun run build.ts mock`, which shots.ts does).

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
// `--phone`: the narrowest phone instead (390 px, 360 px), where a label may be cut.
const sizes = args.includes("--phone")
  ? [
      { name: "390x844", width: 390, height: 844 },
      { name: "360x740", width: 360, height: 740 },
    ]
  : [
      { name: "1280x800", width: 1280, height: 800 },
      { name: "1440x900", width: 1440, height: 900 },
      { name: "1920x1080", width: 1920, height: 1080 },
    ];
const keys = args.includes("--keys");
const wanted = args.filter((a) => !a.startsWith("--"));
const names = Object.keys(scenarios).filter((n) => !wanted.length || wanted.includes(n));

/** In the page: where text overflows. */
function overflows(): string[] {
  const found: string[] = [];
  const describe = (el: Element) => {
    const text = (el.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 50);
    const id = el.getAttribute("data-testid");
    return `${el.tagName.toLowerCase()}${id ? `[${id}]` : el.className ? `.${String(el.className).split(" ")[0]}` : ""} "${text}"`;
  };
  for (const el of document.querySelectorAll("body *")) {
    const style = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    if (style.display === "none" || style.visibility === "hidden" || rect.width === 0 || rect.height === 0 || Number(style.opacity) === 0) continue;
    // Not on screen: pictures, what is hidden, and what only a screen reader reads.
    if (el.closest("svg, [aria-hidden='true'], .pull-mark, .sr")) continue;
    if (style.position === "fixed" && rect.right <= 0) continue;
    // A row that scrolls sideways (its own overflow) is meant to go past the window.
    const scrolls = (() => {
      for (let p = el.parentElement; p; p = p.parentElement) {
        const o = getComputedStyle(p).overflowX;
        if (o === "auto" || o === "scroll") return true;
      }
      return false;
    })();
    if (scrolls) continue;
    if (rect.right > innerWidth + 1 || rect.left < -1) {
      found.push(`outside the window: ${describe(el)}`);
      continue;
    }
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && (n.textContent ?? "").trim());
    if (!own) continue;
    if (el.scrollWidth > el.clientWidth + 1) {
      const clipped = style.overflowX !== "visible";
      if (!clipped) found.push(`text spills by ${el.scrollWidth - el.clientWidth}px: ${describe(el)}`);
      else if (style.textOverflow !== "ellipsis") found.push(`text cut, no ellipsis: ${describe(el)}`);
    }
  }
  return found;
}

/** In the page: what takes focus by Tab (in order), and what could and did not. */
const FOCUSABLE = "a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex='-1'])";

const failures: string[] = [];
const note = (scenario: string, size: string, what: string) => failures.push(`${scenario} ${size}: ${what}`);

const browser = await chromium.launch();
for (const name of names) {
  for (const size of sizes) {
    const context = await browser.newContext({ viewport: { width: size.width, height: size.height }, colorScheme: "light" });
    const page = await context.newPage();
    try {
      await page.goto(`http://localhost:${server.port}/index.html?scenario=${name}`);
      await page.locator("#app > :not(.loading)").first().waitFor();
      await scenarios[name]!.script?.(page);
      await page.waitForFunction(() => !document.querySelector('[data-playing="true"]'));
      await page.waitForTimeout(150);
      for (const found of [...new Set(await page.evaluate(overflows))].slice(0, 4)) note(name, size.name, found);
      if (keys && size === sizes[0]) {
        const sheet = await page.evaluate(() => !!document.querySelector(".sheet, [role=dialog]"));
        const labels = await page.evaluate((selector) => {
          const visible = (el: Element) => {
            const r = el.getBoundingClientRect();
            const st = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && st.visibility !== "hidden" && st.display !== "none";
          };
          // A sheet open, only what is in it is the person's to reach.
          const scope = document.querySelector(".sheet, [role=dialog]") ?? document;
          return [...scope.querySelectorAll(selector)].filter(visible).map((el) => `${el.tagName.toLowerCase()}${el.getAttribute("data-testid") ? `[${el.getAttribute("data-testid")}]` : ""} "${(el.textContent ?? "").trim().slice(0, 30)}"`);
        }, FOCUSABLE);
        // Tab through, counting what is reached, and what shows its focus.
        await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
        const reached = new Set<string>();
        const bare: string[] = [];
        for (let i = 0; i < labels.length + 6; i++) {
          await page.keyboard.press("Tab");
          const info = await page.evaluate((selector) => {
            const el = document.activeElement as HTMLElement | null;
            if (!el || el === document.body) return null;
            const s = getComputedStyle(el);
            const scope = document.querySelector(".sheet, [role=dialog]") ?? document;
            const all = [...scope.querySelectorAll(selector)];
            const label = `${el.tagName.toLowerCase()}${el.getAttribute("data-testid") ? `[${el.getAttribute("data-testid")}]` : ""} "${(el.textContent ?? "").trim().slice(0, 30)}"`;
            const ring = (s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0) || (s.boxShadow !== "none" && s.boxShadow !== "") ;
            // A field shows its focus on its border, a label's input on its box.
            const parentRing = el.parentElement ? getComputedStyle(el.parentElement).outlineStyle !== "none" : false;
            return { label, ring: ring || parentRing, inScope: all.includes(el), type: (el as HTMLInputElement).type ?? "" };
          }, FOCUSABLE);
          if (!info) continue;
          reached.add(info.label);
          if (!info.ring && !["text", "textarea", "password", "search", "number", "email", "url"].includes(info.type) && info.label.startsWith("input") === false) bare.push(info.label);
        }
        const missing = labels.filter((l) => !reached.has(l));
        // Elements that are not reached can be hidden inputs (switches under their labels): said once each.
        for (const m of [...new Set(missing)].slice(0, 5)) note(name, "keys", `not reached by Tab: ${m}`);
        for (const b of [...new Set(bare)].slice(0, 5)) note(name, "keys", `takes focus and shows none: ${b}`);
        if (sheet) {
          await page.keyboard.press("Escape");
          await page.waitForTimeout(150);
          if (await page.evaluate(() => !!document.querySelector(".sheet, [role=dialog]"))) note(name, "keys", "Escape does not close the sheet");
        }
      }
    } catch (e) {
      note(name, size.name, `could not be looked at: ${String(e).split("\n")[0]}`);
    }
    await context.close();
    if (keys) break;
  }
}
await browser.close();
server.stop();
for (const f of failures) console.log(f);
console.log(`${names.length} scenarios, ${failures.length} findings`);
