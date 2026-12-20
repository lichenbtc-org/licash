// Signed receipts in a browser, against the regtest stack of apps/e2e: two
// wallets on hub 1, the first (the payer) paid over Lightning. Both receipt
// flows, end to end, as a person does them: an invoice the merchant makes in
// Receive's Licash tab (Invoice) and the payer pastes in Send, and a static
// Licash code the payer pastes in Send and pays with Require signed receipt on.
// The merchant accepts the first from Incoming review (after Activity asks the
// hubs), the second from the payment text handed over and pasted in Send. The
// payer's receipt is then verified from its sheet in Activity and from Activity's
// Verify receipt. Two wallets, one story, in order.

import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { OUTSIDE, pay } from "../stack";
import { hubBackupsOff } from "../vault-stack";

const HUB = "http://127.0.0.1:38338";
const PASSWORD = "correct horse battery";
const MINUTE = 60_000;
const FUNDS = 20_000;
const INVOICED = 2_000;
const INVOICE_FOR = "Two coffees, order 7";
const ORDERED = 2_500;
const ORDER_FOR = "Rent, March";
const OFFER = "licash-receipt:";
const PROOF = "licash-proof:";

test.describe.configure({ mode: "serial" });
// A selector the page doesn't have fails in seconds, not after the default two minutes: waits that are long say so.
test.use({ actionTimeout: 15_000 });

let browser: Browser;
let alice: BrowserContext;
let bob: BrowserContext;
/** The payer. */
let a: Page;
/** The merchant. */
let b: Page;
/** The text of the invoice bob made, which alice pays and then tries to pay again. */
let invoiceText = "";
/** The hex of the merchant's key the first receipt names: the second names the same. */
let recipient = "";
/** The lock of the static code's payment, which its receipt names. */
let lockOfStatic = "";
/** What the pages said wrong: CSP violations, console errors, uncaught errors. */
const problems: string[] = [];

async function watch(context: BrowserContext, who: string) {
  await context.addInitScript(() => {
    addEventListener("securitypolicyviolation", (e) =>
      console.error(`CSP violation: ${e.violatedDirective} blocked ${e.blockedURI}`),
    );
  });
  const noted = (what: string) => problems.push(`${who}: ${what}`);
  context.on("page", (page) => {
    page.on("console", (m) => m.type() === "error" && noted(`console: ${m.text()}`));
    page.on("pageerror", (e) => noted(`page error: ${e.message}`));
    page.on("worker", (w) => w.on("console", (m) => m.type() === "error" && noted(`worker console: ${m.text()}`)));
  });
}

const home = (page: Page) => page.getByRole("button", { name: "Home" }).click();

/** The balance on Home, which is the only page that has it: goes there first. */
async function balanceOf(page: Page): Promise<number> {
  await home(page);
  const shown = page.getByTestId("balance");
  await expect(shown).toHaveText(/\d/, { timeout: MINUTE });
  const text = (await shown.textContent()) ?? "";
  return /\d/.test(text) ? Math.round(Number(text.replace(/[^\d.]/g, ""))) : Number.NaN;
}

/** The text of an element that holds a whole text for copying, which the page keeps hidden. */
async function copied(locator: Locator, timeout = 15_000): Promise<string> {
  await expect(locator).toBeAttached({ timeout });
  return ((await locator.textContent()) ?? "").trim();
}

/** What a line of a sheet says: its value, without its label. */
const valueOf = (line: Locator) => line.locator(".value");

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

/** Send's paste step with `text` typed, and Continue. */
async function pasteInSend(page: Page, text: string) {
  await home(page);
  await page.getByTestId("to-send").click();
  await page.getByTestId("pay-to").fill(text);
  await page.getByTestId("continue").click();
}

/** The receipt text of a Copy, as `JSON` of its offer. */
function offerOf(text: string): { url: string; id: string | null; data: string; description: string } {
  expect(text.startsWith(OFFER), text.slice(0, 40)).toBe(true);
  return JSON.parse(text.slice(OFFER.length));
}

/** The offer a signed receipt (licash-proof:<signature>:<licash-receipt:...>) carries. */
function offerInProof(text: string) {
  expect(text.startsWith(PROOF), text.slice(0, 40)).toBe(true);
  const rest = text.slice(PROOF.length);
  const at = rest.indexOf(":");
  expect(rest.slice(0, at)).toMatch(/^[0-9a-f]{128}$/);
  return offerOf(rest.slice(at + 1));
}

