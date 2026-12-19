// Signed receipts: a payment that comes back with the recipient's signed
// acceptance, either of an invoice the recipient issued (the signature
// acknowledges the order only) or of an order sent to a static code (the
// signature names the lock, a proposal the recipient may accept or ignore).
// The core answers one call, `receipt_action`, a JSON request in and a JSON
// answer out; this is what is asked, checked and said around it.

import type { Core } from "./core";
import { digits, msat, msatOf, shortHost } from "./format";
import { isLicashCode } from "./send-logic";
import type { Failure } from "./types";

export interface ReceiptHub {
  url: string;
  invoices: boolean;
  signatures: boolean;
}

/** What a receipt acknowledges: an order alone (an invoice's), or the proposal of a payment (a signature lock's). */
export type ReceiptAttribution = "invoice" | "offer";

/** What is to be paid or accepted: an invoice to pay (`invoice`), or any payment coming in to accept (`offer`), by what the signature will name (`attribution`). `id` is null for an invoice no payment has filled. */
export interface ReceiptInspection {
  kind: "invoice" | "offer";
  amount_msat: number;
  description: string;
  expiry: number;
  url: string;
  id: string | null;
  attribution: ReceiptAttribution;
}

/** A receipt verified on this device: nothing to pay or accept, and the recipient's identifier to compare. */
export interface ReceiptProof {
  kind: "proof";
  amount_msat: number;
  description: string;
  expiry: number;
  url: string;
  id: string;
  attribution: ReceiptAttribution;
  recipient: string;
}

/** What paying or sending leaves: the text to hand to the recipient, its lock's id and when it expires. */
export interface ReceiptHandover {
  text: string;
  id: string;
  expiry: number;
  /** The recipient was sent it, as an encrypted notice: with false, the text is to be shared by hand. */
  delivered: boolean;
}

/** An invoice issued: the text to show a payer, and when it expires. */
export interface ReceiptIssued {
  text: string;
  expiry: number;
}

export interface ReceiptLine {
  text: string;
  id: string;
  incoming: boolean;
  amount_msat: number;
  description: string;
  expiry: number;
  state: string;
  attribution: ReceiptAttribution;
  receipt?: string;
}

export type ReceiptRequest =
  | { action: "hubs" }
  | { action: "invoice"; url: string; amount_msat: number; description: string }
  | { action: "inspect"; text: string }
  | { action: "pay"; text: string }
  | { action: "send"; url: string; code: string; amount_msat: number; description: string }
  | { action: "accept"; text: string }
  | { action: "list" };

const UNEXPECTED: Failure = { kind: "failed", message: "The wallet's answer was not what a receipt looks like." };

const isObject = (x: unknown): x is Record<string, unknown> => typeof x === "object" && x !== null && !Array.isArray(x);
const isText = (x: unknown): x is string => typeof x === "string";
const isCount = (x: unknown): x is number => typeof x === "number" && Number.isSafeInteger(x) && x >= 0;

const isAttribution = (x: unknown): x is ReceiptAttribution => x === "invoice" || x === "offer";

function inspection(x: unknown): ReceiptInspection | ReceiptProof {
  if (!isObject(x) || !isCount(x.amount_msat) || !isText(x.description) || !isCount(x.expiry) || !isText(x.url) || !isAttribution(x.attribution)) throw UNEXPECTED;
  const { amount_msat, description, expiry, url, attribution } = x;
  if (x.kind === "proof") {
    if (!isText(x.id) || !isText(x.recipient) || x.recipient === "") throw UNEXPECTED;
    return { kind: "proof", amount_msat, description, expiry, url, id: x.id, attribution, recipient: x.recipient };
  }
  if (x.kind !== "invoice" && x.kind !== "offer") throw UNEXPECTED;
  if (x.id !== undefined && x.id !== null && !isText(x.id)) throw UNEXPECTED;
  return { kind: x.kind, amount_msat, description, expiry, url, id: x.id ?? null, attribution };
}

function handover(x: unknown): ReceiptHandover {
  if (!isObject(x) || !isText(x.text) || x.text === "" || !isText(x.id) || !isCount(x.expiry) || typeof x.delivered !== "boolean") throw UNEXPECTED;
  return { text: x.text, id: x.id, expiry: x.expiry, delivered: x.delivered };
}

