// The web wallet in a browser opens a vault at hub 1 of the regtest stack,
// and closes it with the hub: what a person sees choosing one, waiting while
// it is set up in the background, finding it protecting on the hub's page,
// and getting her reserve back on Bitcoin. The page is a test's
// (`?vaults=test`, see docs/web.md), built with the `vaults` feature
// (`LICASH_WEB_FEATURES=vaults`): without them it offers no vaults at all.
//
// Regtest's hubs open contracts under mock proofs, of 4 instances of which
// the hub keeps 2 (apps/contracts/src/hub/terms.rs), each some 25 MB and
// seconds of garbling in the browser's workers.

import { expect, test, type Page } from "@playwright/test";
import { ESPLORA, serveEsplora } from "../esplora";
import { mine } from "../stack";
import { hubLends, persistentContext, sats, vaultHelper } from "../vault-stack";

const PASSWORD = "correct horse battery";
const HUB = "http://127.0.0.1:38338";
const MINUTE = 60_000;

/** What the page said wrong: CSP violations, console errors, uncaught errors. */
const problems: string[] = [];

test.afterEach(() => {
  expect(problems).toEqual([]);
});

/** A wallet made on regtest in `page`, a test's (`?vaults=test`), with hub 1 added, on Home. */
async function makeWallet(page: Page) {
  await page.goto("/?vaults=test");
  await page.getByTestId("tour-skip").click({ timeout: 15_000 });
  const done = page.getByTestId("tour-done");
  if (await done.isVisible()) await done.click();
  await page.getByTestId("network-regtest").check();
  await page.getByTestId("password").fill(PASSWORD);
  await page.getByTestId("password-repeat").fill(PASSWORD);
  await page.getByTestId("create").click();
  await expect(page.getByTestId("words")).toBeVisible({ timeout: MINUTE });
  await page.getByTestId("wrote-them").click();
  await page.getByTestId("hub-url").fill(HUB);
  await page.getByTestId("add-hub-button").click();
  await expect(page.getByTestId("hub-added")).toContainText("127.0.0.1:38338");
  await page.getByTestId("hubs-done").click();
  await expect(page.getByTestId("home")).toBeVisible();
}

/**
 * The text of the row of what is on Bitcoin on the Money page ("Onchain
 * 60,000 sat"): where a page that offers vaults says it, as Home's card then
 * says only that a coin arrived.
 */
async function onchain(page: Page): Promise<string> {
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("to-money").click();
  const text = (await page.getByTestId("onchain").textContent().catch(() => "")) ?? "";
  await page.getByRole("button", { name: "Home" }).click();
  return text;
}