/** Activity, with the hubs asked for receipts once more. */
async function refreshReceipts(page: Page) {
  await home(page);
  await page.getByTestId("rail-activity").click();
  await expect(page.getByTestId("activity-page")).toBeVisible();
  const refresh = page.getByTestId("activity-receipt-refresh");
  await expect(refresh).toContainText("Refresh receipts", { timeout: MINUTE });
  await refresh.click();
  await expect(refresh).toContainText("Refresh receipts", { timeout: 2 * MINUTE });
}

/** The payer's Activity row of a receipt for `amount`, once its line says `note`. */
async function receiptRow(page: Page, amount: string, note: RegExp): Promise<Locator> {
  const row = () => page.getByTestId("activity").filter({ has: page.getByTestId("row-receipt") }).filter({ hasText: amount });
  await expect(async () => {
    await refreshReceipts(page);
    await expect(row().first().getByTestId("row-receipt")).toHaveText(note, { timeout: 5_000 });
  }).toPass({ timeout: MINUTE, intervals: [3_000] });
  return row().first();
}

/** What a receipt proof says, once opened: its figures, its attribution, its recipient. Returns the proof's id and recipient. */
async function expectProof(page: Page, said: { amount: string; description: string; attribution: "invoice" | "offer" }) {
  const proof = page.getByTestId("receipt-proof");
  await expect(proof).toBeVisible({ timeout: MINUTE });
  await expect(valueOf(proof.getByTestId("proof-amount"))).toHaveText(said.amount);
  await expect(valueOf(proof.getByTestId("proof-description"))).toHaveText(said.description);
  await expect(proof.getByTestId(`attribution-${said.attribution}`)).toBeVisible();
  const id = await copied(proof.getByTestId("proof-id"));
  const who = await copied(proof.getByTestId("proof-recipient"));
  expect(who).toMatch(/^[0-9a-f]+$/);
  return { id, who };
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

test("1. two wallets are made on hub 1, the payer paid over Lightning", async () => {
  test.setTimeout(8 * MINUTE);
  await makeWallet(a);
  await makeWallet(b);
  await expect.poll(() => balanceOf(b)).toBe(0);
  await expect(async () => {
    await home(a).catch(() => {});
    await a.getByTestId("to-receive").click();
    await a.getByTestId("way-lightning").click({ timeout: 10_000 });
    await a.getByTestId("amount").waitFor({ timeout: 20_000 });
  }).toPass({ timeout: 3 * MINUTE });
  await a.getByTestId("amount").fill(String(FUNDS));
  await a.getByTestId("done").click();
  const request = await copied(a.getByTestId("invoice-text"));
  expect(request).toMatch(/^lnbcrt/);
  const paying = pay(OUTSIDE, request);
  await expect(a.getByTestId("outcome")).toContainText("Received", { timeout: 4 * MINUTE });
  expect(await paying, "the outside node's payment").toBe(true);
  await a.getByTestId("back").click();
  await expect.poll(() => balanceOf(a), { timeout: 3 * MINUTE }).toBeGreaterThan(FUNDS - 1_000);
});

test("2. the merchant makes an invoice in Receive's Licash tab", async () => {
  test.setTimeout(3 * MINUTE);
  await home(b);
  await b.getByTestId("to-receive").click();
  await b.getByTestId("way-licash").click();
  await b.getByTestId("receipt-invoice").click();
  await b.getByTestId("invoice-amount").fill(String(INVOICED));
  await b.getByTestId("invoice-description").fill(INVOICE_FOR);
  await b.getByTestId("invoice-make").click({ timeout: MINUTE });
  await expect(b.getByTestId("invoice-made")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(b.getByTestId("attribution-invoice")).toBeVisible();
  invoiceText = await copied(b.getByTestId("invoice-text"));
  // A receipt's text is its prefix and a JSON of an offer, which has the description in it: spaces and all.
  const invoice = offerOf(invoiceText);
  expect(invoice.description).toBe(INVOICE_FOR);
  expect(invoice.id).toBeNull();
  expect(invoice.url).toContain("127.0.0.1:38338");
});

test("3. the payer pastes the invoice in Send and locks the payment, and the merchant accepts it from Incoming review", async () => {
  test.setTimeout(10 * MINUTE);
  await pasteInSend(a, invoiceText);
  const review = a.getByTestId("receipt-review-invoice");
  await expect(review).toBeVisible({ timeout: MINUTE });
  await expect(review.getByTestId("review-amount")).toContainText("2,000.000");
  await expect(review.getByTestId("for")).toHaveText(INVOICE_FOR);
  await expect(review.getByTestId("confirm-hub")).toContainText("127.0.0.1:38338");
  await expect(review.getByTestId("attribution-invoice")).toBeVisible();
  await expect(review.getByTestId("paid-once")).toBeVisible();
  await expect(review.getByTestId("fee")).toBeVisible({ timeout: MINUTE });
  await expect(review.getByTestId("locked")).toBeVisible();
  await expect(review.getByTestId("confirm-expiry")).toBeVisible();
  await review.getByTestId("receipt-confirm").click({ timeout: MINUTE });

  const done = a.getByTestId("receipt-review-done");
  await expect(done).toBeVisible({ timeout: 2 * MINUTE });
  const lock = await copied(done.getByTestId("handover-id"));
  const handed = offerOf(await copied(done.getByTestId("handover-text")));
  expect(handed.id).toBe(lock);
  expect(handed.description).toBe(INVOICE_FOR);
  await done.getByTestId("receipt-done").click();

  // Locked, not paid: the merchant has nothing until they accept.
  expect(await balanceOf(b)).toBe(0);
  await expect(async () => {
    await refreshReceipts(b);
    await home(b);
    await expect(b.getByTestId("incoming-review-line").filter({ hasText: INVOICE_FOR })).toBeVisible({ timeout: 5_000 });
  }).toPass({ timeout: MINUTE, intervals: [3_000] });
  await b.getByTestId("incoming-review-line").filter({ hasText: INVOICE_FOR }).click();
  const offer = b.getByTestId("receipt-offer");
  await expect(offer).toBeVisible({ timeout: MINUTE });
  await expect(valueOf(offer.getByTestId("offer-amount"))).toHaveText("2,000 sat");
  await expect(valueOf(offer.getByTestId("offer-description"))).toHaveText(INVOICE_FOR);
  await expect(valueOf(offer.getByTestId("offer-state"))).toHaveText("Waiting for you to accept");
  await expect(offer.getByTestId("offer-hub")).toContainText("127.0.0.1:38338");
  await expect(offer.getByTestId("attribution-invoice")).toBeVisible();
  await expect(offer.getByTestId("confirm-risk")).toBeVisible();
  await offer.getByTestId("receipt-accept").click({ timeout: MINUTE });
  await b.getByTestId("receipt-accepted-done").click({ timeout: MINUTE });
  await expect
    .poll(() => balanceOf(b), { timeout: 4 * MINUTE, intervals: [5_000] })
    .toBeGreaterThan(INVOICED * 0.9);
});

test("4. the payer's receipt for the invoice is viewed and verified from its Activity row", async () => {
  test.setTimeout(8 * MINUTE);
  const row = await receiptRow(a, "2,000", /^Receipt: Paid$/);
  await row.click();
  const sheet = a.getByTestId("receipt-sheet");
  await expect(sheet).toBeVisible();
  await expect(valueOf(sheet.getByTestId("receipt-amount"))).toHaveText("2,000 sat");
  await expect(valueOf(sheet.getByTestId("receipt-for"))).toHaveText(INVOICE_FOR);
  await expect(valueOf(sheet.getByTestId("receipt-state"))).toHaveText("Paid");
  const receipt = await copied(sheet.getByTestId("receipt-text-out"));
  const signed = offerInProof(receipt);
  expect(signed.description).toBe(INVOICE_FOR);
  expect(signed.id).toMatch(/^[0-9a-f]+$/);
  await sheet.getByTestId("receipt-verify").click();
  const proved = await expectProof(a, { amount: "2,000 sat", description: INVOICE_FOR, attribution: "invoice" });
  recipient = proved.who;
  await a.getByTestId("proof-close").click();
  await a.getByTestId("receipt-close").click();
});

test("5. the same invoice paid a second time by the same wallet is refused", async () => {
  test.setTimeout(3 * MINUTE);
  await pasteInSend(a, invoiceText);
  const review = a.getByTestId("receipt-review-invoice");
  await expect(review).toBeVisible({ timeout: MINUTE });
  const refused = review.getByTestId("problem").filter({ hasText: /already (attempted|paid, or tried to pay)/i });
  // The preview may already say so; else the payment is tried and refused: either way nothing is locked.
  await expect(async () => {
    const confirm = review.getByTestId("receipt-confirm");
    if ((await refused.count()) === 0 && (await confirm.isEnabled())) await confirm.click();
    await expect(refused).toBeVisible({ timeout: 3_000 });
  }).toPass({ timeout: MINUTE });
  await expect(a.getByTestId("receipt-review-done")).toHaveCount(0);
});

test("6. a static code is paid with Require signed receipt on, its payment text handed over and accepted", async () => {
  test.setTimeout(10 * MINUTE);
  await home(b);
  await b.getByTestId("to-receive").click();
  await b.getByTestId("way-licash").click();
  await b.getByTestId("receipt-code").click();
  const code = await copied(b.getByTestId("address"), MINUTE);
  expect(code.length).toBeGreaterThan(20);
  const before = await balanceOf(b);

  await pasteInSend(a, code);
  await a.getByTestId("amount").fill(String(ORDERED));
  await a.getByTestId("review").click();
  const review = a.getByTestId("send-review");
  await expect(review).toBeVisible({ timeout: MINUTE });
  // Off: an ordinary payment, with its note; on: held until they sign.
  const require = review.getByTestId("require-receipt");
  await expect(require).toBeVisible({ timeout: MINUTE });
  await expect(require).not.toBeChecked();
  await expect(review.getByTestId("locked")).toHaveCount(0);
  await require.check();
  await expect(review.getByTestId("attribution-offer")).toBeVisible();
  await expect(review.getByTestId("receipt-confirm")).toBeDisabled();
  await review.getByTestId("receipt-description").fill(ORDER_FOR);
  await expect(valueOf(review.getByTestId("arrives"))).toHaveText("When they sign");
  await expect(review.getByTestId("locked")).toBeVisible({ timeout: MINUTE });
  await expect(review.getByTestId("expires")).toBeVisible();
  await expect(review.getByTestId("confirm-risk")).toBeVisible();
  await review.getByTestId("receipt-confirm").click({ timeout: MINUTE });

  const done = a.getByTestId("send-receipt-done");
  await expect(done).toBeVisible({ timeout: 2 * MINUTE });
  const lock = await copied(done.getByTestId("handover-id"));
  const handed = await copied(done.getByTestId("handover-text"));
  const offer = offerOf(handed);
  expect(offer.id).toBe(lock);
  expect(offer.description).toBe(ORDER_FOR);
  await done.getByTestId("receipt-done").click();

  // Nothing is paid until the merchant, given the text by hand, accepts it.
  expect(await balanceOf(b)).toBe(before);
  await pasteInSend(b, handed);
  const review2 = b.getByTestId("receipt-review-offer");
  await expect(review2).toBeVisible({ timeout: MINUTE });
  await expect(valueOf(review2.getByTestId("offer-amount"))).toHaveText("2,500 sat");
  await expect(valueOf(review2.getByTestId("offer-description"))).toHaveText(ORDER_FOR);
  await expect(valueOf(review2.getByTestId("offer-state"))).toHaveText("Waiting for you to accept");
  await expect(review2.getByTestId("attribution-offer")).toBeVisible();
  await review2.getByTestId("receipt-accept").click({ timeout: MINUTE });
  await b.getByTestId("receipt-accepted-done").click({ timeout: MINUTE });
  await expect
    .poll(() => balanceOf(b), { timeout: 4 * MINUTE, intervals: [5_000] })
    .toBeGreaterThan(before + ORDERED * 0.9);
  lockOfStatic = lock;
});

test("7. the receipt for the static code's payment is verified from Activity's Verify receipt", async () => {
  test.setTimeout(8 * MINUTE);
  const row = await receiptRow(a, "2,500", /^Receipt: Paid$/);
  await row.click();
  const sheet = a.getByTestId("receipt-sheet");
  await expect(sheet).toBeVisible();
  await expect(valueOf(sheet.getByTestId("receipt-for"))).toHaveText(ORDER_FOR);
  const receipt = await copied(sheet.getByTestId("receipt-text-out"));
  const signed = offerInProof(receipt);
  expect(signed.description).toBe(ORDER_FOR);
  expect(signed.id).toBe(lockOfStatic);
  await sheet.getByTestId("receipt-close").click();

  await a.getByTestId("activity-receipt-verify").click();
  await a.getByTestId("verify-text").fill(receipt);
  await a.getByTestId("verify-go").click();
  const proved = await expectProof(a, { amount: "2,500 sat", description: ORDER_FOR, attribution: "offer" });
  expect(proved.id).toBe(lockOfStatic);
  // The same merchant signed both.
  expect(proved.who).toBe(recipient);
  await a.getByTestId("proof-close").click();
});

test("8. no page broke its content security policy", async () => {
  expect(problems).toEqual([]);
});
