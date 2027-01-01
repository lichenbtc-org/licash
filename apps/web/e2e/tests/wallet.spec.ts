// The web wallet in a browser, against the regtest stack of apps/e2e: what
// a person sees creating a wallet, getting paid and paying over Lightning
// and in Licash, unlocking it, and opening it twice. One story, in order.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { blockDnAsked, calmFees, ESPLORA, redirectFollowed, serveEsplora } from "../esplora";
import { addressInvoice, fundProvider, helper, invoice, invoiceState, mine, newAddress, OUTSIDE, pay, receivedBy, relay, RELAY, sendTo, startDevice } from "../stack";
import { hubBackupsOff, workerCall } from "../vault-stack";

const HUB = "http://127.0.0.1:38338";
const HUB2 = "http://127.0.0.1:38339";
const BRIDGE = "http://127.0.0.1:38341";
const PASSWORD = "correct horse battery";
const MINUTE = 60_000;
const ZAP_NPUB = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";
const ZAP_SHORT = "npub180cvv07…yjh6w6";

test.describe.configure({ mode: "serial" });

let browser: Browser;
let alice: BrowserContext;
let bob: BrowserContext;
let a: Page;
let b: Page;
let aliceBalance = 0;
/** The Licash code of the second wallet, which the first pays in flow 4. */
let bobCode = "";
/** What the pages said wrong: CSP violations, console errors, uncaught errors. */
const problems: string[] = [];

/** Watch `page` and its workers for what no page of the wallet should say. */
async function watch(context: BrowserContext, who: string) {
  await context.addInitScript(() => {
    // The worker has its own scope: its violations come through its console.
    addEventListener("securitypolicyviolation", (e) =>
      console.error(`CSP violation: ${e.violatedDirective} blocked ${e.blockedURI}`),
    );
  });
  const note = (what: string) => problems.push(`${who}: ${what}`);
  context.on("page", (page) => {
    page.on("console", (m) => m.type() === "error" && note(`console: ${m.text()}`));
    page.on("pageerror", (e) => note(`page error: ${e.message}`));
    page.on("worker", (w) => w.on("console", (m) => m.type() === "error" && note(`worker console: ${m.text()}`)));
  });
}

async function balanceOf(page: Page): Promise<number> {
  const text = (await page.getByTestId("balance").textContent()) ?? "";
  // Whole sats: the page may show a fraction of one ("17,984.7").
  return /\d/.test(text) ? Math.round(Number(text.replace(/[^\d.]/g, ""))) : Number.NaN;
}

/** What the wallet at `balance` has spent since flow 2's. */
const spent = (balance: number) => aliceBalance - balance;

/** Welcome opens on the tour, as Android's does: skipped, as apps/e2e/tests/app.rs does. */
async function skipTour(page: Page) {
  await page.getByTestId("tour-skip").click({ timeout: 15_000 });
  const done = page.getByTestId("tour-done");
  if (await done.isVisible()) await done.click();
}

/** A wallet made on regtest in `page`, its words written down, on the screen to add a hub. */
async function createWallet(page: Page) {
  await page.goto("/");
  await skipTour(page);
  await page.getByTestId("network-regtest").check();
  await page.getByTestId("password").fill(PASSWORD);
  await page.getByTestId("password-repeat").fill(PASSWORD);
  await page.getByTestId("create").click();
  // Stored in the browser: Android's page (Wallet created, Back up your wallet), its words behind an entry, then on.
  await expect(page.getByTestId("setup-backup")).toBeVisible({ timeout: MINUTE });
  await page.getByTestId("setup-words").click();
  await page.getByTestId("show-words").click();
  await expect(page.getByTestId("words")).toBeVisible({ timeout: MINUTE });
  const words = await page.getByTestId("words").locator("li").allTextContents();
  expect(words).toHaveLength(12);
  expect(words.every((w) => /^[a-z]+$/.test(w))).toBe(true);
  await page.getByTestId("words-done").click();
  // The words seen: Continue, not Later.
  await expect(page.getByTestId("backup-later")).toHaveText("Continue");
  await page.getByTestId("backup-later").click();
  await hubBackupsOff(page);
}

/** A wallet made on regtest in `page`, with hub 1 added, on Home. */
async function makeWallet(page: Page) {
  await createWallet(page);
  await addHub(page);
}

/** Hub 1 typed in and added on the screen to add a hub, then Home. */
async function addHub(page: Page) {
  await page.getByTestId("hub-url").fill(HUB);
  await page.getByTestId("add-hub-button").click();
  await expect(page.getByTestId("hub-added")).toContainText("127.0.0.1:38338");
  await page.getByTestId("hubs-done").click();
  await expect(page.getByTestId("home")).toBeVisible();
  await expect(page.getByTestId("network").first()).toContainText("regtest");
}

test.beforeAll(async ({ browser: launched }) => {
  browser = launched;
  alice = await browser.newContext();
  bob = await browser.newContext();
  await watch(alice, "alice");
  await watch(bob, "bob");
  a = await alice.newPage();
  b = await bob.newPage();
});

test.afterAll(async () => {
  await alice.close();
  await bob.close();
});

test.afterEach(() => {
  expect(problems).toEqual([]);
});

test("1. a wallet is made on regtest, its words shown, a hub added", async () => {
  await makeWallet(a);
  await expect.poll(() => balanceOf(a)).toBe(0);
});

test("2. a wallet is paid over Lightning", async () => {
  test.setTimeout(6 * MINUTE);
  // Lightning is open once a provider is found to take it: the stack's has just been stocked, so asked again until it answers.
  await expect(async () => {
    await a.getByRole("button", { name: "Home" }).click({ timeout: 10_000 }).catch(() => {});
    await a.getByTestId("to-receive").click();
    await a.getByTestId("way-lightning").click({ timeout: 10_000 });
    await a.getByTestId("amount").waitFor({ timeout: 20_000 });
  }).toPass({ timeout: 3 * MINUTE });
  await a.getByTestId("amount").fill("20000");
  await a.getByTestId("done").click();
  const request = (await a.getByTestId("invoice-text").textContent()) ?? "";
  expect(request).toMatch(/^lnbcrt/);
  const paying = pay(OUTSIDE, request);
  await expect(a.getByTestId("outcome")).toContainText("Received", { timeout: 4 * MINUTE });
  expect(await paying, "the outside node's payment").toBe(true);
  await a.getByTestId("back").click();
  await expect.poll(() => balanceOf(a), { timeout: 3 * MINUTE }).toBeGreaterThan(19_000);
  aliceBalance = await balanceOf(a);
  expect(aliceBalance).toBeLessThanOrEqual(20_000);
});

