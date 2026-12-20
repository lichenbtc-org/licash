import { describe, expect, test } from "bun:test";
import type { Core } from "../src/core";
import { Qr } from "../src/parts";
import { exportReceipts, invoicesShown, lineActivity, mergeReceipts, receiptNote, receiptTitle } from "../src/receipt-merge";
import {
  ALREADY_TRIED,
  CHECKING_HUBS,
  NEEDS_AMOUNT,
  NO_RECEIPT_REFERENCE,
  NO_RECEIPT_SWAP,
  NO_SIGNATURE_HUB,
  PAID_ONCE_SAYS,
  REVIEW_WAITING,
  SYNC_EVERY_MS,
  acceptable,
  isReceiptText,
  limitsOf,
  needsInspect,
  payFailureWords,
  previewOf,
  qrTextOf,
  receipts,
  requireEligibility,
  signedSendRequest,
  stateWords,
  syncDue,
  waitingWords,
  type IssuedInvoice,
  type ReceiptHub,
  type ReceiptLine,
} from "../src/receipts-logic";
import type { Activity } from "../src/types";

const hub: ReceiptHub = { url: "https://hub.example", invoices: true, signatures: true };
const CODE = "licash1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";
const quote = { hub: "https://hub.example/", swap_from: null, reference: undefined as string | undefined };

const core = (answer: (request: Record<string, unknown>) => unknown): Core & { asked: Record<string, unknown>[] } => {
  const asked: Record<string, unknown>[] = [];
  return {
    kind: "desktop",
    caps: {} as Core["caps"],
    asked,
    watch: () => () => {},
    call: (async (method: string, args?: Record<string, unknown>) => {
      expect(method).toBe("receipt_action");
      const request = JSON.parse(args!.request as string) as Record<string, unknown>;
      asked.push(request);
      return JSON.stringify(answer(request));
    }) as Core["call"],
  };
};

const line = (over: Partial<ReceiptLine> = {}): ReceiptLine => ({
  text: "t",
  id: "L1",
  incoming: true,
  amount_msat: 1_000,
  description: "tea",
  expiry: 900,
  state: "pending",
  attribution: "offer",
  url: hub.url,
  fee_msat: 0,
  at: 1_000,
  stale: false,
  delivered: false,
  ...over,
});

const act = (over: Partial<Activity> = {}): Activity => ({ id: "A", kind: "received", state: "done", amount_msat: 1_000, fee_msat: 0, detail: "", at: 500, memo: null, from: null, code: null, ...over });

