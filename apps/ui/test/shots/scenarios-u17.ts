// Shot scenarios of U17: the first hub's page of the setup (its address and
// button on one row), a field with its label on the border once typed in, and
// a page that must fit its buttons in the window it is shown in. Built on the
// scenarios of scenarios.ts, read when asked (a getter): that file loads this
// one, through scenarios-u15.

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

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

/** Fails if the button `id` is not wholly in the window, as it is first shown: a page whose buttons start below the fold. */
const inWindow = async (page: Page, id: string) => {
  await page.getByTestId(id).waitFor();
  const bottom = await page.evaluate((testid) => document.querySelector(`[data-testid="${testid}"]`)!.getBoundingClientRect().bottom, id);
  const height = await page.evaluate(() => window.innerHeight);
  if (bottom > height) throw new Error(`${id} ends at ${Math.round(bottom)}, below the window's ${height}`);
};

export const scenariosU17: Record<string, Scenario> = {
  // A first hub: its address typed on one row with its button, Find hubs under as text.
  "setup-add-hub": over("welcome", () => ({ create: {}, words: "abandon ".repeat(23) + "art" }), async (page) => {
    await click(page, "create");
    await page.getByTestId("wrote-them").waitFor();
    await click(page, "wrote-them");
    await page.getByTestId("add-hub").waitFor();
  }),
  // An outlined field once typed in: its label on its border.
  "hubs-add-typed": over("settings-hubs", () => ({}), async (page) => {
    const phone = page.getByTestId("to-settings");
    if (await phone.count()) await phone.click();
    else await page.getByTestId("rail-settings").click();
    await click(page, "to-hubs");
    await page.getByTestId("hub-address").fill("https://hub.example.org");
    await page.waitForTimeout(100);
  }),
  // Receive: Amount and Copy in the window, on a phone and on a desktop 800 high.
  "receive-fits": over("receive-licash", () => ({}), async (page) => {
    await click(page, "to-receive");
    await page.getByTestId("way").waitFor();
    await page.waitForTimeout(200);
    await inWindow(page, "copy");
  }),
};
