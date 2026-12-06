// The garbling workers a vault's opening needs (apps/web/core/src/garble/pool.rs): one whose script cannot be loaded
// (a deploy replaced beneath an open tab, a policy or the network blocking it) fails with why, where it used to be
// waited on forever, and one that loads starts. A probe worker of the test's own runs the wallet's wasm in a page that
// has no policy of its own to hold a worker back, and asks, as an opening does before it begins.

import { expect, test, type Page } from "@playwright/test";

/** The page, which starts the probe worker at `at`: the garbling workers' script is looked for beside it. */
const page = (at: string) => `<!doctype html><title>probe</title><script type="module">
  const worker = new Worker("${at}", { type: "module" });
  worker.onmessage = (e) => (document.title = JSON.stringify(e.data));
  worker.onerror = (e) => (document.title = JSON.stringify({ error: "the probe: " + e.message }));
</script>`;

const PROBE = `
  import init, { garble_install, garble_ready } from "/licash_web.js";
  await init();
  garble_install();
  try {
    await garble_ready();
    postMessage({ ready: true });
  } catch (e) {
    postMessage({ error: String(e) });
  }
`;

/** What the probe says once it has asked, run from `dir` of the site: `garble-worker.js` is found beside it, or is not. */
async function probe(tab: Page, dir: string): Promise<{ ready?: boolean; error?: string }> {
  await tab.route("**/garble-probe.html", (route) => route.fulfill({ contentType: "text/html", body: page(`${dir}/garble-probe-worker.js`) }));
  await tab.route("**/garble-probe-worker.js", (route) => route.fulfill({ contentType: "text/javascript", body: PROBE }));
  await tab.goto("/garble-probe.html");
  await tab.waitForFunction(() => document.title.startsWith("{"), undefined, { timeout: 60_000 });
  return JSON.parse(await tab.title());
}

test("a garbling worker that loads starts", async ({ page: tab }) => {
  expect(await probe(tab, "")).toEqual({ ready: true });
});

test("a garbling worker whose script is not found fails at once, with why, and is not waited on", async ({ page: tab }) => {
  // The site has no /gone/garble-worker.js: the server answers 404, as one replaced beneath an open tab does.
  const started = Date.now();
  const said = await probe(tab, "/gone");
  expect(said.ready).toBeUndefined();
  expect(said.error).toContain("a garbling worker did not start");
  expect(said.error).toContain("its script could not be loaded");
  // Not after the bound (30 s) it waits for one that says nothing.
  expect(Date.now() - started).toBeLessThan(20_000);
});
