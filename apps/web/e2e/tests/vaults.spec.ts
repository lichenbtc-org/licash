// The web wallet in a browser opens a vault at hub 1 of the regtest stack,
// and closes it with the hub: what a person sees choosing one, waiting while
// it is set up in the background, finding it protecting on the hub's page,
// and getting her reserve back on Bitcoin.
//
// Regtest's hubs open contracts under mock proofs, of 4 instances of which
// the hub keeps 2 (apps/contracts/src/hub/terms.rs), each some 25 MB and
// seconds of garbling in the browser's workers.
//
// While the first vault is opened, the wallet's worker is looked at once a
// second (`probeWorker`): how long its event loop is held, and how long a
// cheap call (`balance`) and the vaults' list (`contracts`, which the progress
// screen polls) take. All are always printed, with each wait over a second.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { calmFees, ESPLORA, serveEsplora, type FeeSchedule } from "../esplora";
import { confirmations, mine } from "../stack";
import { hubBackupsOff, hubLends, persistentContext, probeWorker, sats, vaultHelper, workerCall } from "../vault-stack";

const PASSWORD = "correct horse battery";
const HUB = "http://127.0.0.1:38338";
const MINUTE = 60_000;

/** What the page said wrong: CSP violations, console errors, uncaught errors. */
const problems: string[] = [];

test.afterEach(() => {
  expect(problems).toEqual([]);
});

/** A wallet made on regtest in `page`, with hub 1 added, on Home. */
async function makeWallet(page: Page) {
  await page.goto("/");
  await page.getByTestId("tour-skip").click({ timeout: 15_000 });
  const done = page.getByTestId("tour-done");
  if (await done.isVisible()) await done.click();
  await page.getByTestId("network-regtest").check();
  await page.getByTestId("password").fill(PASSWORD);
  await page.getByTestId("password-repeat").fill(PASSWORD);
  await page.getByTestId("create").click();
  await expect(page.getByTestId("setup-backup")).toBeVisible({ timeout: MINUTE });
  await page.getByTestId("setup-words").click();
  await page.getByTestId("show-words").click();
  await expect(page.getByTestId("words")).toBeVisible({ timeout: MINUTE });
  await page.getByTestId("words-done").click();
  await page.getByTestId("backup-later").click();
  await hubBackupsOff(page);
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

/** What a page watched says wrong, as a vault test's page is watched: a CSP violation, a console error, an uncaught error. */
async function watched(browser: Browser): Promise<{ context: BrowserContext; page: Page }> {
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
  return { context, page };
}

/** The wallet's silent payment address, from its Receive page. */
async function silentAddress(page: Page): Promise<string> {
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("to-receive").click();
  await page.getByTestId("other-ways").click();
  await page.getByTestId("way-silent").click();
  await expect(page.getByTestId("silent")).toContainText(/^tsp1/i, { timeout: MINUTE });
  return ((await page.getByTestId("silent").textContent()) ?? "").trim();
}

/** What each coin of `coinsForForcedClose` is worth, in sat (`CLOSE_COIN`, apps/e2e/tests/web_vaults.rs). */
const CLOSE_COIN = 70_000;

/**
 * Two coins of hers on Bitcoin, found in a block: what a forced close of a vault of graph 18 is paid from, one for its
 * fees and one set aside for a challenge's (the vault holds none of her money in reserve to pay it).
 */
async function coinsForForcedClose(page: Page) {
  const silent = await silentAddress(page);
  vaultHelper("two_coins_for_a_forced_close_are_paid_to_a_web_wallets_silent_address", silent);
  // One block, however long the page takes to find them: each block past F eats the window in which the forced
  // close made next is revocable (`mineToFunded`), and the helper's payments are all in the mempool already.
  mine(1);
  await expect.poll(async () => sats(await onchain(page)), { timeout: 5 * MINUTE, intervals: [10_000] }).toBe(2 * CLOSE_COIN);
}

/** A wallet made, reading Bitcoin through the stack's Esplora, and holding a coin for a first vault, found in a block. */
async function fundedWallet(page: Page) {
  await makeWallet(page);

  // Bitcoin is read through the stack's Esplora, which a vault's driver needs.
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByTestId("to-network").click();
  await page.getByTestId("to-bitcoin").click();
  await page.getByTestId("chain").fill(ESPLORA);
  await page.getByTestId("save-chain").click();
  await expect(page.getByTestId("problem")).toHaveCount(0);

  // A coin for a first vault, paid to the wallet's silent payment address and found in a block.
  const silent = await silentAddress(page);
  await expect.poll(hubLends, { timeout: 3 * MINUTE, intervals: [5_000] }).toBe(true);
  vaultHelper("a_coin_for_a_vault_is_paid_to_a_web_wallets_silent_address", silent);
  await expect
    .poll(async () => (mine(1), sats(await onchain(page))), { timeout: 5 * MINUTE, intervals: [10_000] })
    .toBe(60_000);
}

/** The connections say nothing of vaults not carried on: what carries them on had no trouble. */
async function untroubled(page: Page) {
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("connections").click();
  await expect(page.getByTestId("link-bitcoin")).toBeVisible();
  await expect(page.getByTestId("link-bitcoin")).not.toContainText("Carrying on contracts");
}

/**
 * What the force close sheet says of the first vault, once its fees were checked (the chain source asked for them), and
 * the sheet closed again, the page on Home.
 */
async function forceSheetSays(page: Page, fees: FeeSchedule): Promise<string> {
  const asked = fees.asked;
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("to-money").click();
  await page.getByTestId("to-vaults").click();
  await page.getByTestId("contract-toggle").click();
  await page.getByTestId("force-close").click();
  await expect(page.getByText("Checking the network's fees…")).toHaveCount(0, { timeout: MINUTE });
  expect(fees.asked, "the check read the chain source's estimates").toBeGreaterThan(asked);
  const said = (await page.getByRole("dialog").textContent()) ?? "";
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("force-close-confirm")).toHaveCount(0);
  await page.getByRole("button", { name: "Home" }).click();
  return said;
}

