// Shot scenarios of the desktop app watching with its window closed: Settings'
// two switches (the mock's `tauri` stand-in answers the app's `background`
// command, `tray` says whether there is a tray icon), none of it on the web,
// and the vault wording for each case: watched closed (as Android's) or only
// while open. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { caps?: Scenario["caps"]; tauri?: boolean; tray?: boolean; script: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return scenarios[name]!.answers;
  },
  caps: change.caps,
  tauri: change.tauri,
  tray: change.tray,
  script: change.script,
});

const invoked = (page: Page) => page.evaluate(() => (window as unknown as { __invoked: { command: string; args: { on: boolean } }[] }).__invoked.filter((i) => i.command.startsWith("set_")));

export const scenariosTray: Record<string, Scenario> = {
  // With a tray icon: watching on, starting at login off; each switch asks the app.
  "settings-tray": from("settings", {
    tauri: true,
    tray: true,
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      const watching = page.getByTestId("keep-watching");
      await watching.waitFor();
      if (!(await watching.isChecked())) throw new Error("watching is not on by default");
      const login = page.getByTestId("start-at-login");
      if (await login.isChecked()) throw new Error("starting at login is on by default");
      await page.getByText("Closing the window hides it to the tray icon").waitFor();
      await login.click();
      await watching.click();
      await page.getByText("Closing the window quits", { exact: true }).waitFor();
      const asked = await invoked(page);
      if (JSON.stringify(asked.map((i) => [i.command, i.args.on])) !== JSON.stringify([["set_autostart", true], ["set_keep_watching", false]])) throw new Error(`asked ${JSON.stringify(asked)}`);
    },
  }),
  // No tray icon (Linux without the library): the row says closing quits.
  "settings-no-tray": from("settings", {
    tauri: true,
    tray: false,
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("keep-watching").waitFor();
      await page.getByText("This system gave no tray icon, so closing the window quits").waitFor();
    },
  }),
  // The web page has no such rows.
  "settings-web-no-tray": from("settings", {
    caps: "web",
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("to-about").waitFor();
      if (await page.getByTestId("keep-watching").count()) throw new Error("the web page offers to keep watching");
    },
  }),
  // The sheet choosing a vault: with the tray, watched as on Android; without, only while open.
  "vault-quote-tray": from("vault-quote", {
    tauri: true,
    tray: true,
    script: async (page) => {
      await scenarios["vault-quote"]!.script!(page);
      await page.getByTestId("contract-duty").waitFor();
      if (await page.getByTestId("contract-unwatched").count()) throw new Error("a watching app is told it does not watch");
    },
  }),
  "vault-quote-no-tray": from("vault-quote", {
    tauri: true,
    tray: false,
    script: async (page) => {
      await scenarios["vault-quote"]!.script!(page);
      await page.getByTestId("contract-unwatched").waitFor();
    },
  }),
};
