// Shot scenarios of U9: what the desktop app keeps (Storage, the log, Export
// logs), Tor reset, and deleting the wallet. Built on the answers of
// scenarios of scenarios.ts, read when asked (a getter), not at load: that
// file loads this one.

import type { Page } from "playwright";
import { logLines, storage } from "../fixtures";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

/** A scenario of `from`'s answers, `answers` over them, `tor` on if asked. */
function over(from: string, answers: () => Record<string, unknown>, script: (page: Page) => Promise<void>, tor = false): Scenario {
  return {
    get state() {
      return { ...scenarios[from]!.state, tor };
    },
    get answers() {
      return { ...scenarios[from]!.answers, ...answers() };
    },
    script,
  };
}

const log = Array.from({ length: 24 }, (_, i) => logLines[0]!.replace("0.000000Z", `${String(i).padStart(2, "0")}.000000Z`));
const kept = () => ({ storage, logs: log, export_logs: { name: "licash-logs.txt", base64: "aGk=" } });

const settings = async (page: Page) => {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId("rail-settings").click();
};
const click = async (page: Page, ...ids: string[]) => {
  for (const id of ids) {
    await page.getByTestId(id).first().click();
    await page.waitForTimeout(60);
  }
};
const advanced = async (page: Page) => {
  await settings(page);
  await page.getByTestId("advanced-mode").dispatchEvent("click");
  await page.waitForTimeout(100);
  await click(page, "to-advanced");
};
const base = "settings-about";

export const scenariosU9: Record<string, Scenario> = {
  "settings-about-storage": over(base, kept, async (p) => {
    await settings(p);
    await click(p, "to-about", "storage");
    await p.getByTestId("storage-total").waitFor();
  }),
  "settings-advanced-log": over(base, kept, async (p) => {
    await advanced(p);
    await p.getByTestId("show-log").dispatchEvent("click");
    await p.getByTestId("log-lines").waitFor();
  }),
  "settings-delete-wallet": over(base, kept, async (p) => {
    await advanced(p);
    await click(p, "delete-wallet");
    await p.getByTestId("delete-confirm").waitFor();
  }),
  "settings-delete-wallet-typed": over(base, kept, async (p) => {
    await advanced(p);
    await click(p, "delete-wallet");
    await p.getByTestId("delete-confirm").fill("delete");
  }),
  "settings-tor-reset": over(base, kept, async (p) => {
    await settings(p);
    await click(p, "to-network", "to-tor", "reset-tor");
    await p.getByTestId("reset-tor-confirm").waitFor();
  }, true),
};
