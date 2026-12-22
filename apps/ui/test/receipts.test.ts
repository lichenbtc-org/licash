import { describe, expect, test } from "bun:test";
import type { Core } from "../src/core";
import {
  ATTRIBUTION,
  DELIVERED_SAYS,
  HANDOVER_SAYS,
  HELD_SAYS,
  PAID_ONCE_SAYS,
  CHECKING_HUBS,
  NEEDS_AMOUNT,
  NO_RECEIPT_REFERENCE,
  NO_RECEIPT_SWAP,
  NEEDS_DESCRIPTION,
  NOT_A_LICASH_CODE,
  NO_INVOICE_HUB,
  NO_SIGNATURE_HUB,
  canAccept,
  expiresWords,
  fitsQr,
  heightAt,
  invoiceRequest,
  knownHeight,
  leftWords,
  notOfferedWords,
  ordered,
  pastedText,
  receipts,
  refundWords,
  receiptsAre,
  sendRequest,
  stateWords,
  untilWords,
  type ReceiptHub,
  type ReceiptLine,
} from "../src/receipts-logic";

const both: ReceiptHub = { url: "https://hub.example", invoices: true, signatures: true };
const plain: ReceiptHub = { url: "https://plain.example", invoices: false, signatures: false };
const CODE = "licash1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";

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
      const out = answer(request);
      return typeof out === "string" ? out : JSON.stringify(out);
    }) as Core["call"],
  };
};

const line = (over: Partial<ReceiptLine> = {}): ReceiptLine => ({
  text: "aa",
  id: "id1",
  incoming: true,
  amount_msat: 1_000,
  description: "tea",
  expiry: 900,
  state: "pending",
  attribution: "offer",
  url: "https://hub.example",
  fee_msat: 0,
  at: 1_700_000_000,
  stale: false,
  delivered: false,
  ...over,
});