describe("preview, sync and local of receipt_action", () => {
  test("an invoice is previewed by its text, a static code by its terms, and the answer is checked", async () => {
    const terms = { fee_msat: 3, locked_msat: 1_003, expiry: 77, amount_msat: 1_000, url: hub.url };
    const c = core(() => terms);
    expect(await receipts.preview(c, "licash-receipt:{}")).toEqual(terms);
    expect(await receipts.previewStatic(c, hub.url, CODE, 1_000, "tea")).toEqual(terms);
    expect(c.asked).toEqual([
      { action: "preview", text: "licash-receipt:{}" },
      { action: "preview", url: hub.url, code: CODE, amount_msat: 1_000, description: "tea" },
    ]);
    await expect(receipts.preview(core(() => ({ ...terms, fee_msat: "3" })), "x")).rejects.toMatchObject({ kind: "failed" });
    await expect(receipts.preview(core(() => ({ fee_msat: 3 })), "x")).rejects.toBeDefined();
  });

  test("pay and send carry the terms the preview showed, and without them are as they were", async () => {
    const limits = limitsOf({ fee_msat: 3, locked_msat: 1_003, expiry: 77, amount_msat: 1_000, url: hub.url });
    expect(limits).toEqual({ max_fee_msat: 3, max_locked_msat: 1_003, expiry: 77 });
    const c = core(() => ({ text: "h", id: "L1", expiry: 77, delivered: true }));
    await receipts.pay(c, "inv", limits);
    await receipts.send(c, hub.url, CODE, 1_000, "tea", limits);
    await receipts.pay(c, "inv");
    expect(c.asked).toEqual([
      { action: "pay", text: "inv", max_fee_msat: 3, max_locked_msat: 1_003, expiry: 77 },
      { action: "send", url: hub.url, code: CODE, amount_msat: 1_000, description: "tea", max_fee_msat: 3, max_locked_msat: 1_003, expiry: 77 },
      { action: "pay", text: "inv" },
    ]);
  });

  test("only the app's own sync asks the core to accept what it can: local, list and a plain sync never do", async () => {
    const c = core(() => []);
    await receipts.sync(c, true);
    await receipts.sync(c);
    await receipts.local(c);
    await receipts.list(c);
    expect(c.asked).toEqual([{ action: "sync", accept: true }, { action: "sync" }, { action: "local" }, { action: "list" }]);
    expect(await Bun.file("src/receipt-lines.ts").text()).toContain("receipts.sync(core, true)");
  });

  test("local, sync and list are asked apart and read as the same lines, with their new fields", async () => {
    const c = core(() => [line({ receipt: "licash-proof:x", delivered: true, stale: true, at: null, fee_msat: 5 })]);
    const [local] = await receipts.local(c);
    const [synced] = await receipts.sync(c);
    const [listed] = await receipts.list(c);
    expect(c.asked).toEqual([{ action: "local" }, { action: "sync" }, { action: "list" }]);
    expect(local).toEqual(synced!);
    expect(listed).toEqual(synced!);
    expect(local).toMatchObject({ url: hub.url, fee_msat: 5, at: null, stale: true, delivered: true });
  });

  test("a line missing a new field, or with one of the wrong type, is rejected whole", async () => {
    for (const bad of [{ url: undefined }, { fee_msat: -1 }, { at: "now" }, { stale: "no" }, { delivered: undefined }]) {
      await expect(receipts.sync(core(() => [{ ...line(), ...bad }]))).rejects.toMatchObject({ kind: "failed" });
    }
  });

  test("states of the new kinds are said, and an unknown one as it came", () => {
    for (const state of ["refunding", "unknown", "failed", "duplicate"]) expect(stateWords(state, true)).not.toBe(state);
    expect(stateWords("unknown", true)).toBe("Waiting");
    expect(stateWords("duplicate", false)).toBe("Another payment of this order was accepted");
    expect(stateWords("mystery", false)).toBe("mystery");
  });

  test("an inspected offer says its state and protection, and only a pending one can be accepted", async () => {
    const offer = { kind: "offer", amount_msat: 5, description: "d", expiry: 9, url: hub.url, id: "L1", attribution: "offer", state: "pending", protection: "Only 3 sat of it is protected" };
    const found = await receipts.inspect(core(() => offer), "x");
    expect(found).toMatchObject({ state: "pending", protection: "Only 3 sat of it is protected" });
    expect(acceptable(found as never)).toBe(true);
    for (const state of ["unknown", "paid", "refunded", "expired", "duplicate", "refunding", "failed"]) {
      expect(acceptable((await receipts.inspect(core(() => ({ ...offer, state })), "x")) as never)).toBe(false);
    }
    const bare = await receipts.inspect(core(() => ({ ...offer, state: undefined, protection: undefined })), "x");
    expect(acceptable(bare as never)).toBe(false);
    await expect(receipts.inspect(core(() => ({ ...offer, protection: 3 })), "x")).rejects.toBeDefined();
  });

  test("a state unknown or a stale line is inspected again before any action", () => {
    expect(needsInspect(line({ state: "unknown" }))).toBe(true);
    expect(needsInspect(line({ stale: true }))).toBe(true);
    expect(needsInspect(line())).toBe(false);
    expect(waitingWords({ protection: "Waiting for your wallet to check the chain." })).toBe("Waiting for your wallet to check the chain.");
    expect(waitingWords({ protection: "  " })).toBe(REVIEW_WAITING);
    expect(waitingWords({})).toBe(REVIEW_WAITING);
    expect(REVIEW_WAITING).not.toMatch(/unknown|not known|unavailable/i);
  });
});

