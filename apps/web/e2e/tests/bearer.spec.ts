// Bearer notes in a browser, against the regtest stack of apps/e2e: one
// wallet makes a note (money as text anyone who has it can take), a second
// (empty) takes it from the pasted text, through Receive, the first sees it claimed; a second note is
// taken back from the list; a third is read over (faked) NFC and taken. Two
// wallets, one story, in order.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { OUTSIDE, pay } from "../stack";

const HUB = "http://127.0.0.1:38338";
const PASSWORD = "correct horse battery";
const MINUTE = 60_000;
/** What the first wallet is paid over Lightning, and the notes it makes of it. */
const FUNDS = 20_000;
const FIRST = 5_000;
/** A part of a sat too: a note is made to the millisatoshi. */
const SECOND = 2_999.5;
/** A third note, read over NFC. */
const TAPPED = 3_000;
/** A fourth note, left on a relay under a small code. */
const DROPPED = 2_000;

test.describe.configure({ mode: "serial" });

let alice: BrowserContext;
let bob: BrowserContext;
let a: Page;
let b: Page;
/** The text of the first note, which the second wallet takes. */
let note = "";
/** What taking the first note cost the second wallet, as its preview said (whole sats, rounded up). */
let takeFee = 0;
let aliceFunds = 0;
/** What making the first note was quoted to cost, in sats: what the history says it cost. */
let madeFee = 0;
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

/** The figure a line says ("5,000 sat", "12.5 sat · 0.25%"), 0 for "None". */
function satsIn(text: string | null): number {
  const found = (text ?? "").match(/\d[\d,]*(\.\d+)?/);
  return found ? Number(found[0].replace(/,/g, "")) : 0;
}

async function balanceOf(page: Page): Promise<number> {
  const text = (await page.getByTestId("balance").textContent()) ?? "";
  return /\d/.test(text) ? Math.round(Number(text.replace(/[^\d.]/g, ""))) : Number.NaN;
}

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
  await page.getByTestId("hub-url").fill(HUB);
  await page.getByTestId("add-hub-button").click();
  await expect(page.getByTestId("hub-added")).toContainText("127.0.0.1:38338");
  await page.getByTestId("hubs-done").click();
  await expect(page.getByTestId("home")).toBeVisible();
}

/** Home, then Send's Bearer note mode, then making a note of `sats`: on the page that shows it. Returns the fee its review quoted, in sats. */
async function makeNote(page: Page, sats: number): Promise<number> {
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("to-send").click();
  await page.getByTestId("mode-bearer").click();
  await page.getByTestId("amount").fill(String(sats));
  await page.getByTestId("review").click();
  await expect(page.getByTestId("bearer-review")).toBeVisible({ timeout: MINUTE });
  // What was typed, to its decimals.
  await expect(page.getByTestId("review-amount")).toContainText(`${sats.toLocaleString("en-US", { maximumFractionDigits: 3 })} sat`);
  await expect(page.getByTestId("bearer-warning")).toBeVisible();
  // The fee is exact, not "Up to": the wallet quotes what making charges, and what taking it will cost.
  await expect(page.getByTestId("fee")).toBeVisible({ timeout: MINUTE });
  const fee = (await page.getByTestId("fee").textContent()) ?? "";
  expect(fee).not.toContain("Up to");
  await expect(page.getByTestId("hub")).toContainText("127.0.0.1:38338");
  await expect(page.getByTestId("take-fee")).toBeVisible();
  expect(satsIn(await page.getByTestId("take-fee").textContent())).toBeGreaterThan(0);
  await expect(page.getByTestId("not-takeable")).toHaveCount(0);
  await page.getByTestId("make").click();
  await expect(page.getByTestId("bearer-made")).toBeVisible({ timeout: 3 * MINUTE });
  await expect(page.getByTestId("bearer-note").locator("svg.qr")).toBeVisible();
  return satsIn(fee);
}

/** Home, then Activity's Pending filter: the notes waiting are lines of it. */
async function openPending(page: Page) {
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByTestId("to-activity").first().click();
  await expect(page.getByTestId("activity-page")).toBeVisible();
  await page.getByTestId("filter-pending").click();
}

