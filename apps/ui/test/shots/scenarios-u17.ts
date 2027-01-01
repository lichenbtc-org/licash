// Shot scenarios of U17: the first hub's page of the setup (its address and
// button on one row), a field with its label on the border once typed in, and
// a page that must fit its buttons in the window it is shown in. Built on the
// scenarios of scenarios.ts, read when asked (a getter): that file loads this
// one, through scenarios-u15.

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU19 } from "./scenarios-u19";
import { scenariosU21 } from "./scenarios-u21";
import { scenariosU22 } from "./scenarios-u22";
import { scenariosU23 } from "./scenarios-u23";
import { scenariosU24 } from "./scenarios-u24";
import { scenariosU25 } from "./scenarios-u25";
import { scenariosU26 } from "./scenarios-u26";
import { scenariosU28 } from "./scenarios-u28";
import { scenariosU29 } from "./scenarios-u29";
import { scenariosU31 } from "./scenarios-u31";
import { scenariosU33 } from "./scenarios-u33";
import { scenariosLogs } from "./scenarios-logs";
import { scenariosNotes } from "./scenarios-notes";
import { scenariosNotify } from "./scenarios-notify";
import { scenariosU34 } from "./scenarios-u34";
import { scenariosU35 } from "./scenarios-u35";
import { scenariosU36 } from "./scenarios-u36";
import { scenariosU37 } from "./scenarios-u37";
import { scenariosTray } from "./scenarios-tray";
import { scenariosTrail } from "./scenarios-trail";
import { scenariosVaultSteps } from "./scenarios-vault-steps";

const base = (name: string) => scenarios[name]!;
const over = (from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>, state?: Partial<HostState>): Scenario => ({
  get state() {
    return { ...base(from).state, ...state } as HostState;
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

const SKIP = async (page: Page) => click(page, "tour-skip");
/** A wallet just made, on its way to its first hub: the network it was made on told by the host. */
const toHub = async (page: Page) => {
  await SKIP(page);
  await page.getByTestId("network-regtest").check();
  await click(page, "create");
  // Where the wallet stays (the desktop's): Android's page, put off with Later.
  await page.getByTestId("setup-backup").waitFor();
  await click(page, "backup-later");
};
const made = { create: {}, words: "abandon ".repeat(11) + "about", find_hubs: { hubs: [], silent: 0, silent_onion: 0 } };

export const scenariosU17: Record<string, Scenario> = {
  // A first hub: its address typed on one row with its button, Find hubs under as text.
  "setup-add-hub": over("welcome", () => made, async (page) => {
    await toHub(page);
    await page.getByTestId("add-hub").waitFor();
  }, { network: "regtest" } as Partial<HostState>),
  // Android's first-run order: the tour, its last page the way to make a wallet.
  "welcome-tour-last": over("welcome", () => ({}), SKIP),
  // A build that recommends none: the page looks for hubs at once, and says plainly when there are none.
  "setup-no-recommended": over("welcome", () => made, async (page) => {
    await toHub(page);
    await page.getByTestId("none-available").waitFor();
  }, { network: "regtest" } as Partial<HostState>),
  // A line of the history exported as JSON, in advanced mode: said first what it holds, then saved as a file.
  "details-export": over("details-advanced", () => ({}), async (page) => {
    await base("details-advanced").script!(page);
    await page.getByText("Advanced", { exact: true }).first().click();
    await click(page, "export-details");
    await page.getByTestId("export-details-confirm").waitFor();
    const download = page.waitForEvent("download");
    await click(page, "export-details-confirm");
    const file = (await download).suggestedFilename();
    if (!/^licash-[a-z]+-[0-9a-z]{1,8}\.json$/.test(file)) throw new Error(`exported as ${file}`);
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

Object.assign(scenariosU17, scenariosU19, scenariosU21, scenariosU22, scenariosU23, scenariosU24, scenariosU25, scenariosU26, scenariosU28, scenariosU29, scenariosU31, scenariosU33, scenariosU34, scenariosLogs, scenariosNotify, scenariosNotes, scenariosU35, scenariosTray, scenariosU36, scenariosU37, scenariosVaultSteps, scenariosTrail);