describe("what is a receipt text, and when receipts are asked of the hubs", () => {
  test("both prefixes are caught, trimmed, and nothing else", () => {
    expect(isReceiptText(' licash-receipt:{"url":1}')).toBe(true);
    expect(isReceiptText("licash-proof:ab:cd\n")).toBe(true);
    for (const other of ["licash1abc", "lnbc1x", "bc1q", "licash-receipt", ""]) expect(isReceiptText(other)).toBe(false);
  });

  test("a sync is due once, then not for a while, and again when the clock went back", () => {
    expect(syncDue(null, 1)).toBe(true);
    expect(syncDue(1_000, 1_000 + SYNC_EVERY_MS - 1)).toBe(false);
    expect(syncDue(1_000, 1_000 + SYNC_EVERY_MS)).toBe(true);
    expect(syncDue(5_000, 4_000)).toBe(true);
  });
});

describe("Require signed receipt on an ordinary static Licash payment", () => {
  test("eligible with one hub paying, no reference, a hub holding signature locks; else refused with a reason", () => {
    expect(requireEligibility(quote, [hub])).toEqual({ ok: true, value: hub });
    expect(requireEligibility(quote, null)).toEqual({ ok: false, why: CHECKING_HUBS });
    expect(requireEligibility({ ...quote, reference: "inv-7" }, [hub])).toEqual({ ok: false, why: NO_RECEIPT_REFERENCE });
    expect(requireEligibility({ ...quote, swap_from: "https://other" }, [hub])).toEqual({ ok: false, why: NO_RECEIPT_SWAP });
    expect(requireEligibility(quote, [{ ...hub, signatures: false }])).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
    expect(requireEligibility({ ...quote, hub: "https://elsewhere.example" }, [hub])).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
  });

  test("the signed payment is built from the msat the quote names and the signed description, and previewed from itself", () => {
    const built = signedSendRequest(hub, ` ${CODE} `, 2_500, " rent ");
    expect(built).toEqual({ ok: true, value: { action: "send", url: hub.url, code: CODE, amount_msat: 2_500, description: "rent" } });
    if (!built.ok) throw new Error("not built");
    expect(previewOf(built.value)).toEqual({ action: "preview", url: hub.url, code: CODE, amount_msat: 2_500, description: "rent" });
    expect(signedSendRequest(hub, CODE, 0, "rent")).toEqual({ ok: false, why: NEEDS_AMOUNT });
    expect(signedSendRequest(hub, CODE, 1, "  ").ok).toBe(false);
    expect(signedSendRequest({ ...hub, signatures: false }, CODE, 1, "x")).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
  });

  test("the toggle is off by default, replaces the note and share, and never falls back to pay", async () => {
    const hook = await Bun.file("src/receipt-review.tsx").text();
    expect(hook).toContain("useState(false)");
    expect(hook).toContain('testid="require-receipt"');
    expect(hook).toContain("if (!r.offered) return null;");
    expect(hook).toContain("disabled={!r.eligible}");
    expect(hook).toContain("ready: active && request?.ok === true && preview !== null");
    const send = await Bun.file("src/send.tsx").text();
    expect(send).toContain('confirmTestid={signed ? "receipt-confirm" : undefined}');
    expect(send).toContain("disabled={signed && !required.ready}");
    expect(send).toContain("onPay={signed ? payReceipt : pay}");
    const signedBranch = send.slice(send.indexOf("const payReceipt"), send.indexOf("const high = swap"));
    expect(signedBranch).not.toContain('"pay"');
    expect(signedBranch).not.toContain("pay_quote");
    expect(send).toContain("{signed ? null : (");
  });
});

describe("a second payment of an invoice", () => {
  test("a wallet that already tried is told so in place of the core's reason, other failures pass as said", () => {
    expect(payFailureWords("this order was already attempted by this wallet")).toBe(ALREADY_TRIED);
    expect(payFailureWords("Already attempted")).toBe(ALREADY_TRIED);
    expect(payFailureWords("hub unreachable")).toBe("hub unreachable");
    expect(PAID_ONCE_SAYS).toContain("accepts one payment");
    expect(PAID_ONCE_SAYS).toContain("A refund is not guaranteed");
  });
});