describe("the calls of receipt_action", () => {
  test("each is one JSON request with its action, answered as JSON", async () => {
    const c = core((r) => {
      switch (r.action) {
        case "hubs":
          return [both];
        case "invoice":
          return { text: "inv", expiry: 10 };
        case "inspect":
          return { amount_msat: 5_000, description: "tea", expiry: 10, kind: "invoice", url: both.url, id: null, attribution: "invoice" };
        case "pay":
        case "send":
          return { text: "handover", id: "L1", expiry: 12, delivered: r.action === "pay" };
        case "accept":
          return { id: "L1" };
        default:
          return [line({ receipt: "sig" })];
      }
    });
    expect(await receipts.hubs(c)).toEqual([both]);
    expect(await receipts.invoice(c, both.url, 5_000, "tea")).toEqual({ text: "inv", expiry: 10 });
    expect(await receipts.inspect(c, "inv")).toMatchObject({ kind: "invoice", id: null, attribution: "invoice" });
    expect(await receipts.pay(c, "inv")).toEqual({ text: "handover", id: "L1", expiry: 12, delivered: true });
    expect(await receipts.send(c, both.url, CODE, 5_000, "tea")).toEqual({ text: "handover", id: "L1", expiry: 12, delivered: false });
    expect(await receipts.accept(c, "handover")).toEqual({ id: "L1" });
    expect((await receipts.list(c))[0]!.receipt).toBe("sig");
    expect(c.asked).toEqual([
      { action: "hubs" },
      { action: "invoice", url: both.url, amount_msat: 5_000, description: "tea" },
      { action: "inspect", text: "inv" },
      { action: "pay", text: "inv" },
      { action: "send", url: both.url, code: CODE, amount_msat: 5_000, description: "tea" },
      { action: "accept", text: "handover" },
      { action: "list" },
    ]);
  });

  test("an answer of the wrong shape rejects, never read half", async () => {
    const bad = (answer: unknown) => core(() => answer);
    await expect(receipts.hubs(bad({ url: "x" }))).rejects.toMatchObject({ kind: "failed" });
    await expect(receipts.hubs(bad([{ url: "x", invoices: "yes", signatures: true }]))).rejects.toBeDefined();
    const seen = { amount_msat: 1, description: "", expiry: 1, url: "u", attribution: "offer" };
    await expect(receipts.inspect(bad({ ...seen, kind: "other" }), "x")).rejects.toBeDefined();
    await expect(receipts.inspect(bad({ ...seen, kind: "offer", attribution: undefined }), "x")).rejects.toBeDefined();
    await expect(receipts.inspect(bad({ ...seen, kind: "proof", id: "L1" }), "x")).rejects.toBeDefined();
    await expect(receipts.pay(bad({ text: "", id: "1", expiry: 1, delivered: true }), "x")).rejects.toBeDefined();
    await expect(receipts.pay(bad({ text: "t", id: "1", expiry: 1 }), "x")).rejects.toBeDefined();
    await expect(receipts.invoice(bad({ text: "t", expiry: -1 }), "u", 1, "d")).rejects.toBeDefined();
    await expect(receipts.accept(bad({}), "x")).rejects.toBeDefined();
    await expect(receipts.list(bad([{ ...line(), state: 3 }]))).rejects.toBeDefined();
    await expect(receipts.list(bad([{ ...line(), attribution: undefined }]))).rejects.toBeDefined();
    await expect(receipts.hubs(bad("not json"))).rejects.toMatchObject({ message: expect.stringContaining("receipt") });
  });

  test("a failure of the core passes through as it was rejected", async () => {
    const c: Core = { ...core(() => []), call: async () => Promise.reject({ kind: "invalid", message: "expired" }) };
    await expect(receipts.list(c)).rejects.toEqual({ kind: "invalid", message: "expired" });
  });

  test("an invoice asks for an identity of its own only when told to", async () => {
    const c = core(() => ({ text: "inv", expiry: 10 }));
    await receipts.invoice(c, both.url, 5_000, "tea", true);
    expect(c.asked).toEqual([{ action: "invoice", url: both.url, amount_msat: 5_000, description: "tea", one_time: true }]);
    expect(invoiceRequest(both, "5", "tea", true)).toEqual({ ok: true, value: { action: "invoice", url: both.url, amount_msat: 5_000, description: "tea", one_time: true } });
  });

  test("the invoices issued are read as the core lists them, a wrong shape rejected whole", async () => {
    const issued = { id: "i1", text: "licash-receipt:x", amount_msat: 5_000, description: "tea", expiry: 10, url: both.url, state: "open", paid: null, one_time: false };
    const c = core(() => [issued, { ...issued, id: "i2", state: "paid", paid: "L1", one_time: true }]);
    expect(await receipts.invoices(c)).toEqual([issued, { ...issued, id: "i2", state: "paid", paid: "L1", one_time: true }] as never);
    expect(c.asked).toEqual([{ action: "invoices" }]);
    for (const bad of [{ state: "lost" }, { paid: 3 }, { one_time: "no" }, { expiry: -1 }, { text: undefined }]) {
      await expect(receipts.invoices(core(() => [{ ...issued, ...bad }]))).rejects.toMatchObject({ kind: "failed" });
    }
    await expect(receipts.invoices(core(() => ({ ...issued })))).rejects.toBeDefined();
  });

  test("an invoice without text, description or hub, as an older wallet issued it, is listed with the rest", async () => {
    const issued = { id: "i1", text: "licash-receipt:x", amount_msat: 5_000, description: "tea", expiry: 10, url: both.url, state: "open", paid: null, one_time: false };
    const old = { ...issued, id: "i0", text: null, description: null, url: null, state: "expired" };
    const listed = await receipts.invoices(core(() => [issued, old]));
    expect(listed.map((i) => i.id)).toEqual(["i1", "i0"]);
    expect(listed[1]).toMatchObject({ text: null, description: null, url: null, state: "expired" });
    await expect(receipts.invoices(core(() => [{ ...old, id: 7 }]))).rejects.toBeDefined();
    await expect(receipts.invoices(core(() => [{ ...old, text: 5 }]))).rejects.toBeDefined();
  });

  test("an incoming offer is told by what it attributes, an unfilled invoice by a null id", async () => {
    const offer = { amount_msat: 5_000, description: "tea", expiry: 10, kind: "offer", url: both.url, id: "L1", attribution: "invoice" };
    expect(await receipts.inspect(core(() => offer), "x")).toEqual(offer as never);
    expect(await receipts.inspect(core(() => ({ ...offer, id: undefined })), "x")).toMatchObject({ id: null });
  });

  test("a receipt checked on this device is a proof with its recipient, and nothing to pay or accept", async () => {
    const proof = { kind: "proof", url: both.url, description: "tea", amount_msat: 5_000, expiry: 10, id: "L1", attribution: "offer", recipient: "licash1recipientwhole" };
    const c = core(() => proof);
    expect(await receipts.inspect(c, "licash-proof:abc")).toEqual(proof as never);
    expect(c.asked).toEqual([{ action: "inspect", text: "licash-proof:abc" }]);
    await expect(receipts.inspect(core(() => ({ ...proof, recipient: "" })), "x")).rejects.toBeDefined();
  });

  test("an empty receipt of a line is none", async () => {
    const [l] = await receipts.list(core(() => [{ ...line(), receipt: "" }]));
    expect(l!.receipt).toBeUndefined();
  });
});

