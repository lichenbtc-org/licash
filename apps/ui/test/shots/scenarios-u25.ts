// Shot scenarios of U25: the keyboard. Enter in a field does what the button
// beside it does, Ctrl+Enter in the box of Send, Escape closes a sheet, and
// Tab reaches what Send offers. Each fails if it does not. Built on scenarios
// of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, answers: () => Record<string, unknown>, script: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...answers() };
  },
  script,
});

/** Kept in the page, to be read by the script: what the host was asked. */
const asked = (name: string, result: unknown = {}) => (args: Record<string, unknown>) => {
  const g = globalThis as unknown as { __asked?: { name: string; args: Record<string, unknown> }[] };
  (g.__asked ??= []).push({ name, args });
  return result;
};
const wasAsked = (page: Page, name: string) =>
  page.waitForFunction((n) => (globalThis as unknown as { __asked?: { name: string }[] }).__asked?.some((a) => a.name === n), name, { timeout: 3000 }).then(
    () => true,
    () => false,
  );

const toSend = async (page: Page) => {
  await page.getByTestId("to-send").click();
  await page.getByTestId("pay-to").waitFor();
};

export const scenariosU25: Record<string, Scenario> = {
  // A hub's address typed on its page, Enter: added, with no click on Add.
  "keys-enter-adds-hub": from("settings-hubs", () => ({ add_hub: asked("add_hub", scenarios["settings-hubs"]!.answers.hubs) }), async (page) => {
    await scenarios["hubs-add-typed"]!.script!(page);
    await page.getByTestId("hub-address").press("Enter");
    if (!(await wasAsked(page, "add_hub"))) throw new Error("Enter in the hub's address did not add it");
  }),
  // The box of Send takes Enter for a new line, and Ctrl+Enter for Continue.
  "keys-ctrl-enter-continues": from("home-funded", () => ({ scanned: asked("scanned", { type: "unknown" }) }), async (page) => {
    await toSend(page);
    await page.getByTestId("pay-to").fill("bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh");
    await page.getByTestId("pay-to").press("Enter");
    if (await wasAsked(page, "scanned")) throw new Error("Enter alone in the box read it: it is a new line");
    await page.getByTestId("pay-to").press("Control+Enter");
    if (!(await wasAsked(page, "scanned"))) throw new Error("Ctrl+Enter did not continue");
  }),
  // A sheet is closed by Escape, and focus goes back to what opened it.
  "keys-escape-closes": from("settings-advanced-info", () => ({}), async (page) => {
    await scenarios["settings-advanced-info"]!.script!(page);
    await page.getByRole("dialog").waitFor();
    // Its keys are taken once it has moved focus into itself (an effect, after the first frame).
    await page.waitForFunction(() => document.querySelector("[role=dialog]")?.contains(document.activeElement));
    await page.keyboard.press("Escape");
    await page.getByRole("dialog").waitFor({ state: "detached" });
    // Given back once the sheet is gone (after the next frame, as its effect's cleanup runs).
    await page
      .waitForFunction(() => document.activeElement?.getAttribute("aria-label")?.startsWith("About"), undefined, { timeout: 3000 })
      .catch(() => {
        throw new Error("focus did not go back to the (i) that opened the sheet");
      });
  }),
  // Send's actions, all by Tab.
  "keys-tab-reaches-send": from("home-funded", () => ({}), async (page) => {
    await toSend(page);
    await page.getByTestId("pay-to").focus();
    const wanted = new Set(["scan", "open-file"]);
    for (let i = 0; i < 12 && wanted.size; i++) {
      await page.keyboard.press("Tab");
      const at = await page.evaluate(() => document.activeElement?.getAttribute("data-testid") ?? "");
      wanted.delete(at);
      if (at === "continue") continue;
    }
    // Continue is off until something is typed: Tab passes it.
    if (wanted.size) throw new Error(`Tab did not reach ${[...wanted].join(", ")}`);
  }),
  // The window dragged across the desktop breakpoint: what was typed in Send stays, and so does a sheet that is open.
  "keys-resize-keeps-input": from("home-funded", () => ({}), async (page) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.getByTestId("rail-home").waitFor();
    await page.getByTestId("to-settings").waitFor({ state: "detached" });
    await toSend(page);
    await page.getByTestId("pay-to").fill("bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh");
    await page.getByTestId("pay-to").focus();
    for (const width of [700, 390, 1100, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      await page.waitForTimeout(150);
      const kept = await page.getByTestId("pay-to").inputValue();
      if (kept !== "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh") throw new Error(`at ${width} px what was typed is "${kept}"`);
      const rail = await page.getByTestId("rail-send").isVisible();
      if (rail !== width >= 960) throw new Error(`the rail is ${rail ? "shown" : "hidden"} at ${width} px`);
    }
  }),
  "keys-resize-keeps-sheet": from("settings-advanced-info", () => ({}), async (page) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    // The page lays itself out again for the width it has now: Home's own gear is gone with its phone layout.
    await page.getByTestId("rail-home").waitFor();
    await page.getByTestId("to-settings").waitFor({ state: "detached" });
    await scenarios["settings-advanced-info"]!.script!(page);
    await page.getByRole("dialog").waitFor();
    for (const width of [500, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      await page.waitForTimeout(150);
      if (!(await page.getByRole("dialog").isVisible())) throw new Error(`the sheet is gone at ${width} px`);
    }
  }),
  // Five segments on the narrowest phone: each label whole, the selected (bold) one too.
  "stats-segments-fit": from("stats", () => ({}), async (page) => {
    await scenarios["stats"]!.script?.(page);
    await page.setViewportSize({ width: 360, height: 800 });
    await page.getByTestId("period-month").waitFor({ state: "attached" });
    for (const choice of ["period-day", "period-week", "period-month", "period-year", "period-all"]) {
      await page.getByTestId(choice).dispatchEvent("click");
      await page.waitForTimeout(80);
      const cut = await page.evaluate(() => [...document.querySelectorAll(".segment span")].filter((s) => s.scrollWidth > s.clientWidth + 0.5).map((s) => s.textContent));
      if (cut.length) throw new Error(`cut at 360 px with ${choice} chosen: ${cut.join(", ")}`);
    }
  }),
  // Settings, Advanced: the block explorer links go to, one that a link would run refused.
  "settings-explorer-problem": from("settings-advanced", () => ({}), async (page) => {
    await scenarios["settings-advanced"]!.script!(page);
    await page.getByTestId("explorer-choice").fill("javascript:alert(1)");
    await page.getByTestId("explorer-problem").waitFor();
    if (await page.getByTestId("explorer-save").isEnabled()) throw new Error("Save is on for an address that is no web address");
    await page.getByTestId("explorer-choice").fill("https://explorer.example.org/");
    await page.getByTestId("explorer-problem").waitFor({ state: "detached" });
    await page.getByTestId("explorer-choice").press("Enter");
    // Enter pressed the one button beside the field.
    await page.waitForFunction(() => document.querySelector('[data-testid="explorer-save"]')?.textContent === "Saved", undefined, { timeout: 3000 });
    await page.getByTestId("explorer-choice").scrollIntoViewIfNeeded();
  }),
};