describe("receipt lines among the lines of Activity", () => {
  test("without receipts the history is as it came, in its order", () => {
    const history = [act({ id: "1" }), act({ id: "2", kind: "sent" })];
    expect(mergeReceipts(history, []).map((r) => r.activity)).toEqual(history);
    expect(mergeReceipts(history, []).every((r) => r.line === null && !r.own)).toBe(true);
  });

  test("a line and an activity of one id are one row, not a second Received", () => {
    const rows = mergeReceipts([act({ id: "L1" })], [line({ id: "L1", state: "paid" })]);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({ own: false, line: { id: "L1" }, activity: { kind: "received", id: "L1" } });
  });

  test("a line of its own is a row by its time, pending ones first, to accept before the rest", () => {
    const history = [act({ id: "new", at: 900 }), act({ id: "old", at: 100 })];
    const lines = [line({ id: "paid1", state: "paid", at: 500 }), line({ id: "out", incoming: false, at: 50 }), line({ id: "in", at: 10 })];
    const ids = mergeReceipts(history, lines).map((r) => r.activity.id);
    expect(ids).toEqual(["in", "out", "new", "paid1", "old"]);
    const own = mergeReceipts(history, lines).find((r) => r.activity.id === "in")!;
    expect(own.own).toBe(true);
    expect(own.activity).toMatchObject({ kind: "received", state: "pending", memo: "tea" });
  });

  test("a line with no time goes last among the rest, and each state is a stage of a line", () => {
    const ids = mergeReceipts([act({ id: "h" })], [line({ id: "z", state: "paid", at: null })]).map((r) => r.activity.id);
    expect(ids).toEqual(["h", "z"]);
    expect(lineActivity(line({ state: "paid" })).state).toBe("done");
    for (const state of ["pending", "refunding", "unknown"]) expect(lineActivity(line({ state })).state).toBe("pending");
    for (const state of ["refunded", "expired", "failed", "duplicate"]) expect(lineActivity(line({ state })).state).toBe("failed");
    expect(lineActivity(line({ incoming: false })).kind).toBe("sent");
  });

  test("Export receipts saves the signed ones only, and nothing where there are none", () => {
    expect(exportReceipts([line()])).toBeNull();
    const out = exportReceipts([line({ receipt: "licash-proof:a" }), line({ id: "L2" })])!;
    expect(out.count).toBe(1);
    expect(out.name).toBe("licash-receipts.json");
    const saved = JSON.parse(new TextDecoder().decode(Uint8Array.from(atob(out.base64), (c) => c.charCodeAt(0)))) as { receipts: { id: string; receipt: string }[] };
    expect(saved.receipts).toEqual([expect.objectContaining({ id: "L1", receipt: "licash-proof:a" })]);
  });
});

