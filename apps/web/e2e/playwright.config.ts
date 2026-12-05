import { defineConfig } from "@playwright/test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const listen = "127.0.0.1:38380";

// The server of the web wallet, on the stack of apps/e2e/run.sh: its hub 1
// and swap provider as the site's defaults, the stack's endpoints allowed
// to connect (the CSP otherwise takes only https: and onion ones).
const serve = [
  "cargo run --locked --manifest-path apps/Cargo.toml -p licash-web-serve --",
  "--root apps/ui/dist/web",
  `--listen ${listen}`,
  "--network regtest",
  "--hub http://127.0.0.1:38338",
  "--provider http://127.0.0.1:38340",
  ...["38338", "38339", "38340"].map((port) => `--connect http://127.0.0.1:${port}`),
].join(" ");

export default defineConfig({
  testDir: "tests",
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 15 * 60_000,
  expect: { timeout: 10_000 },
  reporter: [["list"]],
  use: { baseURL: `http://${listen}`, trace: "retain-on-failure" },
  projects: [{ name: "chromium", use: { browserName: "chromium" } }],
  webServer: {
    command: serve,
    cwd: root,
    url: `http://${listen}/config.json`,
    reuseExistingServer: false,
    timeout: 5 * 60_000,
  },
});