describe("which hubs offer which", () => {
  test("invoices and signatures are told apart, a plain hub offers neither", () => {
    const hubs = [both, plain, { ...both, url: "https://sig.example", invoices: false }];
    const found = receiptsAre(hubs);
    expect(found.invoicing.map((h) => h.url)).toEqual([both.url]);
    expect(found.signing.map((h) => h.url)).toEqual([both.url, "https://sig.example"]);
  });
});

describe("the inputs checked before a request is made", () => {
  test("an invoice needs a hub that issues them, an amount and what it is for", () => {
    expect(invoiceRequest(both, "1,000.5", " tea ")).toEqual({ ok: true, value: { action: "invoice", url: both.url, amount_msat: 1_000_500, description: "tea" } });
    expect(invoiceRequest(plain, "10", "tea")).toEqual({ ok: false, why: NO_INVOICE_HUB });
    expect(invoiceRequest(undefined, "10", "tea")).toEqual({ ok: false, why: NO_INVOICE_HUB });
    for (const bad of ["", "0", "abc", "1.2345", "-1"]) expect(invoiceRequest(both, bad, "tea")).toEqual({ ok: false, why: NEEDS_AMOUNT });
    expect(invoiceRequest(both, "10", "   ")).toEqual({ ok: false, why: NEEDS_DESCRIPTION });
    expect(invoiceRequest(both, "10", "x".repeat(161)).ok).toBe(false);
    expect(invoiceRequest(both, "10", "x".repeat(160)).ok).toBe(true);
    expect(invoiceRequest(both, "10", "á".repeat(81)).ok).toBe(false);
    expect(invoiceRequest(both, "10", "á".repeat(80)).ok).toBe(true);
  });

  test("a send needs a hub that holds for a signature: none is a refusal, not a plain payment", () => {
    expect(sendRequest(plain, CODE, "10", "tea")).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
    expect(sendRequest({ ...both, signatures: false }, CODE, "10", "tea")).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
    expect(sendRequest(undefined, CODE, "10", "tea")).toEqual({ ok: false, why: NO_SIGNATURE_HUB });
    expect(NO_SIGNATURE_HUB).toContain("Nothing is sent");
  });

  test("a send names a Licash code, trimmed, and an amount and words", () => {
    expect(sendRequest(both, ` ${CODE}\n`, "2", "tea")).toEqual({ ok: true, value: { action: "send", url: both.url, code: CODE, amount_msat: 2_000, description: "tea" } });
    expect(sendRequest(both, "bc1qexample", "2", "tea")).toEqual({ ok: false, why: NOT_A_LICASH_CODE });
    expect(sendRequest(both, "lnbc1invoice", "2", "tea")).toEqual({ ok: false, why: NOT_A_LICASH_CODE });
    expect(sendRequest(both, CODE, "0", "tea")).toEqual({ ok: false, why: NEEDS_AMOUNT });
    expect(sendRequest(both, CODE, "2", "")).toEqual({ ok: false, why: NEEDS_DESCRIPTION });
  });

  test("pasted text is trimmed, nothing or a whole file's worth is none", () => {
    expect(pastedText("  abc\n")).toBe("abc");
    expect(pastedText(" \n ")).toBeNull();
    expect(pastedText("a".repeat(20_001))).toBeNull();
  });

  test("a QR code is drawn only for text that fits one", () => {
    expect(fitsQr("a".repeat(1_800))).toBe(true);
    expect(fitsQr("a".repeat(1_801))).toBe(false);
  });
});

describe("what is said before the tap that takes the risk", () => {
  test("holding is one short line, and the long caveat of paying an invoice twice is kept behind it", () => {
    expect(HELD_SAYS).toBe("Held until they accept.");
    expect(PAID_ONCE_SAYS).toContain("Pay this invoice only once");
  });

  test("an invoice's receipt acknowledges the order only, a send's the payment", () => {
    expect(ATTRIBUTION.invoice).toBe("Accepted this order");
    expect(ATTRIBUTION.offer).toBe("Accepted this payment");
  });

  test("a handover says whether it went by itself or is to be shared by hand", () => {
    expect(DELIVERED_SAYS).toContain("encrypted notice");
    expect(HANDOVER_SAYS).toContain("Share this text");
  });
});