describe("what a row of Activity says of a receipt or an invoice", () => {
  test("a receipt's line is a short state, not a prefixed sentence", () => {
    expect(receiptNote(line(), "in 23 h")).toBe("Accept");
    expect(receiptNote(line({ incoming: false }), "in 23 h")).toBe("Awaiting acceptance");
    expect(receiptNote(line({ state: "paid", receipt: "licash-proof:a" }), "")).toBe("Receipt");
    expect(receiptNote(line({ state: "paid" }), "")).toBe("Paid");
    expect(receiptNote(line({ incoming: false, state: "duplicate" }), "in 23 h")).toBe("Not accepted · refund in 23 h");
    expect(receiptNote(line({ incoming: false, state: "duplicate" }), "Expired")).toBe("Not accepted");
    expect(receiptNote(line({ incoming: true, state: "duplicate" }), "in 23 h")).toBe("Not accepted");
    expect(receiptNote(line({ state: "failed" }), "")).toBe("Failed");
    expect(receiptNote(line({ state: "unknown", stale: true }), "")).toBe("Checking…");
    expect(receiptNote(line({ state: "unknown" }), "")).toBe("Waiting");
    expect(receiptNote(line({ state: "mystery" }), "")).toBe("mystery");
  });

  test("a row is called by what it is for, and by what it is only where nothing is said", () => {
    expect(receiptTitle(line())).toBe("tea");
    expect(receiptTitle(line({ description: "" }))).toBe("Payment offer");
    expect(receiptTitle(line({ description: "", incoming: false }))).toBe("Signed payment");
  });

  test("a row of a receipt not yet paid carries no sign and no color of money moved", async () => {
    const row = await Bun.file("src/activity.tsx").text();
    expect(row).toContain('const unsettled = !!props.receipt && props.receipt.state !== "paid";');
    expect(row).toContain('coming ? "+" : unsettled ? "" : signOf(a.kind, a.state)');
    expect(row).toContain('under || unsettled ? "quiet"');
  });

  test("open invoices are listed, the expired only in All, the paid never", () => {
    const issued = (id: string, state: IssuedInvoice["state"]): IssuedInvoice => ({ id, text: "t", amount_msat: 1_000, description: "", expiry: 9, url: hub.url, state, paid: null, one_time: false });
    const all = [issued("a", "open"), issued("b", "paid"), issued("c", "expired")];
    expect(invoicesShown(all, false).map((i) => i.id)).toEqual(["a", "c"]);
    expect(invoicesShown(all, true).map((i) => i.id)).toEqual(["a"]);
    expect(invoicesShown([], false)).toEqual([]);
  });
});

describe("the screens and their tags", () => {
  const read = (file: string) => Bun.file(`src/${file}`).text();

  test("Receive's Other tab lists Invoice where the wallet has receipts, and the Licash tab is its payment code alone", async () => {
    const receive = await read("receive.tsx");
    expect(receive).toContain("<IncomingReview />");
    expect(receive).toContain("invoice={core.caps.receipts}");
    expect(receive).toContain('<ReceiptInvoice done={() => setWay("licash")} />');
    for (const gone of ["receipt-code", "receipt-invoice", "licash-shows", "extraIdentity"]) expect(receive).not.toContain(gone);
    const more = await read("receive-more.tsx");
    expect(more).toContain('testid="way-invoice"');
    expect(more).toContain("Ask for an amount, get a signed receipt");
    const invoice = await read("receipts.tsx");
    for (const id of ["invoice-make", "invoice-amount", "invoice-description", "invoice-text", "invoice-one-time", "invoice-made", "invoice-done", "invoice-new"]) expect(invoice).toContain(id);
    for (const gone of ["invoice-limit", "invoice-primary", "invoice-main-only", "Up to", "Asking…</p>"]) expect(invoice).not.toContain(gone);
    expect(invoice).toContain("<Copy text={props.text} testid={props.testid}");
    expect(invoice).toContain('label="Create invoice"');
    expect(invoice).toContain("loading={invoicing === null && !hubsFailure}");
  });

  test("Send reads a receipt text by inspect and routes it to a page of its own, never to scanned", async () => {
    const send = await read("send.tsx");
    expect(send).toContain("const receiptText = wallet.caps.receipts && !cashOut && !bearerOnly && isReceiptText(pasted);");
    expect(send.indexOf("if (receiptText) return setStep")).toBeLessThan(send.indexOf('core.call<Scanned>("scanned", { text: pasted })'));
    const review = await read("receipt-review.tsx");
    for (const id of ["receipt-review-proof", "receipt-review-offer", "receipt-review-invoice", "receipt-confirm"]) expect(review).toContain(id);
    expect(review).toContain("CONFIRM_PAYMENT");
    const panel = await read("receipts.tsx");
    for (const id of ["receipt-accept", "receipt-not-now", "receipt-protection", "receipt-unavailable", "receipt-recheck"]) expect(panel).toContain(id);
    expect(panel).toContain('label="Accept"');
  });

  test("Home and Receive list incoming payments, Activity merges, verifies and exports", async () => {
    expect(await read("home.tsx")).toContain("<IncomingReview />");
    const activity = await read("receipt-activity.tsx");
    for (const id of ["incoming-review", "incoming-review-line", "receipt-sheet", "receipt-verify", "activity-receipt-verify", "activity-receipt-export", "receipt-offer-text", "receipt-text-out"]) expect(activity).toContain(id);
    expect(activity).toContain('<Qrs text={l.receipt} testid="receipt-text-out"');
    expect(activity).not.toContain("activity-receipt-refresh");
    for (const label of ["Share payment offer", "View receipt", "Verify receipt", "Export receipts", "Not now"]) expect(activity + (await read("receipts.tsx"))).toContain(label);
    expect(await read("activity.tsx")).toContain("mergeReceipts(");
  });

  test("the live calls sync and read local, and the sync is bounded", async () => {
    const lines = await read("receipt-lines.ts");
    expect(lines).toContain("receipts.sync(core, true)");
    expect(lines).toContain("receipts.local(core)");
    expect(lines).not.toContain("receipts.list(");
    expect(lines).toContain("syncDue(lastSync, now)");
    expect(lines).toContain("}, [core, round]);");
  });
});

