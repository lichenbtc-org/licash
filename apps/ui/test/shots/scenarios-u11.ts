// Shot scenarios of U11: the QR scanner where Android has it besides Send,
// the recovery device's pairing code in the export sheet. Built on the
// answers of "settings-recovery-device" of scenarios.ts, read when asked (a
// getter), not at load: that file loads this one.

import type { Page } from "playwright";
import { qrPng } from "../u10-qr-png";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU12 } from "./scenarios-u12";

const CODE = "licashpair1" + "q".repeat(40);

const toScan = async (page: Page) => {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId("rail-settings").click();
  await page.getByTestId("to-recovery").first().click();
  await page.getByTestId("export-hub-entry").first().click();
  await page.getByTestId("scan-pairing").click();
  await page.getByTestId("scan-image").waitFor();
};

const over = (script: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return scenarios["settings-recovery-device"]!.state;
  },
  get answers() {
    return scenarios["settings-recovery-device"]!.answers;
  },
  script,
});

export const scenariosU11: Record<string, Scenario> = {
  "recovery-scan-sheet": over(toScan),
  // A code read: the field holds it, the sheet is gone.
  "recovery-scan-image": over(async (page) => {
    await toScan(page);
    await page.getByTestId("scan-image-input").setInputFiles({ name: "qr.png", mimeType: "image/png", buffer: Buffer.from(qrPng(CODE, 4)) });
    await page.waitForFunction((code) => (document.querySelector('[data-testid="export-code"]') as HTMLInputElement | null)?.value === code, CODE);
  }),
};

Object.assign(scenariosU11, scenariosU12);
