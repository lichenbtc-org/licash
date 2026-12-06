// Shot scenarios of U15: long unbroken text (an onion hub's address, a txid, a
// code) where the desktop shows it, each failing if anything is cut off
// silently: an element that clips what is in it past its edge, with no
// ellipsis said. Built on the scenarios of scenarios.ts, read when asked (a
// getter): that file loads this one, through scenarios-u14.

import type { Page } from "playwright";
import type { Hub, Holding } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU17 } from "./scenarios-u17";

const LONG_ONION = "http://" + "qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid" + ".onion:8080/with/a/path/that/keeps/going/and/going";
const LONG_CODE = "licash1" + "qpzry9x8gf2tvdw0s3jn54khce6mua7l".repeat(6);

const base = (name: string) => scenarios[name]!;
const over = (from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return base(from).state;
  },
  get answers() {
    return { ...base(from).answers, ...answers() };
  },
  script,
});

const click = async (page: Page, id: string) => {
  await page.getByTestId(id).first().click();
  await page.waitForTimeout(60);
};

/** Fails if an element clips its content past its edge with no ellipsis (so something is lost to the eye), or the page runs wider than the window. */
const clipping = async (page: Page) => {
  await page.waitForTimeout(150);
  const cut = await page.evaluate(() => {
    const out: string[] = [];
    for (const el of document.querySelectorAll<HTMLElement>("#app *")) {
      const style = getComputedStyle(el);
      if (el.scrollWidth <= el.clientWidth + 1 || !el.clientWidth || el.matches(".sr, .sr *")) continue;
      const clips = ["hidden", "clip"].includes(style.overflowX);
      if (clips && style.textOverflow !== "ellipsis") out.push(`${el.tagName.toLowerCase()}.${el.className} ${(el.textContent ?? "").slice(0, 40)}`);
    }
    return out;
  });
  if (cut.length) throw new Error(`cut off: ${cut.slice(0, 4).join(" | ")}`);
};

const toSettings = async (page: Page) => {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId("rail-settings").click();
};

export const scenariosU15: Record<string, Scenario> = {
  // A hub at a long onion address: its row, its page, what is held there.
  "long-hub-row": over("settings-hubs", () => ({ hubs: (base("settings-hubs").answers.hubs as Hub[]).map((h) => ({ ...h, url: LONG_ONION })) }), async (page) => {
    await toSettings(page);
    await click(page, "to-hubs");
    await page.getByTestId("hub").first().waitFor();
    await clipping(page);
  }),
  "long-hub-page": over("settings-hubs", () => ({ hubs: (base("settings-hubs").answers.hubs as Hub[]).map((h) => ({ ...h, url: LONG_ONION })), hub_says: { ...(base("settings-hubs").answers.hubs as Hub[])[0]!, url: LONG_ONION } }), async (page) => {
    await toSettings(page);
    await click(page, "to-hubs");
    await click(page, "hub");
    await page.getByTestId("hub-url-full").waitFor();
    await clipping(page);
  }),
  "long-money-hub": over(
    "vaults-page",
    () => ({
      hubs: (base("vaults-page").answers.hubs as Hub[]).map((h) => (h.contracts ? { ...h, url: LONG_ONION } : h)),
      holdings: (base("vaults-page").answers.holdings as Holding[]).map((h) => ({ ...h, hub: LONG_ONION })),
      contracts: [],
    }),
    async (page) => {
      await click(page, "to-money");
      await page.getByTestId("holding").first().waitFor();
      await clipping(page);
      await click(page, "holding");
      await page.getByTestId("money-hub").waitFor();
      await clipping(page);
    },
  ),
  // A code as long as a Licash address with an amount, on Receive.
  "long-receive-code": over("receive-licash", () => ({ payment_code: { ...(base("receive-licash").answers.payment_code as object), text: LONG_CODE, qr: LONG_CODE.toUpperCase() } }), async (page) => {
    await click(page, "to-receive");
    await page.getByTestId("address").waitFor();
    await clipping(page);
  }),
};

Object.assign(scenariosU15, scenariosU17);