describe("the compact receipt texts", () => {
  const compact = (kind: "receipt" | "proof", main = true) => `licash:${main ? "" : "t"}licash${kind}1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9`;

  test("the scheme is optional, a t marks a network that is not main, and case does not matter", () => {
    for (const kind of ["receipt", "proof"] as const) {
      for (const main of [true, false]) {
        const text = compact(kind, main);
        expect(isReceiptText(text)).toBe(true);
        expect(isReceiptText(text.replace("licash:", ""))).toBe(true);
        expect(isReceiptText(text.toUpperCase())).toBe(true);
        expect(isReceiptText(`  ${text.toUpperCase()}\n`)).toBe(true);
        expect(isReceiptText(`LICASH:${text.slice(7)}`)).toBe(true);
      }
    }
  });

  test("other licash texts are not receipts", () => {
    for (const other of ["licash:licash1qabc", "licash:tlicash1qabc", "licash:licashreceipt", "licash:licashproof", "licash:xlicashreceipt1q", "lightning:licashreceipt1q", "licash: licashreceipt1q", "receipt1q"]) {
      expect(isReceiptText(other)).toBe(false);
    }
  });

  test("a legacy text is read as it was, and only with its own prefix in its own case", () => {
    expect(isReceiptText('licash-receipt:{"url":"https://hub"}')).toBe(true);
    expect(isReceiptText("licash-proof:ab:licash-receipt:{}")).toBe(true);
    expect(isReceiptText("LICASH-RECEIPT:{}")).toBe(false);
    expect(isReceiptText("licash-Proof:ab")).toBe(false);
  });

  test("a QR code carries a compact text in capitals and a legacy one as it is", () => {
    const text = compact("receipt");
    expect(qrTextOf(text)).toBe(text.toUpperCase());
    expect(qrTextOf(`  ${text}\n`)).toBe(text.toUpperCase());
    expect(qrTextOf(text.toUpperCase())).toBe(text.toUpperCase());
    expect(qrTextOf(compact("proof", false).replace("licash:", ""))).toBe(compact("proof", false).replace("licash:", "").toUpperCase());
    const legacy = 'licash-receipt:{"url":"https://hub","id":null}';
    expect(qrTextOf(legacy)).toBe(legacy);
    expect(qrTextOf("licash1qabc")).toBe("licash1qabc");
  });

  test("the capitals draw a smaller code than the same text in small letters", () => {
    const text = compact("receipt") + "q".repeat(300);
    const side = (shown: string) => {
      const card = Qr({ text: shown }) as unknown as { props: { children: { props: { viewBox: string } } } };
      return Number(card.props.children.props.viewBox.split(" ")[2]);
    };
    expect(side(qrTextOf(text))).toBeLessThan(side(text));
  });
});