function issued(x: unknown): ReceiptIssued {
  if (!isObject(x) || !isText(x.text) || x.text === "" || !isCount(x.expiry)) throw UNEXPECTED;
  return { text: x.text, expiry: x.expiry };
}

function line(x: unknown): ReceiptLine {
  if (!isObject(x) || !isText(x.text) || !isText(x.id) || typeof x.incoming !== "boolean") throw UNEXPECTED;
  if (!isCount(x.amount_msat) || !isText(x.description) || !isCount(x.expiry) || !isText(x.state) || !isAttribution(x.attribution)) throw UNEXPECTED;
  if (x.receipt !== undefined && x.receipt !== null && !isText(x.receipt)) throw UNEXPECTED;
  const receipt = isText(x.receipt) && x.receipt !== "" ? x.receipt : undefined;
  return { text: x.text, id: x.id, incoming: x.incoming, amount_msat: x.amount_msat, description: x.description, expiry: x.expiry, state: x.state, attribution: x.attribution, ...(receipt ? { receipt } : {}) };
}

function list<T>(x: unknown, each: (item: unknown) => T): T[] {
  if (!Array.isArray(x)) throw UNEXPECTED;
  return x.map(each);
}

function hub(x: unknown): ReceiptHub {
  if (!isObject(x) || !isText(x.url) || typeof x.invoices !== "boolean" || typeof x.signatures !== "boolean") throw UNEXPECTED;
  return { url: x.url, invoices: x.invoices, signatures: x.signatures };
}

async function ask(core: Core, request: ReceiptRequest): Promise<unknown> {
  const answer = await core.call<string>("receipt_action", { request: JSON.stringify(request) });
  if (!isText(answer)) throw UNEXPECTED;
  try {
    return JSON.parse(answer);
  } catch {
    throw UNEXPECTED;
  }
}

/** The calls of `receipt_action`, each answer checked: a wrong shape rejects as a failure, never as a half-read receipt. */
export const receipts = {
  hubs: async (core: Core) => list(await ask(core, { action: "hubs" }), hub),
  inspect: async (core: Core, text: string) => inspection(await ask(core, { action: "inspect", text })),
  invoice: async (core: Core, url: string, amount_msat: number, description: string) => issued(await ask(core, { action: "invoice", url, amount_msat, description })),
  pay: async (core: Core, text: string) => handover(await ask(core, { action: "pay", text })),
  send: async (core: Core, url: string, code: string, amount_msat: number, description: string) =>
    handover(await ask(core, { action: "send", url, code, amount_msat, description })),
  accept: async (core: Core, text: string): Promise<{ id: string }> => {
    const answer = await ask(core, { action: "accept", text });
    if (!isObject(answer) || !isText(answer.id)) throw UNEXPECTED;
    return { id: answer.id };
  },
  list: async (core: Core) => list(await ask(core, { action: "list" }), line),
};

export const MAX_DESCRIPTION = 160;

export const NO_INVOICE_HUB = "None of your hubs issues invoices with a signed receipt.";
export const NO_SIGNATURE_HUB = "None of your hubs holds payments for a signature. Nothing is sent without one.";
export const NOT_A_LICASH_CODE = "This is not a Licash code. Scan or paste the recipient's static Licash code.";
export const NEEDS_AMOUNT = "Enter an amount above 0.";
export const NEEDS_DESCRIPTION = "Say what it is for.";

export const receiptsAre = (hubs: ReceiptHub[]) => ({
  invoicing: hubs.filter((h) => h.invoices),
  signing: hubs.filter((h) => h.signatures),
});

export type Checked<T> = { ok: true; value: T } | { ok: false; why: string };

function amountAndWords(amount: string, description: string): Checked<{ amount_msat: number; description: string }> {
  const asked = msatOf(amount);
  if (asked === null || asked <= 0) return { ok: false, why: NEEDS_AMOUNT };
  const words = description.trim();
  if (!words) return { ok: false, why: NEEDS_DESCRIPTION };
  if (new TextEncoder().encode(words).length > MAX_DESCRIPTION || /\p{Cc}/u.test(words)) return { ok: false, why: `Use plain text up to ${MAX_DESCRIPTION} UTF-8 bytes.` };
  return { ok: true, value: { amount_msat: asked, description: words } };
}