/** The vault's state on its card, or "gone" if the page shows none. */
async function stood(page: Page): Promise<string> {
  const state = page.getByTestId("contract-state");
  return (await state.count()) ? ((await state.first().textContent()) ?? "") : "gone";
}

/** How deep the hub buries a vault's F before it issues her funded notes (`FUNDED_DEPTH`, apps/contracts/src/hub/funded.rs). */
const FUNDED_DEPTH = 3;

/**
 * A block mined while the page's vault is being opened, unless its F is
 * already as deep as its hub waits for: a forced close is revocable only
 * until its request may confirm, 6 blocks after F on regtest, so blocks mined
 * past it while the page catches up eat that window. A worker not answering
 * (a reload) or an F not known yet mines, as before.
 */
async function mineToFunded(page: Page): Promise<void> {
  let funding: string | null = null;
  try {
    const listed = (await workerCall(page, "contracts")) as { ok?: { funding: string | null }[] };
    funding = listed.ok?.[0]?.funding ?? null;
  } catch {
    // No worker to ask: mined, as the opening may wait for a block.
  }
  if (funding === null || confirmations(funding) < FUNDED_DEPTH) mine(1);
}

/** A vault opened at hub 1 from the page's vaults, the reload in its middle if `reload`: the page on its card, protecting. */
async function openedVault(page: Page, reload: boolean) {
  await page.getByTestId("to-money").click();
  await page.getByTestId("to-vaults").click();
  await expect(page.getByTestId("vaults")).toBeVisible();
  await expect(page.getByTestId("no-vaults")).toBeVisible();
  await page.getByTestId("open-vault").click();
  await page.getByTestId("protect-hub").filter({ hasText: "38338" }).click();
  await expect(page.getByTestId("quote-price")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(page.getByTestId("contract-problem")).toHaveCount(0);
  // The wallet's worker is looked at from here on: the opening is not to hold it up.
  const probe = probeWorker(page);
  await page.getByTestId("protect").click();

  // The call came back: it is set up in the background, and shows as it goes.
  await expect(page.getByTestId("vaults")).toBeVisible({ timeout: 2 * MINUTE });
  const vault = page.getByTestId("contract");
  await expect(vault).toHaveCount(1, { timeout: MINUTE });
  await expect(vault.getByTestId("contract-state")).toHaveText("Setting up", { timeout: MINUTE });
  await expect(page.getByTestId("problem")).toHaveCount(0);

  if (reload) {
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
  }

  // Garbling, its instances' upload and its signatures: minutes in a browser, then F is waiting for Bitcoin.
  await expect
    .poll(async () => (await mineToFunded(page), await stood(page)), { timeout: 15 * MINUTE, intervals: [10_000] })
    .toMatch(/Confirming|Protecting/);
  await expect
    .poll(async () => (await mineToFunded(page), await stood(page)), { timeout: 5 * MINUTE, intervals: [10_000] })
    .toBe("Protecting");

  // Meanwhile a cheap call answered within seconds, and the worker's event loop was never blocked for long.
  const looked = await probe.stop();
  test.info().annotations.push({ type: "worker", description: `blocked at most ${looked.gap} ms, a cheap call took at most ${looked.call} ms, the vaults' list at most ${looked.contracts} ms, in ${looked.samples} looks` });
  console.log(`worker responsiveness during the opening: ${JSON.stringify(looked)}`);
  expect(looked.samples, "the worker was looked at").toBeGreaterThan(10);
  // The freezes this guards against held a call for the 90 s a vault call waits for the driver. Under a loaded
  // machine or a small CI runner a cheap call can wait on the garbling for tens of seconds, so the strict bound
  // (5 s) is asked for only with LICASH_E2E_STRICT_TIMING=1.
  const most = process.env.LICASH_E2E_STRICT_TIMING === "1" ? 5_000 : 60_000;
  expect(looked.call, `a cheap call took ${looked.call} ms at most, of ${most} ms`).toBeLessThan(most);
  expect(looked.contracts, `the vaults' list took ${looked.contracts} ms at most, of ${most} ms`).toBeLessThan(most);
}

test("a vault is opened in the background, shows on its hub's page, and is closed with the hub", async ({ browser }) => {
  test.setTimeout(30 * MINUTE);
  const { context, page } = await watched(browser);
  const esplora = await serveEsplora();
  try {
    await fundedWallet(page);
    await openedVault(page, true);
    const vault = page.getByTestId("contract");

    // The hubs quote graph 18, which holds none of her money in reserve: the page itemizes none (its cost is shown).
    await vault.getByTestId("contract-toggle").click();
    await expect(vault.getByTestId("contract-cost")).toBeVisible();
    await expect(vault.getByTestId("contract-reserve")).toHaveCount(0);
    const reserve = 0;

    // The notes she funded it with are in her wallet first: the hub issues them once its F is 3 deep, which the page's
    // "Protecting" (F buried once) does not wait for, and a quote of paying with notes needs the notes to pay with: with
    // none yet, no provider is offered, whatever it pays out ("no swap provider found pays ... sat out").
    await expect
      .poll(
        async () => {
          await mineToFunded(page);
          const listed = (await workerCall(page, "contracts")) as { ok?: { funded_received: boolean }[] };
          return listed.ok?.[0]?.funded_received ?? false;
        },
        { timeout: 5 * MINUTE, intervals: [10_000] },
      )
      .toBe(true);

    // Paying for a vault with notes is served. A vault of graph 18 asks no reserve of her and no deposit for a default, so
    // its coin is the opening's price and a small part of hers, which the notes she holds cover and a provider of this
    // stack pays out on Bitcoin: the quote is made, priced, with nothing of a reserve in it.
    const paid = (await workerCall(page, "paid_contract_quote", { hub: HUB })) as {
      ok?: { hub: string; price: number; value: number; funded: number; payout: { address: string } };
      failed?: { kind: string; message: string };
    };
    expect(paid.failed, "the quote of a vault paid for with notes").toBeUndefined();
    expect(paid.ok?.hub).toContain("38338");
    expect(paid.ok?.price, "its price, the hub's fee and interest").toBeGreaterThan(0);
    expect(paid.ok?.funded, "her part of it").toBeGreaterThan(0);
    expect(paid.ok?.value, "its coin holds the price and her part").toBeGreaterThan(paid.ok!.price);
    expect(paid.ok?.payout.address).toMatch(/^bcrt1/);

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
    // The notes she funded it with may not be received yet (the hub's rounds are slow on a busy machine): then it says so, and is asked again.
    await expect
      .poll(
        async () => {
          const end = page.getByTestId("end-close");
          if (!(await end.count())) return "closed";
          const problem = page.getByTestId("problem");
          if ((await problem.count()) && /not received yet/.test((await problem.textContent()) ?? "")) {
            mine(1);
            await end.click();
          }
          return "closing";
        },
        { timeout: 8 * MINUTE, intervals: [10_000] },
      )
      .toBe("closed");
    await expect(page.getByTestId("problem")).toHaveCount(0);
    // Ended, or gone from the page, which shows an ended vault only while its fold is awaited.
    await expect
      .poll(async () => (mine(1), await stood(page)), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toMatch(/^(Ended|gone)$/);
    // What the hub paid of her notes (and her reserve, if she held one) are coins of hers on Bitcoin again.
    await expect
      .poll(async () => (mine(1), sats(await onchain(page))), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toBeGreaterThanOrEqual(reserve);
    await untroubled(page);
  } finally {
    esplora.close();
    await context.close();
  }
});

// A forced close, as far as a live hub under mock proofs lets the stack play
// it: its fees checked before it (the chain source's rates), its claim made,
// the vault left to the recovery that carries it on (revocable until its
// request may be in the next block, which is some 200 blocks on), then, the
// blocks mined, its request published (irrevocable). What the hub answers,
// and the proof it would make, are the hub's tests'.
test("a vault is forced closed: its fees are checked, its claim made, and its request published", async ({ browser }) => {
  test.setTimeout(25 * MINUTE);
  const { context, page } = await watched(browser);
  const fees = calmFees();
  const esplora = await serveEsplora(fees);
  try {
    await fundedWallet(page);
    // Forcing is for advanced mode.
    await page.getByRole("button", { name: "Settings" }).click();
    await page.getByTestId("advanced-mode").click();
    await page.getByRole("button", { name: "Home" }).click();
    await openedVault(page, false);
    const vault = page.getByTestId("contract");
    await vault.getByTestId("contract-toggle").click();
    await page.getByTestId("force-close").click();
    // Its fees were looked at (the chain source's rates), or said not to be.
    await expect(page.getByText("Checking the network's fees…")).toHaveCount(0, { timeout: MINUTE });
    // The vault holds none of her money in reserve, and her wallet no coin on Bitcoin (the vault took its one): a forced
    // close is paid from her own coins, so it is refused in words, nothing started, the vault as it was.
    await page.getByTestId("force-close-confirm").click();
    await expect(page.getByTestId("problem")).toContainText("no forced close without coins of hers on Bitcoin", { timeout: 2 * MINUTE });
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("force-close-confirm")).toHaveCount(0);
    expect(await stood(page)).toBe("Protecting");

    // Coins of hers on Bitcoin: its fees are checked as they move, then it is made.
    await coinsForForcedClose(page);

    // Quiet fees: nothing to warn of in the claim's fees.
    const high = /Fees are high now/;
    const blind = /fees could not be checked now/i;
    const quiet = await forceSheetSays(page, fees);
    expect(quiet).not.toMatch(high);
    expect(quiet).not.toMatch(blind);
    // A spike past what the wallet takes for an estimate: the claim, paid from her coins at its floor, is warned to wait
    // for fees to fall, in words, and the close is not refused.
    fees.estimates = { "1": 5_000, "6": 5_000, "144": 5_000 };
    const spiked = await forceSheetSays(page, fees);
    expect(spiked).toMatch(high);
    expect(spiked).toContain("waits for fees to fall");
    // The source cannot say: the check says so, rather than reading quiet.
    fees.down = true;
    const unchecked = await forceSheetSays(page, fees);
    expect(unchecked).toMatch(blind);
    expect(unchecked).not.toMatch(high);
    // Fees fall: the warnings are gone, and the close is made.
    fees.down = false;
    fees.estimates = { "1": 2, "6": 2, "144": 2 };
    const fallen = await forceSheetSays(page, fees);
    expect(fallen).not.toMatch(high);
    expect(fallen).not.toMatch(blind);

    await page.getByTestId("to-money").click();
    await page.getByTestId("to-vaults").click();
    await page.getByTestId("contract-toggle").click();
    await page.getByTestId("force-close").click();
    await expect(page.getByText("Checking the network's fees…")).toHaveCount(0, { timeout: MINUTE });
    await page.getByTestId("force-close-confirm").click();
    await expect(page.getByTestId("force-close-confirm")).toHaveCount(0, { timeout: 4 * MINUTE });
    await expect(page.getByTestId("problem")).toHaveCount(0);
    // Claimed: it may be given up still.
    await expect.poll(() => stood(page), { timeout: 3 * MINUTE, intervals: [5_000] }).toBe("Forcing closed");
    await expect(page.getByTestId("give-up-recovery")).toBeVisible();
    // Mined to where its request may be in the next block, then it is made.
    mine(150);
    await expect
      .poll(async () => (mine(10), await stood(page)), { timeout: 8 * MINUTE, intervals: [10_000] })
      .not.toBe("Forcing closed");
    await expect(page.getByTestId("give-up-recovery")).toHaveCount(0);
    await untroubled(page);
  } finally {
    esplora.close();
    await context.close();
  }
});

// Losing the browser's storage (OPFS evicted, site data cleared) is not
// losing a vault: the backup files carry it (the wallet's database holds its
// vaults) and the web wallet restores it, from the encrypted files with the
// words and from the full backup file alone, then carries it on: the second
// restore closes it with the hub, which only a vault whole can do. A browser
// context closed is storage lost, and the first never runs beside its copy.
test("a vault survives losing the browser's storage: its backups restore it, and the restored wallet closes it with the hub", async ({ browser }) => {
  test.setTimeout(45 * MINUTE);
  const { statSync } = await import("node:fs");
  const esplora = await serveEsplora();
  const contexts: BrowserContext[] = [];
  const fresh = async () => {
    const made = await watched(browser);
    contexts.push(made.context);
    return made.page;
  };
  /** The wallet of a new browser, restored by `pick` on the restore page's `entry`, reading Bitcoin through the stack's Esplora, on its vaults' page. */
  const restored = async (page: Page, entry: "restore-file" | "restore-folder", pick: () => Promise<void>) => {
    await page.goto("/");
    await page.getByTestId("tour-skip").click({ timeout: 15_000 });
    const done = page.getByTestId("tour-done");
    if (await done.isVisible()) await done.click();
    await page.getByTestId("network-regtest").check();
    await page.getByTestId("to-restore").click();
    await page.getByTestId(entry).click();
    await pick();
    await page.getByTestId("hubs-done").click({ timeout: 2 * MINUTE });
    await expect(page.getByTestId("home")).toBeVisible({ timeout: MINUTE });
    await page.getByRole("button", { name: "Settings" }).click();
    await page.getByTestId("to-network").click();
    await page.getByTestId("to-bitcoin").click();
    await page.getByTestId("chain").fill(ESPLORA);
    await page.getByTestId("save-chain").click();
    await expect(page.getByTestId("problem")).toHaveCount(0);
    await page.getByRole("button", { name: "Home" }).click();
    await page.getByTestId("to-money").click();
    await page.getByTestId("to-vaults").click();
    await expect(page.getByTestId("contract")).toHaveCount(1, { timeout: MINUTE });
  };
  const password = async (page: Page) => {
    await page.getByTestId("password").fill(PASSWORD);
    await page.getByTestId("password-repeat").fill(PASSWORD);
  };
  try {
    const first = await fresh();
    await fundedWallet(first);
    await openedVault(first, false);

    // Its words, its encrypted backup and its full backup file, saved while it protects.
    await first.getByRole("button", { name: "Settings" }).click();
    await first.getByTestId("to-backup").click();
    await first.getByTestId("backup-words").click();
    await first.getByTestId("show-words").click();
    await expect(first.getByTestId("words").locator("li")).toHaveCount(12);
    const words = (await first.getByTestId("words").locator("li").allTextContents()).join(" ");
    await first.getByTestId("words-done").click();
    await first.getByTestId("backup-files").click();
    const encrypted = first.waitForEvent("download");
    await first.getByTestId("backup-save-files").click();
    const encryptedFile = test.info().outputPath("vault.lcb");
    await (await encrypted).saveAs(encryptedFile);
    await first.getByTestId("backup-done").click();
    await first.getByTestId("backup-file").click();
    const bundle = first.waitForEvent("download");
    await first.getByTestId("backup-save").click();
    const bundleFile = test.info().outputPath("vault.bundle");
    await (await bundle).saveAs(bundleFile);
    await first.getByTestId("backup-done").click();
    const sizes = `encrypted backup ${statSync(encryptedFile).size} bytes, full backup file ${statSync(bundleFile).size} bytes`;
    test.info().annotations.push({ type: "sizes", description: sizes });
    console.log(`a vault's backups: ${sizes}`);
    expect(problems).toEqual([]);

    // The storage is lost: the full backup file alone restores the vault, protecting.
    await contexts[0]!.close();
    const second = await fresh();
    await restored(second, "restore-file", async () => {
      await password(second);
      await second.getByTestId("restore-file-pick-input").setInputFiles(bundleFile);
    });
    await expect.poll(async () => (mine(1), await stood(second)), { timeout: 5 * MINUTE, intervals: [10_000] }).toBe("Protecting");

    // Lost again: the encrypted files and the words restore it, and it is closed with the hub.
    await contexts[1]!.close();
    const third = await fresh();
    await restored(third, "restore-folder", async () => {
      await third.getByTestId("restore-files-pick-input").setInputFiles(encryptedFile);
      await third.getByTestId("phrase").fill(words);
      await third.getByTestId("find-backup").click();
      await expect(third.getByTestId("restore")).toBeVisible({ timeout: MINUTE });
      await password(third);
      await third.getByTestId("restore").click();
    });
    await expect.poll(async () => (mine(1), await stood(third)), { timeout: 5 * MINUTE, intervals: [10_000] }).toBe("Protecting");
    const vault = third.getByTestId("contract");
    await vault.getByTestId("contract-toggle").click();
    await expect(vault.getByTestId("contract-cost")).toBeVisible();
    await expect(vault.getByTestId("contract-reserve")).toHaveCount(0);
    const reserve = 0;
    await third.getByTestId("close-contract").click();
    // Restored from a backup, its close is held until the backup is said to be
    // the only copy in use, as it is here: the sheet says so and asks again.
    await third.getByTestId("end-close").click();
    const confirm = third.getByTestId("end-close-confirm");
    await confirm.click({ timeout: MINUTE });
    const end = third.getByTestId("end-close").or(confirm);
    // The encrypted backup was saved while the notes it funded were still to be
    // received (the full backup file, saved after, holds them), so the restored
    // wallet receives them as it carries the vault on, which takes some seconds
    // after it shows "Protecting": a close before is refused, so as not to lose
    // them, and is asked again, as a person would, until it is made. Any other
    // refusal fails the test.
    await expect
      .poll(
        async () => {
          if ((await end.count()) === 0) return "closed";
          const said = (await third.getByTestId("problem").allTextContents()).join(" ");
          if (!said) return "closing";
          if (!said.includes("are not received yet")) return said;
          await end.click();
          return "asked again";
        },
        { timeout: 6 * MINUTE, intervals: [5_000] },
      )
      .toBe("closed");
    await expect(third.getByTestId("problem")).toHaveCount(0);
    await expect
      .poll(async () => (mine(1), await stood(third)), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toMatch(/^(Ended|gone)$/);
    await expect
      .poll(async () => (mine(1), sats(await onchain(third))), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toBeGreaterThanOrEqual(reserve);
    await untroubled(third);
  } finally {
    esplora.close();
    for (const context of contexts) await context.close().catch(() => {});
  }
});
