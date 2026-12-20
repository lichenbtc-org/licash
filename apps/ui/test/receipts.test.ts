import { describe, expect, test } from "bun:test";
import type { Core } from "../src/core";
import {
  ATTRIBUTION,
  DELIVERED_SAYS,
  HANDOVER_SAYS,
  NEEDS_AMOUNT,
  NEEDS_DESCRIPTION,
  NOT_A_LICASH_CODE,
  NO_INVOICE_HUB,
  NO_SIGNATURE_HUB,
  canAccept,
  capacityRisk,
  fitsQr,
  invoiceRequest,
  ordered,
  pastedText,
  receipts,
  receiptsAre,
  sendRequest,
  stateWords,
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
  test("paying and sending lock the amount and say when it returns, and claim nothing of the hub's capacity", () => {
    for (const action of ["pay", "send"] as const) {
      const words = capacityRisk(action, 2_000_000, "https://hub.example", 1_234);
      expect(words).toContain("locks 2,000 sat at hub.example");
      expect(words).toContain("Block 1,234");
      expect(words).toContain("returns to you only after it expires");
      expect(words).not.toContain("capacity to");
    }
  });

  test("a send does not know its expiry before the hub sets it", () => {
    const words = capacityRisk("send", 1_000, "https://hub.example", null);
    expect(words).toContain("accepts or it expires.");
    expect(words).not.toContain("Block");
  });

  test("accepting reveals the signature, and what is above the protection depends on the hub with no promise of a return", () => {
    const words = capacityRisk("accept", 1_000, "https://hub.example", 77);
    expect(words).toContain("reveals your signature");
    expect(words).toContain("more than your contracts protect");
    expect(words).toContain("depends on hub.example");
    expect(words).toContain("nothing guarantees it is returned automatically");
    expect(words).not.toContain("capacity to settle");
    expect(words).not.toContain("returns to the payer");
  });

  test("an invoice's receipt is for the order only and names no payment, a send is a proposal", () => {
    expect(ATTRIBUTION.invoice.title).toBe("Order only");
    expect(ATTRIBUTION.invoice.says).toContain("does not identify a particular payment");
    expect(ATTRIBUTION.invoice.says).not.toContain("names this payment");
    expect(ATTRIBUTION.offer.title).toBe("A proposal");
    expect(ATTRIBUTION.offer.says).toContain("accept or ignore");
  });

  test("a handover says whether it went by itself or is to be shared by hand", () => {
    expect(DELIVERED_SAYS).toContain("encrypted notice");
    expect(HANDOVER_SAYS).toContain("Share this text");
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
    expect(await Bun.file("src/receipt-activity.tsx").text()).toContain("if (!core.caps.receipts) return null;");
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
    expect(shown).toContain('full testid="proof-recipient"');
  });
});
