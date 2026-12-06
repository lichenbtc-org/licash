// Shot scenarios of asking to tell of payments (notify-ask.tsx): on the first
// open of a wallet, in a click; once, never nagging; not where the browser
// decided or has none, nor on the desktop. The mock gives the browser's say
// (`notification`). Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { notification?: Scenario["notification"]; caps?: Scenario["caps"]; script: (page: Page) => Promise<void> }): Scenario => ({
  caps: change.caps,
  notification: change.notification,
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return scenarios[name]!.answers;
  },
  script: change.script,
});

const kept = (page: Page, key: string) => page.evaluate((k) => localStorage.getItem(k), key);
const permission = (page: Page) => page.evaluate(() => (window as unknown as { Notification: { permission: string } }).Notification.permission);
const sheet = (page: Page) => page.getByRole("dialog", { name: "Tell you of payments?" });

export const scenariosNotify: Record<string, Scenario> = {
  // A wallet opened for the first time with the browser undecided: asked, in Android's way, once the wallet is on screen.
  "notify-first-open": from("home-funded", {
    caps: "web-vaults",
    notification: "default",
    script: async (page) => {
      await sheet(page).waitFor();
      if ((await permission(page)) !== "default") throw new Error("the browser was asked before the click");
      if ((await kept(page, "licash.notify-asked")) !== null) throw new Error("kept as asked before it was");
    },
  }),
  // Allow: the browser asked in that click, the switch on, and never again, though the page is opened again.
  "notify-allow": from("home-funded", {
    caps: "web-vaults",
    notification: "default",
    script: async (page) => {
      await sheet(page).waitFor();
      await page.getByTestId("notify-allow").click();
      await sheet(page).waitFor({ state: "detached" });
      if ((await permission(page)) !== "granted") throw new Error("the browser was not asked");
      if ((await kept(page, "licash.notify")) !== "1") throw new Error("the switch is not on");
      if ((await kept(page, "licash.notify-asked")) !== "1") throw new Error("not kept as asked");
      // The page opened again, the browser still undecided as the stand-in is: not asked again.
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("asked again");
    },
  }),
  // Not now: nothing asked of the browser, the switch not on, and not asked again.
  "notify-not-now": from("home-funded", {
    caps: "web-vaults",
    notification: "default",
    script: async (page) => {
      await sheet(page).waitFor();
      await page.getByTestId("notify-not-now").click();
      await sheet(page).waitFor({ state: "detached" });
      if ((await permission(page)) !== "default") throw new Error("the browser was asked on Not now");
      if ((await kept(page, "licash.notify")) === "1") throw new Error("the switch went on");
      if ((await kept(page, "licash.notify-asked")) !== "1") throw new Error("not kept as asked");
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("nagged");
    },
  }),
  // Escape is Not now.
  "notify-escape": from("home-funded", {
    caps: "web-vaults",
    notification: "default",
    script: async (page) => {
      await sheet(page).waitFor();
      await page.waitForFunction(() => document.querySelector("[role=dialog]")?.contains(document.activeElement));
      await page.keyboard.press("Escape");
      await sheet(page).waitFor({ state: "detached" });
      if ((await kept(page, "licash.notify-asked")) !== "1") throw new Error("not kept as asked");
    },
  }),
  // The browser decided already, either way: nothing to ask.
  "notify-decided": from("home-funded", {
    caps: "web-vaults",
    notification: "granted",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("asked of a browser that had granted it");
    },
  }),
  "notify-denied": from("home-funded", {
    caps: "web-vaults",
    notification: "denied",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("asked of a browser that had refused it");
    },
  }),
  // A browser with no notifications: nothing to ask.
  "notify-none": from("home-funded", {
    caps: "web-vaults",
    notification: "none",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("asked where there are no notifications");
    },
  }),
  // The desktop app needs no permission: not asked, whatever a webview says.
  "notify-desktop": from("home-funded", {
    notification: "default",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(400);
      if (await sheet(page).count()) throw new Error("the desktop app asked");
    },
  }),
  // Settings keeps its switch.
  "notify-settings": from("settings", {
    caps: "web-vaults",
    notification: "granted",
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("notify").waitFor();
    },
  }),
};