test.beforeAll(async ({ browser }: { browser: Browser }) => {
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

test("1. two wallets are made, the first paid over Lightning", async () => {
  test.setTimeout(8 * MINUTE);
  await makeWallet(a);
  await makeWallet(b);
  await expect.poll(() => balanceOf(b)).toBe(0);
  // Lightning is open once a provider is found to take it: asked again until it answers.
  await expect(async () => {
    await a.getByRole("button", { name: "Home" }).click({ timeout: 10_000 }).catch(() => {});
    await a.getByTestId("to-receive").click();
    await a.getByTestId("way-lightning").click({ timeout: 10_000 });
    await a.getByTestId("amount").waitFor({ timeout: 20_000 });
  }).toPass({ timeout: 3 * MINUTE });
  await a.getByTestId("amount").fill(String(FUNDS));
  await a.getByTestId("done").click();
  const request = (await a.getByTestId("invoice-text").textContent()) ?? "";
  expect(request).toMatch(/^lnbcrt/);
  const paying = pay(OUTSIDE, request);
  await expect(a.getByTestId("outcome")).toContainText("Received", { timeout: 4 * MINUTE });
  expect(await paying, "the outside node's payment").toBe(true);
  await a.getByTestId("back").click();
  await expect.poll(() => balanceOf(a), { timeout: 3 * MINUTE }).toBeGreaterThan(FUNDS - 1_000);
  aliceFunds = await balanceOf(a);
});

test("2. a bearer note is made from Send's Bearer note mode: its code and its text, animated if long", async () => {
  test.setTimeout(5 * MINUTE);
  madeFee = await makeNote(a, FIRST);
  note = ((await a.getByTestId("bearer-text").textContent()) ?? "").trim();
  expect(note.length).toBeGreaterThan(100);
  expect(note).not.toMatch(/\s/);
  // A note too long for one code is drawn in turns: the drawing changes in a second or two.
  if (await a.getByTestId("bearer-animated").isVisible()) {
    const svg = a.getByTestId("bearer-note").locator("svg.qr path");
    const first = await svg.getAttribute("d");
    await expect.poll(async () => svg.getAttribute("d"), { timeout: 5_000, intervals: [250] }).not.toBe(first);
  }
  console.log(`bearer note of ${FIRST} sat: ${note.length} characters, animated: ${await a.getByTestId("bearer-animated").isVisible()}`);
  await a.getByTestId("done").click();
  // What it holds has left the balance, the fee with it.
  await a.getByRole("button", { name: "Home" }).click();
  await expect.poll(async () => aliceFunds - (await balanceOf(a)), { timeout: MINUTE }).toBeGreaterThanOrEqual(FIRST);
});

test("3. Activity's Pending filter lists the note as waiting, and its line is pending", async () => {
  await openPending(a);
  const row = a.getByTestId("activity").filter({ hasText: "Bearer note" });
  await expect(row).toHaveCount(1);
  await expect(row.first()).toContainText("Waiting");
  await expect(row.first()).toContainText(String(FIRST).replace(/(\d)(\d{3})$/, "$1,$2"));
  await a.getByRole("button", { name: "Home" }).click();
  await expect(a.getByTestId("activity").first()).toContainText("Waiting");
  // Its details say the fee quoted at the review, exactly.
  await a.getByTestId("activity").first().click();
  await expect(a.getByTestId("fee")).toBeVisible();
  expect(satsIn(await a.getByTestId("fee").textContent())).toBe(madeFee);
});

test("4. the second wallet pastes the text, is shown the note and its fee, and takes it", async () => {
  test.setTimeout(5 * MINUTE);
  const before = await balanceOf(b);
  // The wallet holds nothing: Home's grayed Send leads to the funding guide (home.tsx `canSend`), so Receive's "Take a bearer note" opens Send's paste step.
  await b.getByRole("button", { name: "Home" }).click();
  await b.getByTestId("to-receive").click();
  await b.getByTestId("other-ways").click();
  await b.getByTestId("take-bearer").click();
  await b.getByTestId("pay-to").fill(note);
  await b.getByTestId("continue").click();
  await expect(b.getByTestId("send-bearer")).toBeVisible({ timeout: MINUTE });
  await expect(b.getByTestId("bearer-take-warning")).toBeVisible();
  // The note as it is: its face value, never less the fee, which is a line of its own and on the button.
  const headline = satsIn(await b.getByTestId("review-amount").textContent());
  expect(headline).toBe(FIRST);
  await expect(b.getByTestId("fee")).toBeVisible();
  takeFee = satsIn(await b.getByTestId("fee").textContent());
  expect(takeFee).toBeGreaterThan(0);
  expect(takeFee).toBeLessThan(FIRST);
  await expect(b.getByTestId("take")).toHaveText(`Take, ${takeFee.toLocaleString("en-US")} sat fee`);
  console.log(`bearer take preview: ${headline} sat with a fee of ${takeFee}`);
  await b.getByTestId("take").click();
  await expect(b.getByTestId("send-done")).toBeVisible({ timeout: 3 * MINUTE });
  await expect(b.getByTestId("outcome")).toContainText("Received");
  // The result too says the note's amount, the fee beside it.
  await expect(b.getByTestId("outcome")).toContainText("5,000 sat");
  await expect(b.getByTestId("taken-fee")).toContainText("Fee");
  await b.getByTestId("done").click();
  await b.getByRole("button", { name: "Home" }).click();
  // The balance rose by the amount less the fee (the fee shown is rounded up to a sat).
  await expect
    .poll(async () => (await balanceOf(b)) - before, { timeout: 3 * MINUTE })
    .toBeGreaterThanOrEqual(FIRST - takeFee - 1);
  expect((await balanceOf(b)) - before).toBeLessThanOrEqual(FIRST - takeFee + 1);
  // Its line in the history: the note as it is, and its details the fee.
  const line = b.getByTestId("activity").first();
  await expect(line).toContainText("Bearer note");
  await expect(line).toContainText("+5,000 sat");
  await line.click();
  await expect(b.getByTestId("amount")).toContainText("5,000");
  await expect(b.getByTestId("fee")).toBeVisible();
  expect(satsIn(await b.getByTestId("fee").textContent())).toBe(takeFee);
});

test("5. the first wallet finds its note claimed, and its line is done", async () => {
  test.setTimeout(4 * MINUTE);
  await openPending(a);
  // Opening it asks the hubs: the note is claimed, not waiting.
  await a.getByTestId("activity").filter({ hasText: "Waiting" }).click();
  await expect(a.getByTestId("bearer-gone")).toContainText("Claimed by someone", { timeout: 3 * MINUTE });
  await a.getByTestId("done").click();
  await a.getByRole("button", { name: "Home" }).click();
  const line = a.getByTestId("activity").first();
  await expect(line).toContainText("Bearer note");
  await expect(line).not.toContainText("waiting");
  await expect(line).not.toContainText("Pending");
  aliceFunds = await balanceOf(a);
});

test("6. a second note is taken back from the list, and its money returns less the fees", async () => {
  test.setTimeout(5 * MINUTE);
  await makeNote(a, SECOND);
  await a.getByTestId("done").click();
  await a.getByRole("button", { name: "Home" }).click();
  const made = aliceFunds - SECOND;
  await expect.poll(() => balanceOf(a), { timeout: MINUTE }).toBeLessThanOrEqual(made);
  const held = await balanceOf(a);

  await openPending(a);
  const waiting = a.getByTestId("activity").filter({ hasText: "Waiting" });
  await expect(waiting).toHaveCount(1);
  await waiting.click();
  await a.getByTestId("take-back").click();
  await expect(a.getByTestId("take-back-ask")).toBeVisible();
  await a.getByTestId("take-back-confirm").click();
  await expect(a.getByText("Taken back").first()).toBeVisible({ timeout: 3 * MINUTE });
  await a.getByTestId("done").click();
  await expect(a.getByTestId("activity").filter({ hasText: "Waiting" })).toHaveCount(0);
  await a.getByTestId("filter-all").click();
  // Two lines tell it, as the core writes them: the note's own (Taken back, out) and the money received back by taking it (memo "Bearer note, taken back", in).
  const told = a.getByTestId("activity").filter({ hasText: "Bearer note" }).filter({ hasText: "taken back" });
  await expect(told).toHaveCount(2);
  await expect(told.filter({ hasText: "Received" })).toHaveCount(1);
  await expect(told.filter({ hasNotText: "Received" })).toContainText("−");

  // The money is back, the fees of making and taking back the only loss.
  await a.getByRole("button", { name: "Home" }).click();
  await expect.poll(() => balanceOf(a), { timeout: 3 * MINUTE }).toBeGreaterThan(held + SECOND - 300);
  const lost = aliceFunds - (await balanceOf(a));
  console.log(`bearer note made and taken back: ${lost} sat lost to fees of ${SECOND}`);
  expect(lost).toBeGreaterThanOrEqual(0);
  expect(lost).toBeLessThan(300);
});

test("7. a note held against the second phone is read over NFC and taken", async () => {
  test.setTimeout(6 * MINUTE);
  await makeNote(a, TAPPED);
  const tapped = ((await a.getByTestId("bearer-text").textContent()) ?? "").trim();
  expect(tapped).not.toBe(note);
  await a.getByTestId("done").click();

  const openScanner = async () => {
    await b.getByRole("button", { name: "Home" }).click();
    await b.getByTestId("to-send").click();
    await b.getByTestId("scan").click();
    await expect(b.getByTestId("scan-image")).toBeVisible();
  };
  // Without Web NFC (everywhere but Chrome on Android) there is no button.
  await openScanner();
  await expect(b.getByTestId("scan-nfc")).toHaveCount(0);
  await b.keyboard.press("Escape");
  await expect(b.getByTestId("scan-image")).toHaveCount(0);

  // A reader that, once asked to scan, is held against a phone presenting the note as one URI record.
  await b.evaluate((text) => {
    (window as any).NDEFReader = class {
      onreading: ((e: unknown) => void) | null = null;
      async scan() {
        setTimeout(() => {
          const data = new DataView(new TextEncoder().encode(text).buffer);
          this.onreading?.({ message: { records: [{ recordType: "url", data }] } });
        }, 300);
      }
    };
  }, tapped);
  await b.getByTestId("scan").click();
  await expect(b.getByTestId("scan-nfc")).toBeVisible();
  await b.getByTestId("scan-nfc").click();
  // As a code read: the sheet closes and the note is shown, to take.
  await expect(b.getByTestId("send-bearer")).toBeVisible({ timeout: MINUTE });
  await expect(b.getByTestId("bearer-take-warning")).toBeVisible();
  expect(satsIn(await b.getByTestId("review-amount").textContent())).toBe(TAPPED);
  await b.getByTestId("take").click();
  await expect(b.getByTestId("send-done")).toBeVisible({ timeout: 3 * MINUTE });
  await expect(b.getByTestId("outcome")).toContainText("Received");
  await expect(b.getByTestId("outcome")).toContainText("3,000 sat");
  await b.getByTestId("done").click();
});

test("8. no page broke its content security policy", async () => {
  expect(problems).toEqual([]);
});

test("9. a note is left on a relay under a small static code, which the second wallet pastes, fetches and takes", async () => {
  test.setTimeout(8 * MINUTE);
  await makeNote(a, DROPPED);
  await a.getByTestId("bearer-drop").click();
  await expect(a.getByTestId("bearer-drop-note")).toBeVisible({ timeout: MINUTE });
  await expect(a.getByTestId("bearer-drop-error")).toHaveCount(0);
  await expect(a.getByTestId("bearer-drop-code").locator("svg.qr")).toBeVisible();
  const code = ((await a.getByTestId("bearer-drop-text").textContent()) ?? "").trim();
  expect(code).not.toMatch(/\s/);
  expect(code.length).toBeGreaterThan(20);
  expect(code.length).toBeLessThan(150);
  await expect(a.getByTestId("bearer-drop-relays")).toBeVisible();
  await expect(a.getByTestId("bearer-drop-expiry")).toBeVisible();
  await expect(a.getByTestId("bearer-drop-warning")).toBeVisible();
  // A code that does not change: the drawing is the same a moment later.
  const drawing = a.getByTestId("bearer-drop-code").locator("svg.qr path");
  const first = await drawing.getAttribute("d");
  await a.waitForTimeout(2_000);
  expect(await drawing.getAttribute("d")).toBe(first);
  // The note itself is still there, to hand over as before.
  await a.getByTestId("bearer-drop-back").click();
  await expect(a.getByTestId("bearer-note").locator("svg.qr")).toBeVisible();
  const text = ((await a.getByTestId("bearer-text").textContent()) ?? "").trim();
  expect(text.length).toBeGreaterThan(code.length * 3);
  console.log(`bearer note of ${DROPPED} sat: a code of ${code.length} characters for a note of ${text.length}`);
  await a.getByTestId("done").click();

  const before = await balanceOf(b);
  await b.getByRole("button", { name: "Home" }).click();
  await b.getByTestId("to-send").click();
  await b.getByTestId("pay-to").fill(code);
  await b.getByTestId("continue").click();
  await expect(b.getByTestId("send-bearer-drop")).toBeVisible({ timeout: MINUTE });
  await b.getByTestId("bearer-drop-fetch").click();
  await expect(b.getByTestId("send-bearer")).toBeVisible({ timeout: MINUTE });
  await expect(b.getByTestId("bearer-take-warning")).toBeVisible();
  expect(satsIn(await b.getByTestId("review-amount").textContent())).toBe(DROPPED);
  await b.getByTestId("take").click();
  await expect(b.getByTestId("send-done")).toBeVisible({ timeout: 3 * MINUTE });
  await expect(b.getByTestId("outcome")).toContainText("Received");
  await expect(b.getByTestId("outcome")).toContainText("2,000 sat");
  await b.getByTestId("done").click();
  await b.getByRole("button", { name: "Home" }).click();
  await expect.poll(async () => (await balanceOf(b)) - before, { timeout: 3 * MINUTE }).toBeGreaterThan(DROPPED - 300);

  // The first wallet finds the note claimed.
  await openPending(a);
  await a.getByTestId("activity").filter({ hasText: "Waiting" }).click();
  await expect(a.getByTestId("bearer-gone")).toContainText("Claimed by someone", { timeout: 3 * MINUTE });
  await a.getByTestId("done").click();
});
