// Shot scenarios of the web's log: the rows of Advanced and About shown on the
// web too, the log read and exported through the web core's `logs` and
// `export_logs`. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { caps?: Scenario["caps"]; answers?: () => Record<string, unknown>; script: (page: Page) => Promise<void> }): Scenario => ({
  caps: change.caps,
  get state() {
    return scenarios[name]!.state as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  script: change.script,
});

export const scenariosLogs: Record<string, Scenario> = {
  // The log and the storage, on the web too.
  "settings-web-log": from("settings-advanced-on", {
    caps: "web-vaults",
    answers: () => ({ logs: ["12:00:01 INFO the wallet opened", "12:00:05 WARN a hub did not answer"] }),
    script: async (page) => {
      await scenarios["settings-advanced-on"]!.script!(page);
      await page.getByTestId("to-advanced").click();
      await page.getByTestId("show-log").dispatchEvent("click");
      await page.getByTestId("log-lines").waitFor();
      await page.getByText("a hub did not answer").waitFor();
    },
  }),
  "settings-web-about": from("settings", {
    caps: "web-vaults",
    answers: () => ({ export_logs: { name: "licash-logs.txt", base64: btoa("log") } }),
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("to-about").click();
      await page.getByTestId("storage").waitFor();
      // The export is a download of the file the core answers, as the desktop's is.
      const [download] = await Promise.all([page.waitForEvent("download"), page.getByTestId("export-logs").click()]);
      if (download.suggestedFilename() !== "licash-logs.txt") throw new Error(`saved as ${download.suggestedFilename()}`);
    },
  }),
};