describe("when something expires is said in time, not in blocks", () => {
  test("Bitcoin's ten minutes and Mutinynet's thirty seconds, in the unit that fits", () => {
    expect(untilWords(100 + 144, 100, 600)).toBe("in 24 h");
    expect(untilWords(100 + 144, 100, 30)).toBe("in 72 min");
    expect(untilWords(100 + 6, 100, 600)).toBe("in 60 min");
    expect(untilWords(100 + 3, 100, 600)).toBe("in 30 min");
    expect(untilWords(100 + 216, 100, 600)).toBe("in 36 h");
    expect(untilWords(100 + 432, 100, 600)).toBe("in 3 days");
    expect(untilWords(100 + 1, 100, 600)).toBe("in 10 min");
    expect(leftWords(100 + 144, 100, 600)).toBe("24 h left");
  });

  test("a block reached or passed is expired, and an unknown height says the block", () => {
    expect(untilWords(100, 100, 600)).toBe("Expired");
    expect(untilWords(99, 100, 600)).toBe("Expired");
    expect(leftWords(100, 100, 600)).toBeNull();
    expect(untilWords(1_234, 0, 600)).toBe("at block 1,234");
    expect(leftWords(1_234, 0, 600)).toBe("until block 1,234");
  });

  test("a line of what expires reads as a sentence, and expired as itself", () => {
    expect(expiresWords("in 24 h")).toBe("Expires in 24 h");
    expect(expiresWords("Expired")).toBe("Expired");
  });
});

describe("the chain's height is learned from what the receipt answers say", () => {
  const terms = { fee_msat: 3, locked_msat: 1_003, expiry: 77, amount_msat: 1_000, url: both.url };

  test("a preview, a hub list, an inspection and an issued invoice each carry it, the highest kept", async () => {
    await receipts.preview(core(() => ({ ...terms, height: 9_000_010 })), "x");
    expect(knownHeight()).toBeGreaterThanOrEqual(9_000_010);
    await receipts.hubs(core(() => [{ ...both, height: 9_000_020 }]));
    expect(knownHeight()).toBeGreaterThanOrEqual(9_000_020);
    await receipts.invoice(core(() => ({ text: "inv", expiry: 10, height: 9_000_030 })), both.url, 1, "d");
    expect(knownHeight()).toBeGreaterThanOrEqual(9_000_030);
    await receipts.inspect(core(() => ({ amount_msat: 1, description: "", expiry: 1, kind: "invoice", url: "u", id: null, attribution: "invoice", height: 9_000_040 })), "x");
    expect(knownHeight()).toBeGreaterThanOrEqual(9_000_040);
    await receipts.preview(core(() => ({ ...terms, height: 5 })), "x");
    expect(knownHeight()).toBeGreaterThanOrEqual(9_000_040);
  });

  test("a hub ahead of the wallet's own height does not make its expiries nearer, nor another hub's", async () => {
    const at = (url: string, height: number) => receipts.preview(core(() => ({ ...terms, url, height })), "x");
    await at("https://honest.example", 100);
    await at("https://ahead.example", 3_100);
    expect(heightAt(100, "https://ahead.example")).toBe(100);
    expect(untilWords(3_117, heightAt(100, "https://ahead.example"), 600)).toBe("in 21 days");
    expect(heightAt(undefined, "https://honest.example")).toBe(100);
    expect(untilWords(150, heightAt(undefined, "https://honest.example"), 600)).toBe("in 8 h");
    expect(heightAt(undefined, "https://ahead.example")).toBe(3_100);
    await at("https://ahead.example", 101);
    expect(heightAt(0, "https://ahead.example")).toBe(101);
    expect(heightAt(undefined, "https://unheard.example")).toBe(0);
    expect(heightAt(undefined, null)).toBe(0);
    await receipts.invoice(core(() => ({ text: "inv", expiry: 10, height: 70 })), "https://issuer.example", 1, "d");
    expect(heightAt(undefined, "https://issuer.example")).toBe(70);
  });

  test("a refund time counted from the hub's word alone says so", () => {
    expect(refundWords("in 1 day", 100)).toBe("in 1 day");
    expect(refundWords("in 1 day", undefined)).toBe("in 1 day, by the hub's count");
    expect(refundWords("in 1 day", 0)).toBe("in 1 day, by the hub's count");
  });

  test("an older core says none: missing, null or not a count is ignored, and the answer still reads", async () => {
    const before = knownHeight();
    for (const height of [undefined, null, "12", -1, 1.5]) {
      expect(await receipts.preview(core(() => ({ ...terms, height })), "x")).toEqual(terms);
    }
    expect(await receipts.hubs(core(() => [both, { ...both, height: null }]))).toEqual([both, both]);
    expect(knownHeight()).toBe(before);
  });
});