test("a vault is opened in the background, shows on its hub's page, and is closed with the hub", async ({ browser }) => {
  test.setTimeout(30 * MINUTE);
  const context = await persistentContext(browser);
  await context.addInitScript(() => {
    addEventListener("securitypolicyviolation", (e) =>
      console.error(`CSP violation: ${e.violatedDirective} blocked ${e.blockedURI}`),
    );
  });
  const page = await context.newPage();
  page.on("console", (m) => m.type() === "error" && problems.push(`console: ${m.text()}`));
  page.on("pageerror", (e) => problems.push(`page error: ${e.message}`));
  page.on("worker", (w) => w.on("console", (m) => m.type() === "error" && problems.push(`worker console: ${m.text()}`)));
  const esplora = await serveEsplora();
  try {
    await makeWallet(page);

    // Bitcoin is read through the stack's Esplora, which a vault's driver needs.
    await page.getByRole("button", { name: "Settings" }).click();
    await page.getByTestId("to-network").click();
    await page.getByTestId("to-bitcoin").click();
    await page.getByTestId("chain").fill(ESPLORA);
    await page.getByTestId("save-chain").click();
    await expect(page.getByTestId("problem")).toHaveCount(0);

    // A coin for a first vault, paid to the wallet's silent payment address and found in a block.
    await page.getByRole("button", { name: "Home" }).click();
    await page.getByTestId("to-receive").click();
    await page.getByTestId("other-ways").click();
    await page.getByTestId("way-silent").click();
    await expect(page.getByTestId("silent")).toContainText(/^tsp1/i, { timeout: MINUTE });
    const silent = ((await page.getByTestId("silent").textContent()) ?? "").trim();
    await expect.poll(hubLends, { timeout: 3 * MINUTE, intervals: [5_000] }).toBe(true);
    vaultHelper("a_coin_for_a_vault_is_paid_to_a_web_wallets_silent_address", silent);
    await expect
      .poll(async () => (mine(1), sats(await onchain(page))), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toBe(60_000);

    // Vaults are the page's own to offer: this one is a test's.
    await page.getByTestId("to-money").click();
    await page.getByTestId("to-vaults").click();
    await expect(page.getByTestId("vaults")).toBeVisible();
    await expect(page.getByTestId("no-vaults")).toBeVisible();
    await page.getByTestId("open-vault").click();
    await page.getByTestId("protect-hub").filter({ hasText: "38338" }).click();
    await expect(page.getByTestId("quote-price")).toBeVisible({ timeout: 2 * MINUTE });
    await expect(page.getByTestId("contract-problem")).toHaveCount(0);
    await page.getByTestId("protect").click();

    // The call came back: it is set up in the background, and shows as it goes.
    await expect(page.getByTestId("vaults")).toBeVisible({ timeout: 2 * MINUTE });
    const vault = page.getByTestId("contract");
    await expect(vault).toHaveCount(1, { timeout: MINUTE });
    await expect(vault.getByTestId("contract-state")).toHaveText("Setting up", { timeout: MINUTE });
    await expect(page.getByTestId("problem")).toHaveCount(0);

    // A reload in the middle of it: the opening is in the wallet's file, and
    // carries on from the step it was at.
    await page.reload();
    await expect(page.getByTestId("unlock")).toBeVisible({ timeout: MINUTE });
    await page.getByTestId("password").fill(PASSWORD);
    await page.getByTestId("unlock-button").click();
    await expect(page.getByTestId("home")).toBeVisible({ timeout: MINUTE });
    await page.getByTestId("to-money").click();
    await page.getByTestId("to-vaults").click();
    await expect(vault).toHaveCount(1, { timeout: MINUTE });

    // Garbling, its instances' upload and its signatures: minutes in a browser, then F is waiting for Bitcoin.
    await expect
      .poll(async () => (mine(1), (await vault.getByTestId("contract-state").textContent()) ?? ""), { timeout: 15 * MINUTE, intervals: [10_000] })
      .toMatch(/Confirming|Protecting/);
    await expect
      .poll(async () => (mine(1), (await vault.getByTestId("contract-state").textContent()) ?? ""), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toBe("Protecting");

    // Its reserve stays hers: the page says how much.
    await vault.getByTestId("contract-toggle").click();
    const reserve = sats((await vault.getByTestId("contract-reserve").textContent()) ?? "");
    expect(reserve).toBeGreaterThan(0);

    // Its hub's page shows it too.
    await page.getByRole("button", { name: "Home" }).click();
    await page.getByTestId("to-money").click();
    await page.getByTestId("holding").filter({ hasText: "38338" }).click();
    await expect(page.getByTestId("money-hub")).toBeVisible();
    await expect(page.getByTestId("money-hub").getByTestId("contract-state")).toHaveText("Protecting");

    // Closed with the hub, cooperatively: the fold pays the wallet on Bitcoin.
    await page.getByRole("button", { name: "Home" }).click();
    await page.getByTestId("to-money").click();
    await page.getByTestId("to-vaults").click();
    await page.getByTestId("contract-toggle").click();
    await page.getByTestId("close-contract").click();
    await page.getByTestId("end-close").click();
    // The sheet closes once the hub has signed: the call may wait for a round that drives the vaults, then asks the hub.
    await expect(page.getByTestId("end-close")).toHaveCount(0, { timeout: 4 * MINUTE });
    await expect(page.getByTestId("problem")).toHaveCount(0);
    // Ended, or gone from the page, which shows an ended vault only while its fold is awaited.
    const stood = async () => {
      const state = page.getByTestId("contract-state");
      return (await state.count()) ? ((await state.first().textContent()) ?? "") : "gone";
    };
    await expect
      .poll(async () => (mine(1), await stood()), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toMatch(/^(Ended|gone)$/);
    // The reserve, and what the hub paid of her notes, are coins of hers on Bitcoin again.
    await expect
      .poll(async () => (mine(1), sats(await onchain(page))), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toBeGreaterThanOrEqual(reserve);
  } finally {
    esplora.close();
    await context.close();
  }
});
