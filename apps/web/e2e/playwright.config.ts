import { defineConfig } from "@playwright/test";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const listen = "127.0.0.1:38380";
// The page over the wasm package built with the vaults (`web-vaults` of
// apps/ui/build.ts), if there is one: served on a port of its own, for the
// vaults' test alone, while the other tests keep testing the default build,
// which opens no vault.
const vaultsRoot = "apps/ui/dist/web-vaults";
const vaultsListen = "127.0.0.1:38381";
const withVaults = existsSync(`${root}${vaultsRoot}`);

// The server of the web wallet, on the stack of apps/e2e/run.sh: its hub 1
// and swap provider as the site's defaults, the stack's endpoints allowed
// to connect (the CSP otherwise takes only https: and onion ones), and the
// stack's Nostr relay, which the hubs name for mailboxes and the deploy names
// for finding hubs and providers announced.
const serve = (siteRoot: string, at: string) => [
  "cargo run --locked --manifest-path apps/Cargo.toml -p licash-web-serve --",
  `--root ${siteRoot}`,
  `--listen ${at}`,
  "--network regtest",
  "--hub http://127.0.0.1:38338",
  "--provider http://127.0.0.1:38340",
  ...["38338", "38339", "38340", "38341"].map((port) => `--connect http://127.0.0.1:${port}`),
  "--connect ws://127.0.0.1:38390",
  // The Esplora API the browser tests serve over the stack's Bitcoin Core.
  "--connect http://127.0.0.1:38391",
  "--relay ws://127.0.0.1:38390",
].join(" ");

export default defineConfig({
  testDir: "tests",
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 15 * 60_000,
  expect: { timeout: 10_000 },
  reporter: [["list"]],
  use: { trace: "retain-on-failure", actionTimeout: 2 * 60_000 },
  projects: [
    { name: "chromium", testIgnore: /vaults\.spec\.ts/, use: { browserName: "chromium", baseURL: `http://${listen}` } },
    ...(withVaults
      ? [{ name: "vaults", testMatch: /vaults\.spec\.ts/, use: { browserName: "chromium" as const, baseURL: `http://${vaultsListen}` } }]
      : []),
  ],
  webServer: [
    { command: serve("apps/ui/dist/web", listen), cwd: root, url: `http://${listen}/config.json`, reuseExistingServer: false, timeout: 5 * 60_000 },
    ...(withVaults
      ? [{ command: serve(vaultsRoot, vaultsListen), cwd: root, url: `http://${vaultsListen}/config.json`, reuseExistingServer: false, timeout: 5 * 60_000 }]
      : []),
  ],
});