test("3. a wallet pays a Lightning invoice", async () => {
  test.setTimeout(6 * MINUTE);
  const { request, hash } = invoice(OUTSIDE, 2_000);
  await a.getByTestId("to-send").click();
  await a.getByTestId("pay-to").fill(request);
  await a.getByTestId("continue").click();
  await expect(a.getByTestId("send-review")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("pay").click();
  await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
  await expect.poll(() => invoiceState(OUTSIDE, hash), { timeout: 3 * MINUTE }).toBe("SETTLED");
  await a.getByTestId("done").click();
  // The note locked is whole: its change is back once the swap settles.
  await expect
    .poll(async () => spent(await balanceOf(a)), { timeout: 3 * MINUTE })
    .toBeGreaterThanOrEqual(2_000);
  await expect.poll(async () => spent(await balanceOf(a)), { timeout: 3 * MINUTE }).toBeLessThanOrEqual(2_100);
  aliceBalance -= spent(await balanceOf(a));
});

test("4. a wallet pays another in Licash", async () => {
  test.setTimeout(6 * MINUTE);
  await makeWallet(b);
  await b.getByTestId("to-receive").click();
  const code = (await b.getByTestId("address").textContent()) ?? "";
  expect(code.length).toBeGreaterThan(20);
  bobCode = code;
  await b.getByTestId("set-amount").click();
  await expect(b.getByTestId("done")).toBeEnabled();
  await b.getByTestId("amount").fill("9007199254740.993");
  await expect(b.getByTestId("done")).toBeDisabled();
  await b.getByTestId("cancel-amount").click();

  await a.getByTestId("to-send").click();
  await a.getByTestId("pay-to").fill(code);
  await a.getByTestId("continue").click();
  await a.getByTestId("amount").fill("3000");
  await a.getByTestId("review").click();
  await expect(a.getByTestId("send-review")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("pay").click();
  await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(a.getByTestId("outcome")).toContainText("Sent");
  await a.getByTestId("done").click();

  await b.getByTestId("back").click();
  await expect.poll(() => balanceOf(b), { timeout: 3 * MINUTE }).toBe(3_000);
  await expect
    .poll(async () => aliceBalance - (await balanceOf(a)), { timeout: MINUTE })
    .toBeGreaterThanOrEqual(3_000);
  aliceBalance = await balanceOf(a);
});

test("4b. an activity entry opens its details, and Advanced mode its notes", async () => {
  // The payment of flow 4, the newest line of the wallet that sent it.
  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("activity").first().click();
  await expect(a.getByTestId("details")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("amount")).toContainText("3");
  await expect(a.getByTestId("state")).toBeVisible();
  await expect(a.getByTestId("fee")).toBeVisible();
  await expect(a.getByTestId("date")).toBeVisible();
  // The payment to hand over again is the wallet's to say.
  await a.getByTestId("hand-over").click();
  await expect(a.getByTestId("handover")).toBeVisible();
  // Without Advanced mode, no notes.
  await expect(a.getByTestId("notes-breakdown")).toHaveCount(0);
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("advanced-mode").click();
  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("activity").first().click();
  await expect(a.getByTestId("details")).toBeVisible({ timeout: MINUTE });
  await a.getByText("Notes", { exact: true }).click();
  await expect(a.getByTestId("notes-breakdown")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("note-spent").first()).toBeVisible();
  await expect(a.getByTestId("note-paid").first()).toBeVisible();
  // Advanced mode is left as it was found.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("advanced-mode").click();
  await a.getByRole("button", { name: "Home" }).click();
  await expect(a.getByTestId("home")).toBeVisible();
});

test("4c. a contact is named after paying, and Stats has figures", async () => {
  test.setTimeout(4 * MINUTE);
  await a.getByRole("button", { name: "Home" }).click();
  await expect(a.getByTestId("activity").first()).not.toContainText("To Bob");
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-contacts").click();
  await a.getByTestId("add-contact").click();
  await a.getByTestId("contact-name").fill("Bob");
  await a.getByTestId("contact-code").fill(bobCode);
  await a.getByTestId("save-contact-name").click();
  await expect(a.getByTestId("contact Bob")).toBeVisible();
  // The line of the payment to the code says whom it was paid to.
  await a.getByRole("button", { name: "Home" }).click();
  await expect(a.getByTestId("activity").first()).toContainText("To Bob");
  // Stats: the payments, and the balance written down by the rounds.
  await a.getByTestId("rail-activity").click();
  await a.getByTestId("stats-open").click();
  await expect(a.getByTestId("stats")).toBeVisible();
  await expect(a.getByTestId("stats-none")).toHaveCount(0);
  await expect(a.getByTestId("stats-chart")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("stats-unprotected")).toBeVisible({ timeout: 2 * MINUTE });
  await a.getByRole("button", { name: "Home" }).click();
});

test("4d. a part of a sat is typed, paid in Licash and received to the millisatoshi", async () => {
  test.setTimeout(6 * MINUTE);
  const shown = async (page: Page) => (await page.getByTestId("balance").textContent()) ?? "";
  // Bob holds the 3,000 sat of flow 4, to the sat.
  await b.getByRole("button", { name: "Home" }).click();
  await expect.poll(() => shown(b), { timeout: MINUTE }).toContain("3,000");

  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("to-send").click();
  await a.getByTestId("pay-to").fill(bobCode);
  await a.getByTestId("continue").click();
  // The point is kept as typed.
  await a.getByTestId("amount").fill("100.5");
  await expect(a.getByTestId("amount")).toHaveValue("100.5");
  await a.getByTestId("review").click();
  await expect(a.getByTestId("send-review")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("review-amount")).toContainText("100.500 sat");
  await a.getByTestId("pay").click();
  await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(a.getByTestId("outcome")).toContainText("Sent");
  await expect(a.getByTestId("outcome")).toContainText("100.5 sat");
  await a.getByTestId("done").click();

  await expect.poll(() => shown(b), { timeout: 3 * MINUTE }).toContain("3,100.5");
  await expect
    .poll(async () => aliceBalance - (await balanceOf(a)), { timeout: MINUTE })
    .toBeGreaterThanOrEqual(100);
  aliceBalance = await balanceOf(a);
});

test("4e. a code's memo and reference are shown, and the reference replaces the note", async () => {
  test.setTimeout(6 * MINUTE);
  const shown = async (page: Page) => (await page.getByTestId("balance").textContent()) ?? "";
  await b.getByRole("button", { name: "Home" }).click();
  const before = await shown(b);

  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("to-send").click();
  const bare = bobCode.replace(/^licash:/i, "");
  await a.getByTestId("pay-to").fill(`licash:${bare}?ref=order-7&memo=Two+coffees`);
  await a.getByTestId("continue").click();
  await a.getByTestId("amount").fill("50");
  await a.getByTestId("review").click();
  await expect(a.getByTestId("send-review")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("memo")).toContainText("Two coffees");
  await expect(a.getByTestId("reference")).toContainText("order-7");
  await expect(a.getByLabel("A note for them (optional)")).toHaveCount(0);
  await a.getByTestId("pay").click();
  await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(a.getByTestId("outcome")).toContainText("Sent");
  await a.getByTestId("done").click();

  await expect.poll(() => shown(b), { timeout: 3 * MINUTE }).not.toBe(before);
  aliceBalance = await balanceOf(a);
});

test("5. a locked wallet opens only with its password", async () => {
  await a.reload();
  await expect(a.getByTestId("unlock")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("password").fill("not the password");
  await a.getByTestId("unlock-button").click();
  await expect(a.getByTestId("problem")).toContainText("wrong password");
  await expect(a.getByTestId("home")).toHaveCount(0);
  await a.getByTestId("password").fill(PASSWORD);
  await a.getByTestId("unlock-button").click();
  await expect(a.getByTestId("home")).toBeVisible({ timeout: MINUTE });
  await expect.poll(() => balanceOf(a)).toBe(aliceBalance);
});

test("5b. the contacts are kept with the wallet", async () => {
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-contacts").click();
  await expect(a.getByTestId("contact Bob")).toBeVisible();
  await a.getByRole("button", { name: "Home" }).click();
  await expect(a.getByTestId("activity").first()).toContainText("To Bob");
});

test("5c. an anonymous identity is paid, and the payment shows in its history", async () => {
  test.setTimeout(6 * MINUTE);
  const before = await balanceOf(b);
  await b.getByTestId("to-receive").click();
  // Which identity is paid is picked on the Licash tab, which says it, as Android's.
  await b.getByTestId("which-code").click();
  await b.getByTestId("new-code").click();
  await b.getByTestId("code-label").fill("Shop");
  await b.getByTestId("create-code").click();
  await expect(b.getByTestId("which-code")).toContainText("Shop", { timeout: MINUTE });
  // Escape closes the sheet once it listens, which a fast press can beat: pressed until it is gone.
  await expect
    .poll(
      async () => {
        if ((await b.locator(".scrim").count()) > 0) await b.keyboard.press("Escape");
        return b.locator(".scrim").count();
      },
      { timeout: MINUTE },
    )
    .toBe(0);
  // Its code is on the Licash tab.
  await expect
    .poll(async () => (await b.getByTestId("address").textContent()) ?? "", { timeout: MINUTE })
    .not.toBe(bobCode);
  const code = (await b.getByTestId("address").textContent()) ?? "";
  expect(code.length).toBeGreaterThan(20);
  await b.getByTestId("back").click();

  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("to-send").click();
  await a.getByTestId("pay-to").fill(code);
  await a.getByTestId("continue").click();
  await a.getByTestId("amount").fill("1000");
  await a.getByTestId("review").click();
  await expect(a.getByTestId("send-review")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("pay").click();
  await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
  await a.getByTestId("done").click();

  // Collected at the code's own wallet, paid on to the wallet's: its balance, less a fee.
  await expect.poll(async () => (await balanceOf(b)) - before, { timeout: 4 * MINUTE }).toBeGreaterThan(900);
  await expect(b.getByTestId("activity").first()).toContainText("Shop", { timeout: MINUTE });
  await b.getByTestId("activity").first().click();
  await expect(b.getByTestId("details")).toBeVisible();
  await expect(b.getByTestId("code")).toBeVisible();
  await b.getByTestId("back").click();
});

test("5d. notes are paid out on Bitcoin through a swap provider, and the payout is done in the history", async () => {
  test.setTimeout(15 * MINUTE);
  const address = newAddress();
  // As the stack's own payout tests: the provider holds coins on Bitcoin to pay out.
  await fundProvider(20_000);
  const send = async () => {
    await a.getByRole("button", { name: "Home" }).click();
    await a.getByTestId("to-send").click();
    await a.getByTestId("pay-to").fill(address);
    await a.getByTestId("continue").click();
    await a.getByTestId("amount").fill("5000");
    await a.getByTestId("continue").click();
    await expect(a.getByTestId("send-review")).toBeVisible({ timeout: 2 * MINUTE });
    await a.getByTestId("pay").click();
  };
  // Its provider's coin is claimed through a chain source: with none, nothing is paid.
  await send();
  await expect(a.getByTestId("ask")).toContainText(/no chain source/i, { timeout: MINUTE });
  const esplora = await serveEsplora();
  try {
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("to-network").click();
    await a.getByTestId("to-bitcoin").click();
    await a.getByTestId("chain").fill(ESPLORA);
    await a.getByTestId("save-chain").click();
    await expect(a.getByTestId("problem")).toHaveCount(0);
    await send();
    await expect(a.getByTestId("send-done")).toBeVisible({ timeout: 2 * MINUTE });
    await a.getByTestId("done").click();
    // The provider's coin confirms, the wallet claims it, the claim confirms: a block at a time.
    await expect
      .poll(async () => (mine(1), receivedBy(address)), { timeout: 10 * MINUTE, intervals: [10_000] })
      .toBe(5_000);
    await a.getByRole("button", { name: "Home" }).click();
    await expect
      .poll(async () => (mine(1), (await a.getByTestId("activity").first().textContent()) ?? ""), { timeout: 5 * MINUTE, intervals: [10_000] })
      .not.toContain("Pending");
    await a.getByTestId("activity").first().click();
    await expect(a.getByTestId("details")).toBeVisible();
    await expect(a.getByTestId("state")).toContainText("Arrived");
    await a.getByTestId("back").click();
  } finally {
    esplora.close();
  }
});

test("5d1. a chain source that redirects is refused and its redirect is not followed", async () => {
  const esplora = await serveEsplora();
  redirectFollowed.hits = 0;
  try {
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("to-network").click();
    await a.getByTestId("to-bitcoin").click();
    await a.getByTestId("chain").fill(`${ESPLORA}/redirected/api`);
    await a.getByTestId("save-chain").click();
    await expect(a.getByTestId("problem")).toBeVisible({ timeout: MINUTE });
    expect(redirectFollowed.hits).toBe(0);
    await a.getByTestId("chain").fill(ESPLORA);
    await a.getByTestId("save-chain").click();
    await expect(a.getByTestId("problem")).toHaveCount(0);
    await a.getByRole("button", { name: "Home" }).click();
  } finally {
    esplora.close();
  }
});

test("5e. the silent payment address is shown under More, and a payment to it is found in a block", async () => {
  test.setTimeout(10 * MINUTE);
  const esplora = await serveEsplora();
  try {
    await a.getByRole("button", { name: "Home" }).click();
    await a.getByTestId("to-receive").click();
    await a.getByTestId("other-ways").click();
    await a.getByTestId("way-silent").click();
    await expect(a.getByTestId("silent")).toContainText(/^tsp1/i, { timeout: MINUTE });
    const silent = ((await a.getByTestId("silent").textContent()) ?? "").trim();
    expect(silent.length).toBeGreaterThan(60);
    // The stack's provider takes donations: its address, kept once shown. A bridge's Lightning Address is not offered on the web.
    await a.getByTestId("other-ways").click();
    await expect(a.getByTestId("way-address")).toHaveCount(0);
    await expect(a.getByTestId("way-address-closed")).toHaveCount(0);
    await a.getByTestId("way-donations").click({ timeout: 2 * MINUTE });
    await expect(a.getByTestId("donation-address")).toBeVisible({ timeout: MINUTE });
    await expect(a.getByTestId("donation-address")).toContainText(/^lnurl1/i);
    await a.getByRole("button", { name: "Home" }).click();
    helper("a_payment_is_made_to_a_web_wallets_silent_address", silent);
    // The scan finds the coin in a block, and Home says it is on Bitcoin.
    await expect
      .poll(async () => (mine(1), (await a.getByTestId("next-step").textContent().catch(() => "")) ?? ""), { timeout: 5 * MINUTE, intervals: [10_000] })
      .toContain("20,000 sat not in Licash yet");
  } finally {
    esplora.close();
  }
});

test("5f. notes at one hub are moved to another through the stack's provider, and both show", async () => {
  test.setTimeout(10 * MINUTE);
  const esplora = await serveEsplora();
  try {
    // Advanced mode, and a second hub with nothing in it.
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("advanced-mode").click();
    await a.getByTestId("to-hubs").click();
    await a.getByTestId("hub-address").fill(HUB2);
    await a.getByTestId("add-address").click();
    await expect(a.getByTestId("hub-address")).toHaveValue("", { timeout: 2 * MINUTE });
    await a.getByRole("button", { name: "Home" }).click();
    await a.getByTestId("to-money").click();
    await expect(a.getByTestId("holding")).toHaveCount(2, { timeout: MINUTE });
    const first = a.getByTestId("holding").filter({ hasText: "38338" });
    await first.click();
    await a.getByTestId("move").click();
    await expect(a.getByTestId("move-go")).toBeEnabled();
    await a.getByTestId("move-amount").fill("9007199254740.993");
    await expect(a.getByTestId("move-go")).toBeDisabled();
    await a.getByTestId("move-amount").fill("2000");
    await a.getByTestId("move-go").click();
    await expect(a.getByTestId("move-offer").first()).toBeVisible({ timeout: 2 * MINUTE });
    await expect(a.getByTestId("move-fee")).toBeVisible();
    await a.getByTestId("move-go").click();
    // Under way, then done: the other hub holds notes.
    await a.getByRole("button", { name: "Home" }).click();
    await a.getByTestId("to-money").click();
    await expect
      .poll(async () => (await a.getByTestId("holding").filter({ hasText: "38339" }).textContent()) ?? "", { timeout: 5 * MINUTE, intervals: [5_000] })
      .toMatch(/[1-9][\d,.]*\s*sat/);
    await expect(a.getByTestId("holding").filter({ hasText: "38338" })).toBeVisible();
    // The move is a line of the history.
    await a.getByRole("button", { name: "Home" }).click();
    await a.getByTestId("activity").first().click();
    await expect(a.getByTestId("details")).toBeVisible();
    await a.getByTestId("back").click();
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("advanced-mode").click();
    await a.getByRole("button", { name: "Home" }).click();
  } finally {
    esplora.close();
  }
});

test("5h. a bridge is chosen by the wallet from the relay, topped up, and paid at its Lightning Address", async () => {
  test.setTimeout(10 * MINUTE);
  // The stack's open bridge at hub 2 (its fee is taken from what is paid: 1,000 and 2,000 less about 11), announced on its relay.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-bridges").click();
  // The wallet chooses the bridge itself. Announced a moment after the stack is up: asked again until one is found.
  await a.getByTestId("adopt-bridge").click();
  await expect(async () => {
    await a.getByTestId("adopt-bridge-confirm").click();
    await expect(a.getByTestId("bridge-balance")).toBeVisible({ timeout: 15_000 });
  }).toPass({ timeout: 3 * MINUTE });
  await expect(a.getByTestId("bridge-balance")).toContainText("0 sat", { timeout: MINUTE });
  // Topped up in notes at its hub, which holds those moved there in 5f.
  await a.getByTestId("bridge-top-up-amount").fill("1000");
  await a.getByTestId("bridge-top-up").click();
  await expect(a.getByTestId("bridge-balance")).toContainText("1,000 sat", { timeout: 3 * MINUTE });
  // Named at once: Receive shows the address, any Lightning wallet pays it.
  await a.getByRole("button", { name: "Home" }).click();
  await a.getByTestId("to-receive").click();
  await a.getByTestId("other-ways").click();
  await a.getByTestId("way-address").click({ timeout: 2 * MINUTE });
  const address = ((await a.getByTestId("lightning-address").textContent()) ?? "").trim();
  expect(address).toMatch(/^[a-z]+-[a-z]+-\d\d@127\.0\.0\.1:\d+$/);
  const request = await addressInvoice(address, 2_000_000);
  expect(await pay(OUTSIDE, request), "the outside node's payment").toBe(true);
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-bridges").click();
  await a.getByTestId("bridge").first().click();
  await expect(a.getByTestId("bridge-balance")).toContainText(/2,9\d\d(\.\d{1,3})? sat/, { timeout: 2 * MINUTE });
  // A zap key: one that is no key refused, then its npub set and shown short.
  await a.getByTestId("bridge-zap-key").click();
  await a.getByTestId("zap-key").fill("npub1nothing");
  await a.getByTestId("save-zap-key").click();
  await expect(a.getByTestId("problem").filter({ hasText: "Couldn't set the zap key" })).toContainText("a Nostr public key", { timeout: MINUTE });
  await a.getByTestId("zap-key").fill(ZAP_NPUB);
  await a.getByTestId("save-zap-key").click();
  await expect(a.getByTestId("bridge-zap-key-value")).toHaveText(ZAP_SHORT, { timeout: MINUTE });
  // An app connected to it is given its URI once.
  await a.getByTestId("connect-app").click();
  await a.getByTestId("app-name").fill("A test app");
  await a.getByTestId("connect").click();
  await expect(a.getByTestId("connection-uri")).toContainText("nostr+walletconnect://", { timeout: MINUTE });
  await a.getByTestId("connected-done").click();
  await a.getByRole("button", { name: "Home" }).click();
});

test("5i. a bridge is forgotten, and added again by its address: its account is as it was", async () => {
  test.setTimeout(5 * MINUTE);
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-bridges").click();
  await a.getByTestId("bridge").first().click();
  await a.getByTestId("remove-bridge").click();
  await a.getByTestId("confirm").click();
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-bridges").click();
  await expect(a.getByTestId("bridge")).toHaveCount(0);
  await a.getByTestId("bridge-url").fill(BRIDGE);
  await a.getByTestId("add-bridge").click();
  await expect(a.getByTestId("bridge-balance")).toContainText(/2,9\d\d(\.\d{1,3})? sat/, { timeout: 2 * MINUTE });
  // Its zap key, kept by the bridge, then cleared.
  await expect(a.getByTestId("bridge-zap-key-value")).toHaveText(ZAP_SHORT, { timeout: MINUTE });
  await a.getByTestId("bridge-zap-key").click();
  await a.getByTestId("clear-zap-key").click();
  await expect(a.getByTestId("bridge-zap-key-value")).toHaveText("None", { timeout: MINUTE });
  await a.getByRole("button", { name: "Home" }).click();
});

test("5g. cold storage is set, withdraws the notes past its threshold, and finds the coin it paid", async () => {
  test.setTimeout(12 * MINUTE);
  const esplora = await serveEsplora();
  try {
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("advanced-mode").click();
    await a.getByTestId("to-cold").click();
    // A key of the test networks: nothing is asked of the chain until it is set.
    await a.getByTestId("cold-key").fill("tpubD6NzVbkrYhZ4XgiXtGrdW5XDAPFCL9h7we1vwNCpn8tGbBcgfVYjXyhWo4E1xkh56hjod1RhGjxbaTLV3X4FyWuejifB9jusQ46QzG87VKp");
    await a.getByTestId("cold-script").selectOption("wpkh");
    await a.getByTestId("cold-threshold").fill("2000");
    await a.getByTestId("cold-keep").fill("500");
    await a.getByTestId("cold-fee").fill("100");
    await a.getByTestId("cold-save").click();
    await expect(a.getByTestId("cold-next")).toBeVisible({ timeout: MINUTE });
    // Withdrawn through the stack's provider: under way, then its coin found in a block.
    await expect
      .poll(
        async () => {
          mine(1);
          await a.getByTestId("cold-run").click();
          await a.waitForTimeout(3_000);
          // The row says its label too: its digits are the count.
          return Number(((await a.getByTestId("cold-coins").textContent()) ?? "").replace(/\D/g, "") || "0");
        },
        { timeout: 8 * MINUTE, intervals: [10_000] },
      )
      .toBeGreaterThan(0);
    await expect(a.getByTestId("cold-balance")).toContainText(/[1-9][\d,]* sat/);
    await a.getByTestId("cold-clear").click();
    await a.getByRole("button", { name: "Settings" }).click();
    await a.getByTestId("advanced-mode").click();
    await a.getByRole("button", { name: "Home" }).click();
  } finally {
    esplora.close();
  }
});

test("5j. the recovery device page shows a pairing code, exports a hub's notes to a device, and unfreezes them", async () => {
  test.setTimeout(8 * MINUTE);
  // Bob holds the notes Alice paid him at hub 1 (flow 4) and what the identity paid (5c).
  await b.getByRole("button", { name: "Home" }).click();
  const held = await balanceOf(b);
  expect(held).toBeGreaterThan(0);
  await b.getByRole("button", { name: "Settings" }).click();
  // Not an advanced page, and no vault is needed.
  await b.getByTestId("to-recovery").click();
  const pairing = b.getByTestId("pairing-code");
  await expect(pairing).toContainText(/licash-pairing:[0-9a-f]{128}/, { timeout: MINUTE });
  const first = (await pairing.textContent()) ?? "";
  await b.getByTestId("new-pairing").click();
  await expect.poll(async () => (await pairing.textContent()) ?? "", { timeout: MINUTE }).not.toBe(first);
  // No vault, no recoveries list, and no problem about it.
  await expect(b.getByTestId("recovery")).toHaveCount(0);
  await expect(b.getByTestId("problem")).toHaveCount(0);
  await expect(b.getByTestId("frozen-hub")).toHaveCount(0);

  // A recovery device of its owner's, with its own pairing code.
  const dir = mkdtempSync(join(tmpdir(), "licash-device-"));
  const device = startDevice(dir);
  device.catch(() => {});
  let code = "";
  await expect
    .poll(() => { try { return (code = readFileSync(join(dir, "pairing"), "utf8").trim()); } catch { return ""; } }, { timeout: 5 * MINUTE, intervals: [2_000] })
    .toMatch(/^licash-pairing:/);

  // What freezing means is said before it is done.
  await b.getByTestId("export-hub-entry").click();
  await expect(b.getByText("pays nothing there meanwhile")).toBeVisible();
  await b.getByTestId("export-code").fill("not a code");
  await b.getByTestId("export-confirm").click();
  await expect(b.getByTestId("problem")).toContainText(/pairing code/i);
  await expect(b.getByTestId("save-export")).toHaveCount(0);
  await b.getByTestId("export-code").fill(code);
  await b.getByTestId("export-confirm").click();
  const saved = b.waitForEvent("download", { timeout: MINUTE });
  await b.getByTestId("save-export").click({ timeout: 2 * MINUTE });
  await (await saved).saveAs(join(dir, "export"));
  await b.getByTestId("export-done").click();
  // The device imported all of it: Bob's notes, at their worth.
  await device;
  const imported = JSON.parse(readFileSync(join(dir, "imported"), "utf8")) as { added: number; msat: number };
  expect(imported.added).toBeGreaterThan(0);
  // In whole sats, as balanceOf reads Home's.
  expect(Math.round(imported.msat / 1000)).toBe(held);

  // Frozen here: listed, and offered no more to export.
  await expect(b.getByTestId("frozen-hub")).toHaveCount(1, { timeout: MINUTE });
  await expect(b.getByTestId("export-hub-entry")).toHaveCount(0);

  // Unfrozen once the device discarded them: asked to be sure, then offered again.
  await b.getByTestId("unfreeze").click();
  await expect(b.getByTestId("unfreeze-confirm")).toBeDisabled();
  await b.getByTestId("unfreeze-sure").click();
  await b.getByTestId("unfreeze-confirm").click();
  await expect(b.getByTestId("frozen-hub")).toHaveCount(0, { timeout: MINUTE });
  await expect(b.getByTestId("export-hub-entry")).toHaveCount(1);
  await b.getByTestId("back").click();
  await b.getByRole("button", { name: "Home" }).click();
  await expect.poll(() => balanceOf(b), { timeout: MINUTE }).toBe(held);
});

test("6. a wallet open in a tab is not opened in another", async () => {
  const second = await alice.newPage();
  await second.goto("/");
  await expect(second.getByRole("heading", { name: "Licash is open in another tab" })).toBeVisible();
  await second.close();
  await expect(a.getByTestId("home")).toBeVisible();
});

test("7. no page broke its content security policy", async () => {
  expect(problems).toEqual([]);
});

test("8. hubs are found announced on Nostr", async () => {
  test.setTimeout(6 * MINUTE);
  // A deploy that names no hub, only a relay to look on.
  const carol = await browser.newContext();
  await watch(carol, "carol");
  await carol.route("**/config.json", (route) =>
    route.fulfill({ json: { network: "regtest", hubs: [], providers: [], relays: [RELAY] } }),
  );
  const c = await carol.newPage();
  await createWallet(c);
  await c.getByTestId("find-hubs").click();
  await expect(c.getByText("hub1")).toBeVisible({ timeout: MINUTE });
  await expect(c.getByText("hub2")).toBeVisible();
  // One found is added by a tap, and the wallet opens on Home with it.
  await c.getByTestId("add-found").filter({ hasText: "hub1" }).click();
  await expect(c.getByTestId("hub-added")).toHaveCount(1, { timeout: MINUTE });
  await c.getByTestId("hubs-done").click();
  await expect(c.getByTestId("home")).toBeVisible();
  await c.getByTestId("home").evaluate((target) => {
    for (const [type, clientY] of [["touchstart", 550], ["touchend", 100]] as const) {
      const finger = new Touch({ identifier: 1, target, clientX: 140, clientY });
      target.dispatchEvent(new TouchEvent(type, { changedTouches: [finger], touches: type === "touchstart" ? [finger] : [], bubbles: true }));
    }
  });
  await expect(c.getByTestId("home")).toBeVisible();

  // Settings, Hubs: finding again returns the other one, not the one added.
  await c.getByRole("button", { name: "Settings" }).click();
  await c.getByTestId("to-hubs").click();
  await expect(c.getByTestId("hub")).toHaveCount(1);
  await c.getByTestId("find-hubs").click();
  await expect(c.getByTestId("add-found")).toHaveCount(1, { timeout: MINUTE });
  await expect(c.getByTestId("add-found")).toContainText("hub2");
  await expect(c.getByTestId("add-found").filter({ hasText: "hub1" })).toHaveCount(0);
  // Named as it announced itself, as Android's list does.
  await expect(c.getByTestId("hub")).toContainText("hub1");

  // The last hub is removed, empty: back on the list, which has none.
  await c.getByTestId("hub").click();
  await c.getByTestId("remove-hub").click();
  await c.getByTestId("remove-confirm").click();
  await expect(c.getByText("No hubs yet")).toBeVisible({ timeout: MINUTE });
  await expect(c.getByTestId("hub")).toHaveCount(0);
  await expect(c.getByTestId("problem")).toHaveCount(0);

  // With no hub there is no Licash address to share: Receive offers to add one.
  await c.getByRole("button", { name: "Home" }).click();
  await c.getByTestId("to-receive").click();
  await expect(c.getByTestId("no-hub")).toBeVisible({ timeout: MINUTE });
  await expect(c.getByTestId("address")).toHaveCount(0);
  await expect(c.getByTestId("copy")).toHaveCount(0);

  // Add a hub from there, by Settings' Hubs: back on Receive, the address is made.
  await c.getByTestId("add-hub").click();
  await c.getByTestId("find-hubs").click();
  await c.getByTestId("add-found").filter({ hasText: "hub1" }).click();
  await c.getByTestId("add-hub").click();
  await expect(c.getByTestId("joined")).toBeVisible({ timeout: MINUTE });
  await expect(c.getByTestId("hub")).toHaveCount(1);
  await c.getByTestId("back").click();
  await expect(c.getByTestId("address")).toBeAttached({ timeout: 2 * MINUTE });
  await expect(c.getByTestId("no-hub")).toHaveCount(0);
  await carol.close();
});

test("8b. the page says it is opening while the wallet's code is still loading", async () => {
  const erin = await browser.newContext();
  await watch(erin, "erin");
  let delayed = false;
  await erin.route("**/app.js", async (route) => {
    delayed = true;
    await new Promise((resolve) => setTimeout(resolve, 4_000));
    await route.continue();
  });
  const e = await erin.newPage();
  await e.goto("/", { waitUntil: "commit" });
  const opening = e.getByRole("status").filter({ hasText: "Opening Licash" });
  await expect(opening).toBeVisible();
  // Then the wallet's own first page replaces it.
  await expect(e.getByTestId("tour-skip")).toBeVisible({ timeout: MINUTE });
  await expect(opening).toHaveCount(0);
  expect(delayed).toBe(true);
  await erin.close();
});

test("9. a payment mailed to the wallet's mailbox is collected", async () => {
  test.setTimeout(10 * MINUTE);
  await b.getByTestId("to-receive").click();
  const code = (await b.getByTestId("address").textContent()) ?? "";
  await b.getByTestId("back").click();
  await expect.poll(() => balanceOf(b)).toBeGreaterThan(0);
  const before = await balanceOf(b);
  // A payer whose hub does not keep the payment, as the stack's helper is,
  // mails it: 1,500 sat to the wallet's mailbox on the relay.
  helper("a_payment_is_mailed_to_a_web_wallet", code);
  await expect.poll(() => balanceOf(b), { timeout: 3 * MINUTE }).toBe(before + 1_500);
});

test("10. the wallet's code names its mailbox", async () => {
  await b.getByTestId("to-receive").click();
  const code = (await b.getByTestId("address").textContent()) ?? "";
  await b.getByTestId("back").click();
  helper("a_web_wallets_code_names_its_mailbox", code);
});

test("11. a relay not answering is a red dot and a row, not a problem", async () => {
  test.setTimeout(6 * MINUTE);
  // The stack's relay stopped: the hub still names it for mailboxes, and the
  // wallet's sockets to it are refused. Its own unwatched context, for the
  // browser logs each refused socket as a console error.
  const dave = await browser.newContext();
  relay(false);
  try {
    const d = await dave.newPage();
    await createWallet(d);
    await addHub(d);
    await d.getByTestId("connections").first().click();
    const relays = d.getByTestId("link-relays");
    await expect(relays).toContainText("None reached", { timeout: 2 * MINUTE });
    await expect(d.getByTestId("link-hub")).toContainText("Reached");
    await expect(d.getByTestId("connections-dot").first()).toHaveAttribute("data-health", "down");
    // Retry asks again; the answer is the same, and still no problem.
    await d.getByTestId("retry-relays").click();
    await expect(d.getByTestId("refresh")).toHaveText("Refresh", { timeout: MINUTE });
    await expect(relays).toContainText("None reached");
    await expect(d.getByTestId("problem")).toHaveCount(0);
    await d.keyboard.press("Escape");
    await expect(d.getByTestId("problem")).toHaveCount(0);
  } finally {
    relay(true);
    await dave.close();
  }
});

test("12. a wallet is paid on Bitcoin, sees the coin arrive, and moves it into Licash", async () => {
  test.setTimeout(15 * MINUTE);
  const esplora = await serveEsplora();
  const erin = await browser.newContext();
  await watch(erin, "erin");
  try {
    const e = await erin.newPage();
    await makeWallet(e);
    // No Bitcoin source yet: the regtest has no default, and the person names one.
    await e.getByTestId("to-receive").click();
    await e.getByTestId("way-onchain").click();
    await expect(e.getByTestId("problem")).toContainText("no chain source");
    await e.getByTestId("back").click();
    await e.getByRole("button", { name: "Settings" }).click();
    await e.getByTestId("to-network").click();
    await e.getByTestId("to-bitcoin").click();
    await e.getByTestId("chain").fill(ESPLORA);
    await e.getByTestId("save-chain").click();
    await expect(e.getByTestId("problem")).toHaveCount(0);
    // The block server is the deploy's (`--cdn`), shown as the default, as Android's.
    await expect(e.getByTestId("cdn")).toHaveValue("default");
    // Named, but nothing asked it to look: no connection to Bitcoin yet.
    await expect(e.getByTestId("bitcoin-unused")).toBeVisible();
    await e.getByTestId("connections").first().click();
    await expect(e.getByTestId("link-hub")).toBeVisible();
    await expect(e.getByTestId("link-bitcoin")).toHaveCount(0);
    await e.locator(".scrim").click({ position: { x: 4, y: 4 } });
    await e.getByRole("button", { name: "Home" }).click();
    // The Bitcoin code: an address, shown once the wallet looks from the tip.
    await e.getByTestId("to-receive").click();
    await e.getByTestId("way-onchain").click();
    await expect.poll(async () => (await e.getByTestId("address").textContent()) ?? "", { timeout: 2 * MINUTE }).toMatch(/bcrt1p/);
    const code = (await e.getByTestId("address").textContent()) ?? "";
    const address = code.match(/bcrt1p[0-9a-z]+/)![0];
    await e.getByTestId("back").click();
    // Its words were shown before the wallet first looked at Bitcoin: now its birthday is known, Home asks to write it down, once.
    await expect(e.getByTestId("birthday-card")).toContainText(/Block [\d,]+/, { timeout: 2 * MINUTE });
    await e.getByTestId("birthday-noted").click();
    await expect(e.getByTestId("birthday-card")).toHaveCount(0, { timeout: MINUTE });
    sendTo(address, 12_000);
    mine(1);
    // The scan finds it: the coin is in the balance, the Bitcoin row is up to date.
    await expect.poll(() => balanceOf(e), { timeout: 3 * MINUTE }).toBe(12_000);
    // Found by its block's filter, which the block server served: not by reading each block.
    expect(blockDnAsked.status).toBeGreaterThan(0);
    expect(blockDnAsked.singles + blockDnAsked.files).toBeGreaterThan(0);
    // The hashes of the blocks it read came from the server's headers.
    expect(blockDnAsked.ranges).toBeGreaterThan(0);
    await e.getByTestId("connections").first().click();
    await expect(e.getByTestId("link-bitcoin")).toContainText("Up to date");
    await e.locator(".scrim").click({ position: { x: 4, y: 4 } });
    await expect(e.getByRole("dialog")).toHaveCount(0);
    // Moved into Licash through the stack's swap provider, a block at a time.
    // Its button opens the chooser of where and how, else the onchain page lists the coin, whose own sheet does.
    // A value note takes any amount, so a contract can be opened with the coin too: it is added to the balance here.
    await e.getByTestId("next-step-go").click();
    const chooser = e.getByTestId("move-in-anyway");
    await expect(chooser.or(e.getByTestId("coin-row"))).toBeVisible();
    if (!(await chooser.isVisible())) {
      await e.getByTestId("coin-row").click();
      await e.getByTestId("move-in").click();
    }
    // The two ways show once the hub's quote is read, and the contract is the one advised: pick adding.
    await e.getByTestId("move-way-add").click();
    await chooser.click();
    // The move's own page opens, with its steps.
    await expect(e.getByTestId("move-steps")).toBeVisible();
    // Home says nothing is left on Bitcoin once the notes are in: the coin no longer waits there.
    await e.getByRole("button", { name: "Home" }).click();
    await expect
      .poll(async () => (mine(1), await e.getByTestId("next-step").count()), { timeout: 8 * MINUTE, intervals: [10_000] })
      .toBe(0);
    await expect.poll(() => balanceOf(e), { timeout: MINUTE }).toBeGreaterThan(9_000);
    await expect(e.getByTestId("problem")).toHaveCount(0);
  } finally {
    await erin.close();
    esplora.close();
  }
});

test("12b. a coin held onchain is sent whole from Money to an address, and the recipient gets it less the fee", async () => {
  test.setTimeout(15 * MINUTE);
  const esplora = await serveEsplora();
  const frank = await browser.newContext();
  await watch(frank, "frank");
  try {
    const f = await frank.newPage();
    await makeWallet(f);
    await f.getByRole("button", { name: "Settings" }).click();
    await f.getByTestId("to-network").click();
    await f.getByTestId("to-bitcoin").click();
    await f.getByTestId("chain").fill(ESPLORA);
    await f.getByTestId("save-chain").click();
    await expect(f.getByTestId("problem")).toHaveCount(0);
    await f.getByRole("button", { name: "Home" }).click();
    await f.getByTestId("to-receive").click();
    await f.getByTestId("way-onchain").click();
    await expect.poll(async () => (await f.getByTestId("address").textContent()) ?? "", { timeout: 2 * MINUTE }).toMatch(/bcrt1p/);
    const address = ((await f.getByTestId("address").textContent()) ?? "").match(/bcrt1p[0-9a-z]+/)![0];
    await f.getByTestId("back").click();
    sendTo(address, 12_000);
    mine(1);
    await expect.poll(() => balanceOf(f), { timeout: 3 * MINUTE }).toBe(12_000);
    // Home says it is onchain, not in Licash; Money's onchain page lists the coin.
    await expect(f.getByTestId("protection")).toHaveText("Held onchain");
    // (The card's button opens the chooser of where to move the coin, test 12's: the onchain page is Balance's Onchain row.)
    await f.getByTestId("to-money").click();
    await f.getByTestId("onchain").click();
    await expect(f.getByTestId("coin-row")).toHaveCount(1, { timeout: MINUTE });
    await expect(f.getByTestId("coin-row")).toContainText("12,000 sat");
    // Paying an address from Send with nothing in Licash: the coins are offered (beside moving them, or as the way), and lead back here.
    await f.getByRole("button", { name: "Home" }).click();
    await f.getByTestId("to-send").click();
    await f.getByTestId("pay-to").fill(newAddress());
    await f.getByTestId("continue").click();
    await f.getByTestId("all").click();
    const instead = f.getByTestId("see-coins").or(f.getByTestId("confirm"));
    await expect(instead).toBeVisible({ timeout: 2 * MINUTE });
    await instead.click();
    await expect(f.getByTestId("coin-row")).toHaveCount(1, { timeout: MINUTE });
    await f.getByTestId("coin-row").click();
    await f.getByTestId("coin-send").click();
    // The whole coin to one address: reviewed, the fee taken from it, nothing left over.
    const to = newAddress();
    await f.getByTestId("send-coin-address").fill(to);
    await f.getByTestId("send-coin-review").click();
    await expect(f.getByTestId("coin-pays")).toBeVisible({ timeout: MINUTE });
    const pays = Number(((await f.getByTestId("coin-pays").textContent()) ?? "").replace(/[^\d]/g, ""));
    const fee = Number(((await f.getByTestId("coin-fee").textContent()) ?? "").split("sat")[0]!.replace(/[^\d]/g, ""));
    expect(pays + fee).toBe(12_000);
    expect(fee).toBeGreaterThan(0);
    await f.getByTestId("send-coin-confirm").click();
    await expect(f.getByTestId("send-coin-outcome")).toBeVisible({ timeout: MINUTE });
    await expect(f.getByTestId("send-coin-outcome")).toContainText(/Sent|Sending/);
    await f.getByTestId("send-coin-done").click();
    // In a block, the recipient has it less the fee, and the wallet's coin is gone.
    await expect.poll(async () => (mine(1), receivedBy(to)), { timeout: 5 * MINUTE, intervals: [10_000] }).toBe(pays);
    await expect(f.getByTestId("coin-row")).toHaveCount(0, { timeout: 3 * MINUTE });
    // The spend is a line of the history, done once in a block, with where it went and what the miners took.
    await f.getByRole("button", { name: "Home" }).click();
    await expect(f.getByTestId("activity").first()).toContainText("Sent onchain", { timeout: MINUTE });
    await f.getByTestId("activity").first().click();
    await expect(f.getByTestId("details")).toBeVisible();
    await expect(f.getByTestId("to")).toBeVisible();
    await expect(f.getByTestId("fee-network")).toBeVisible();
    await f.getByTestId("back").click();
    await expect(f.getByTestId("problem")).toHaveCount(0);
  } finally {
    await frank.close();
    esplora.close();
  }
});

// An onchain fee spike under a person sending a coin whole: the fee is what the chain source estimates at each review,
// so a spike shows in the quote, an estimate no source sane gives (above 1,000 sat/vB) and a fee that eats the coin are
// refused in words with nothing spent, and once fees fall the same coin is quoted at its old fee and sent. A quote
// reviewed before a spike is sent at its fee, as the sheet showed it.
test("12c. a fee spike raises the quote of a coin sent, absurd or coin-eating fees are refused, and it is sent once fees fall", async () => {
  test.setTimeout(15 * MINUTE);
  const fees = calmFees();
  const esplora = await serveEsplora(fees);
  const gina = await browser.newContext();
  await watch(gina, "gina");
  try {
    const g = await gina.newPage();
    await makeWallet(g);
    await g.getByRole("button", { name: "Settings" }).click();
    await g.getByTestId("to-network").click();
    await g.getByTestId("to-bitcoin").click();
    await g.getByTestId("chain").fill(ESPLORA);
    await g.getByTestId("save-chain").click();
    await expect(g.getByTestId("problem")).toHaveCount(0);
    await g.getByRole("button", { name: "Home" }).click();
    await g.getByTestId("to-receive").click();
    await g.getByTestId("way-onchain").click();
    await expect.poll(async () => (await g.getByTestId("address").textContent()) ?? "", { timeout: 2 * MINUTE }).toMatch(/bcrt1p/);
    const address = ((await g.getByTestId("address").textContent()) ?? "").match(/bcrt1p[0-9a-z]+/)![0];
    await g.getByTestId("back").click();
    sendTo(address, 12_000);
    mine(1);
    await expect.poll(() => balanceOf(g), { timeout: 3 * MINUTE }).toBe(12_000);
    await g.getByTestId("to-money").click();
    await g.getByTestId("onchain").click();
    await expect(g.getByTestId("coin-row")).toHaveCount(1, { timeout: MINUTE });
    await g.getByTestId("coin-row").click();
    await g.getByTestId("coin-send").click();

    const sats = async (tag: string) => Number((((await g.getByTestId(tag).textContent()) ?? "").split("sat")[0] ?? "").replace(/[^\d]/g, ""));
    /** The coin reviewed for a fresh address (a typed one is a new review), at the fees now: the address, and what it said or refused. */
    const review = async () => {
      const to = newAddress();
      const before = fees.asked;
      await g.getByTestId("send-coin-address").fill(to);
      await g.getByTestId("send-coin-review").click();
      await expect(g.getByTestId("coin-pays").or(g.getByTestId("problem"))).toBeVisible({ timeout: MINUTE });
      expect(fees.asked, "the review read the chain source's estimates").toBeGreaterThan(before);
      return to;
    };
    const refused = async () => {
      await expect(g.getByTestId("coin-pays")).toHaveCount(0);
      await expect(g.getByTestId("send-coin-confirm")).toHaveCount(0);
    };

    // Quiet: the fee at 2 sat/vB, all but it paid.
    const quiet = await review();
    await expect(g.getByTestId("problem")).toHaveCount(0);
    const calmFee = await sats("coin-fee");
    const calmPays = await sats("coin-pays");
    expect(calmFee).toBeGreaterThan(0);
    expect(calmPays + calmFee).toBe(12_000);

    // Spiked to 40 sat/vB for six blocks: the same coin pays some twenty times the fee, still all of it accounted for.
    fees.estimates = { "1": 60, "6": 40, "144": 10 };
    const spiked = await review();
    await expect(g.getByTestId("problem")).toHaveCount(0);
    const spikedFee = await sats("coin-fee");
    expect(spikedFee).toBeGreaterThan(15 * calmFee);
    expect(spikedFee).toBeLessThan(25 * calmFee);
    expect((await sats("coin-pays")) + spikedFee).toBe(12_000);

    // A spike no source sane reports: refused in words, no quote, nothing to send.
    fees.estimates = { "1": 5_000, "6": 3_000, "144": 2_000 };
    const absurd = await review();
    await expect(g.getByTestId("problem")).toContainText(/fee estimate of 3,000 sat\/vB looks wrong/i);
    await refused();

    // A fee that takes the whole coin (some 110 vB at 300 sat/vB against 12,000 sat): refused, the coin as it was.
    fees.estimates = { "1": 400, "6": 300, "144": 100 };
    const eaten = await review();
    await expect(g.getByTestId("problem")).toContainText(/too small to send after the fee/i);
    await refused();

    // The source cannot say at all: nothing is quoted at a guess.
    fees.down = true;
    const unknown = await review();
    await expect(g.getByTestId("problem")).toContainText(/fee rate could not be read/i);
    await refused();

    // Fees fall: the same coin is quoted at its old fee again.
    fees.down = false;
    fees.estimates = { "1": 2, "6": 2, "144": 2 };
    const fallen = await review();
    await expect(g.getByTestId("problem")).toHaveCount(0);
    expect(await sats("coin-fee")).toBe(calmFee);
    expect(await sats("coin-pays")).toBe(calmPays);

    // A spike after the review, before Send: it is sent at the fee reviewed.
    fees.estimates = { "1": 600, "6": 400, "144": 200 };
    await g.getByTestId("send-coin-confirm").click();
    await expect(g.getByTestId("send-coin-outcome")).toBeVisible({ timeout: MINUTE });
    await expect(g.getByTestId("send-coin-outcome")).toContainText(/Sent|Sending/);
    await g.getByTestId("send-coin-done").click();
    await expect.poll(async () => (mine(1), receivedBy(fallen)), { timeout: 5 * MINUTE, intervals: [10_000] }).toBe(calmPays);
    // None of the refused or unsent reviews spent anything.
    for (const unspent of [quiet, spiked, absurd, eaten, unknown]) expect(receivedBy(unspent)).toBe(0);
    await expect(g.getByTestId("coin-row")).toHaveCount(0, { timeout: 3 * MINUTE });
    await g.getByRole("button", { name: "Home" }).click();
    await expect(g.getByTestId("activity").first()).toContainText("Sent onchain", { timeout: MINUTE });
    await expect(g.getByTestId("problem")).toHaveCount(0);
  } finally {
    await gina.close();
    esplora.close();
  }
});

test("13. the wallet is saved as an encrypted backup file, erased, and restored from the file and its words", async () => {
  test.setTimeout(6 * MINUTE);
  const before = await balanceOf(a);
  expect(before).toBeGreaterThan(0);

  // Its words, then its encrypted backup, saved as a download.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-backup").click();
  await a.getByTestId("backup-words").click();
  await a.getByTestId("show-words").click();
  await expect(a.getByTestId("words").locator("li")).toHaveCount(12);
  const words = (await a.getByTestId("words").locator("li").allTextContents()).join(" ");
  expect(words.split(" ")).toHaveLength(12);
  await a.getByTestId("words-done").click();
  // The full backup file is offered beside it (test 14 saves it).
  await expect(a.getByTestId("backup-file")).toBeVisible();
  await a.getByTestId("backup-files").click();
  const saved = a.waitForEvent("download");
  await a.getByTestId("backup-save-files").click();
  const download = await saved;
  const file = test.info().outputPath("backup.lcb");
  await download.saveAs(file);
  await expect(a.getByTestId("backup-done")).toBeVisible();
  await a.getByTestId("backup-done").click();

  // Erased from this browser.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-browser").click();
  await a.getByTestId("erase-wallet").click();
  await a.getByTestId("erase-confirm").fill("erase");
  await a.getByTestId("erase").click();
  await expect(a.getByTestId("welcome")).toBeVisible({ timeout: MINUTE });

  // Restored from the file and the words: the notes are back.
  await skipTour(a);
  await a.getByTestId("network-regtest").check();
  await a.getByTestId("to-restore").click();
  await a.getByTestId("restore-folder").click();
  await a.getByTestId("restore-files-pick-input").setInputFiles(file);
  await a.getByTestId("phrase").fill(words);
  await a.getByTestId("find-backup").click();
  await expect(a.getByTestId("restore")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("password").fill(PASSWORD);
  await a.getByTestId("password-repeat").fill(PASSWORD);
  await a.getByTestId("restore").click();
  await a.getByTestId("hubs-done").click({ timeout: 2 * MINUTE });
  await expect(a.getByTestId("home")).toBeVisible({ timeout: MINUTE });
  await expect.poll(() => balanceOf(a), { timeout: MINUTE }).toBe(before);
  // The wallet is a wallet again: locked, and opened by its password.
  await a.reload();
  await expect(a.getByTestId("unlock")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("password").fill(PASSWORD);
  await a.getByTestId("unlock-button").click();
  await expect(a.getByTestId("home")).toBeVisible({ timeout: MINUTE });
  await expect.poll(() => balanceOf(a), { timeout: MINUTE }).toBe(before);
});

test("14. the wallet is saved as the full backup file, erased, and restored from that file alone", async () => {
  test.setTimeout(6 * MINUTE);
  const before = await balanceOf(a);
  expect(before).toBeGreaterThan(0);

  // Not encrypted, as the desktop and Android say before they save it: kept private.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-backup").click();
  await a.getByTestId("backup-file").click();
  await expect(a.getByText(/not encrypted/i)).toBeVisible();
  const saved = a.waitForEvent("download");
  await a.getByTestId("backup-save").click();
  const download = await saved;
  expect(download.suggestedFilename()).toBe("licash-state-regtest.bundle");
  const file = test.info().outputPath("backup.bundle");
  await download.saveAs(file);
  await expect(a.getByTestId("backup-done")).toBeVisible();
  await a.getByTestId("backup-done").click();

  // Erased from this browser.
  await a.getByRole("button", { name: "Settings" }).click();
  await a.getByTestId("to-browser").click();
  await a.getByTestId("erase-wallet").click();
  await a.getByTestId("erase-confirm").fill("erase");
  await a.getByTestId("erase").click();
  await expect(a.getByTestId("welcome")).toBeVisible({ timeout: MINUTE });

  // The file holds the seed: no words asked, only the password this browser keeps it under.
  await skipTour(a);
  await a.getByTestId("network-regtest").check();
  await a.getByTestId("to-restore").click();
  await a.getByTestId("restore-file").click();
  await expect(a.getByTestId("restore-file-password-first")).toBeVisible();
  await a.getByTestId("password").fill(PASSWORD);
  await a.getByTestId("password-repeat").fill(PASSWORD);
  await a.getByTestId("restore-file-pick-input").setInputFiles(file);
  await a.getByTestId("hubs-done").click({ timeout: 2 * MINUTE });
  await expect(a.getByTestId("home")).toBeVisible({ timeout: MINUTE });
  await expect.poll(() => balanceOf(a), { timeout: MINUTE }).toBe(before);
  // A wallet again: locked, and opened by its password.
  await a.reload();
  await expect(a.getByTestId("unlock")).toBeVisible({ timeout: MINUTE });
  await a.getByTestId("password").fill(PASSWORD);
  await a.getByTestId("unlock-button").click();
  await expect(a.getByTestId("home")).toBeVisible({ timeout: MINUTE });
  await expect.poll(() => balanceOf(a), { timeout: MINUTE }).toBe(before);
});

test("15. an onion service the page cannot reach is asked once, and the wallet goes on without it", async () => {
  test.setTimeout(4 * MINUTE);
  // A page that is not an onion service's: the browser fails any request to one.
  const onion = "http://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuvwx.onion";
  const context = await browser.newContext();
  const asked: string[] = [];
  context.on("request", (request) => {
    if (new URL(request.url()).hostname.endsWith(".onion")) asked.push(request.url());
  });
  try {
    const page = await context.newPage();
    await createWallet(page);
    await page.getByTestId("hub-url").fill(onion);
    await page.getByTestId("add-hub-button").click();
    await expect(page.getByTestId("problem")).toBeVisible({ timeout: 2 * MINUTE });
    expect(asked.length, "the first try asks the service").toBeGreaterThan(0);
    const first = asked.length;
    // Again: the page knows it is not reachable, and says so without asking.
    await page.getByTestId("add-hub-button").click();
    await expect(page.getByTestId("problem")).toContainText("Couldn't reach the hub", { timeout: MINUTE });
    // The page says both tries alike: the wallet's own words tell the second from the first.
    const again = (await workerCall(page, "add_hub", { url: onion })) as { failed?: { message?: string } };
    expect(again.failed?.message, "the wallet's own words").toMatch(/could not reach/i);
    expect(asked.length, "the second try asks nothing").toBe(first);
    // The hub at the stack's address is added all the same, and goes green.
    await page.getByTestId("hub-url").fill(HUB);
    await page.getByTestId("add-hub-button").click();
    await expect(page.getByTestId("hub-added")).toContainText("127.0.0.1:38338", { timeout: MINUTE });
    await page.getByTestId("hubs-done").click();
    await expect(page.getByTestId("home")).toBeVisible();
    await expect(page.getByTestId("connections-dot")).toHaveAttribute("data-health", "ok", { timeout: 2 * MINUTE });
  } finally {
    await context.close();
  }
});