/** An invoice asked of a hub that issues them: the amount in sat as typed, and what it is for. */
export function invoiceRequest(hub: ReceiptHub | undefined, amount: string, description: string): Checked<Extract<ReceiptRequest, { action: "invoice" }>> {
  if (!hub?.invoices) return { ok: false, why: NO_INVOICE_HUB };
  const checked = amountAndWords(amount, description);
  return checked.ok ? { ok: true, value: { action: "invoice", url: hub.url, ...checked.value } } : checked;
}

/** A payment to a static code under a signature lock, at a hub that holds them: never a plain payment in its place. */
export function sendRequest(hub: ReceiptHub | undefined, code: string, amount: string, description: string): Checked<Extract<ReceiptRequest, { action: "send" }>> {
  if (!hub?.signatures) return { ok: false, why: NO_SIGNATURE_HUB };
  const text = code.trim();
  if (!isLicashCode(text)) return { ok: false, why: NOT_A_LICASH_CODE };
  const checked = amountAndWords(amount, description);
  return checked.ok ? { ok: true, value: { action: "send", url: hub.url, code: text, ...checked.value } } : checked;
}

/** What is pasted or scanned, trimmed; null if nothing. A whole file's worth is refused as not a receipt. */
export function pastedText(text: string): string | null {
  const trimmed = text.trim();
  return trimmed && trimmed.length <= 20_000 ? trimmed : null;
}

/** A QR code fits about this many characters: past it, only the text is shown. */
export const QR_LIMIT = 1_800;
export const fitsQr = (text: string): boolean => text.length <= QR_LIMIT;

export const expiryWords = (expiry: number): string => `Block ${digits(expiry)}`;

/** What the receipt of each attribution proves, and what it does not. */
export const ATTRIBUTION: Record<ReceiptAttribution, { title: string; says: string }> = {
  invoice: {
    title: "Order only",
    says: "The recipient's signature acknowledges this order. It does not identify a particular payment.",
  },
  offer: {
    title: "A proposal",
    says: "This payment is a proposal: the recipient may accept or ignore it until it expires. The signature, if they accept, names this payment and no other.",
  },
};

/** The risk of locking funds or accepting a payment through a hub, said before the tap that takes it. */
export function capacityRisk(action: "pay" | "send" | "accept", amount_msat: number, hub: string, expiry: number | null): string {
  const where = shortHost(hub);
  if (action === "accept") {
    return `Accepting reveals your signature to ${where} and the payer. Without a contract you trust ${where} for the entire payment. If your balance at ${where} is more than your contracts protect, the excess depends on ${where}, and nothing guarantees it is returned automatically.`;
  }
  const by = expiry === null ? "it expires" : `${expiryWords(expiry)} passes`;
  return `This locks ${msat(amount_msat)} at ${where} until the recipient accepts or ${by}. It can't be spent meanwhile and is paid only if the recipient accepts. If they never accept, it returns to you only after it expires.`;
}

export const CONFIRM_LABEL: Record<"pay" | "send" | "accept", string> = {
  pay: "Lock and pay",
  send: "Lock and send",
  accept: "Accept",
};

export const DELIVERED_SAYS = "Sent to the recipient as an encrypted notice. There is nothing to share.";
export const HANDOVER_SAYS = "Not delivered. Share this text with the recipient yourself: they can't accept without it.";
export const INVOICE_SAYS = "Show this to the payer. Once they pay, accept the payment here to give them your signed receipt.";

const STATE_WORDS: Record<string, [string, string]> = {
  pending: ["Waiting for you to accept", "Waiting for the recipient"],
  paid: ["Paid to you", "Paid"],
  refunded: ["Returned to the payer", "Returned to you"],
  expired: ["Expired", "Expired"],
};

/** A line's state in words, from where it stands: unknown states are shown as the core says them. */
export function stateWords(state: string, incoming: boolean): string {
  const words = STATE_WORDS[state];
  return words ? words[incoming ? 0 : 1] : state;
}

/** Whether a line can still be accepted: pending, and coming to this wallet. */
export const canAccept = (line: Pick<ReceiptLine, "incoming" | "state">): boolean => line.incoming && line.state === "pending";

/** Those waiting for this wallet to accept first, then the other pending ones, then the rest, each in the order given. */
export function ordered(lines: ReceiptLine[]): ReceiptLine[] {
  const rank = (l: ReceiptLine) => (canAccept(l) ? 0 : l.state === "pending" ? 1 : 2);
  return lines.map((l, i) => ({ l, i })).sort((a, b) => rank(a.l) - rank(b.l) || a.i - b.i).map(({ l }) => l);
}