describe("Require signed receipt says why it is off in a few words", () => {
  test("each refusal has its own, and an unknown one is the hub's", () => {
    expect(notOfferedWords(CHECKING_HUBS)).toBe("Checking…");
    expect(notOfferedWords(NO_RECEIPT_REFERENCE)).toBe("Not for a code with a reference");
    expect(notOfferedWords(NO_RECEIPT_SWAP)).toBe("Not when funds move between hubs");
    expect(notOfferedWords(NO_SIGNATURE_HUB)).toBe("Not offered by this hub");
  });
});

describe("the list of receipts", () => {
  test("states are said from where the wallet stands, an unknown one as it comes", () => {
    expect(stateWords("pending", true)).toBe("Waiting for you to accept");
    expect(stateWords("pending", false)).toBe("Waiting for the recipient");
    expect(stateWords("paid", true)).toBe("Paid to you");
    expect(stateWords("refunded", false)).toBe("Returned to you");
    expect(stateWords("expired", true)).toBe("Expired");
    expect(stateWords("frozen", true)).toBe("frozen");
  });

  test("only a pending line coming in can be accepted", () => {
    expect(canAccept(line())).toBe(true);
    expect(canAccept(line({ incoming: false }))).toBe(false);
    for (const state of ["paid", "refunded", "expired"]) expect(canAccept(line({ state }))).toBe(false);
  });

  test("what waits for this wallet comes first, the rest as given", () => {
    const lines = [line({ id: "a", state: "paid" }), line({ id: "b", incoming: false }), line({ id: "c" }), line({ id: "d", state: "expired" })];
    expect(ordered(lines).map((l) => l.id)).toEqual(["c", "b", "a", "d"]);
  });
});

describe("the sections are optional, behind a cap", () => {
  test("both hosts set it, no mock core does, and the screens that show receipts ask for it", async () => {
    expect(await Bun.file("src/web.tsx").text()).toContain("receipts: true");
    expect(await Bun.file("src/desktop.tsx").text()).toContain("receipts: true");
    expect(await Bun.file("src/mock.tsx").text()).not.toContain("receipts: true");
    expect(await Bun.file("src/receipt-activity.tsx").text()).toContain("core.caps.receipts ? <IncomingList /> : null");
    expect(await Bun.file("src/receipt-activity.tsx").text()).toContain("if (!core.caps.receipts) return { buttons: null, extras: null };");
    expect(await Bun.file("src/receipt-lines.ts").text()).toContain("if (!core.caps.receipts) return;");
    expect(await Bun.file("src/receive.tsx").text()).toContain("core.caps.receipts");
    expect(await Bun.file("src/send.tsx").text()).toContain("wallet.caps.receipts");
  });

  test("there is no receipts page and no tabbed screen: the flows are native to Receive, Send, Home and Activity", async () => {
    expect(await Bun.file("src/router.tsx").text()).not.toContain('"receipts"');
    expect(await Bun.file("src/app.tsx").text()).not.toContain("<Receipts");
    for (const file of ["receive.tsx", "send.tsx", "home.tsx", "activity.tsx", "app.tsx"]) expect(await Bun.file(`src/${file}`).text()).not.toContain("ReceiptsLink");
    expect(await Bun.file("src/receipts.tsx").text()).not.toContain("receipts-tab");
  });

  test("a payment is never made as a plain one: the receipt views call only receipt_action to pay or send", async () => {
    for (const file of ["receipts.tsx", "receipt-review.tsx", "receipt-activity.tsx", "receipt-lines.ts"]) {
      const view = await Bun.file(`src/${file}`).text();
      expect(view).not.toContain('"pay_quote"');
      expect(view).not.toContain("call<");
    }
    const review = await Bun.file("src/receipt-review.tsx").text();
    expect(review).toContain('i.kind === "proof"');
    const proof = review.slice(review.indexOf("export function ReceiptReview"), review.indexOf("function InvoiceReview("));
    expect(proof).toContain("<Proof proof={i}");
    const shown = (await Bun.file("src/receipts.tsx").text()).slice((await Bun.file("src/receipts.tsx").text()).indexOf("export function Proof("), (await Bun.file("src/receipts.tsx").text()).indexOf("export function HandoverResult("));
    expect(shown).not.toContain("receipts.pay");
    expect(shown).not.toContain("receipts.accept");
    expect(shown).toContain('<Copy text={p.recipient} label="Signed by" compact testid="proof-recipient" />');
  });
});
