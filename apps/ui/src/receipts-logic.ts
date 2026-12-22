// Signed receipts: a payment that comes back with the recipient's signed
// acceptance, either of an invoice the recipient issued (the signature
// acknowledges the order only) or of an order sent to a static code (the
// signature names the lock, a proposal the recipient may accept or ignore).
// The core answers one call, `receipt_action`, a JSON request in and a JSON
// answer out; this is what is asked, checked and said around it.

import type { Core } from "./core";
import { digits, msatOf } from "./format";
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
  /** Where an offer stands now, as the hub says; only `pending` can be accepted. Absent for an invoice, and from a core that does not say. */
  state?: string;
  /** What accepting leaves unprotected, in the core's words. */
  protection?: string;
}

/** What paying or sending would cost and lock, and until when: the terms a payment is then held to. */
export interface ReceiptPreview {
  fee_msat: number;
  locked_msat: number;
  expiry: number;
  amount_msat: number;
  url: string;
}

/** The terms a preview showed, sent with the payment: the core refuses it if they have since gone up. */
export interface ReceiptLimits {
  max_fee_msat: number;
  max_locked_msat: number;
  expiry: number;
}

export const limitsOf = (p: ReceiptPreview): ReceiptLimits => ({ max_fee_msat: p.fee_msat, max_locked_msat: p.locked_msat, expiry: p.expiry });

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

/** An invoice this wallet issued, as the core holds it: local, no network. */
export interface IssuedInvoice {
  /** The hex of the order's reference. */
  id: string;
  /** What to show a payer; null for an invoice issued before the wallet kept its text, or a legacy one. */
  text: string | null;
  amount_msat: number;
  description: string | null;
  expiry: number;
  url: string | null;
  state: "open" | "paid" | "expired";
  /** The id of the payment that filled it, once one did. */
  paid: string | null;
  /** Issued to an identity of its own, not the wallet's usual one. */
  one_time: boolean;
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
  url: string;
  fee_msat: number;
  /** Unix seconds, null where the wallet has no time for it. */
  at: number | null;
  /** The state was not confirmed with the hub just now: look again before acting on it. */
  stale: boolean;
  /** The recipient was sent the offer as an encrypted notice. */
  delivered: boolean;
}

export type ReceiptRequest =
  | { action: "hubs" }
  | { action: "invoice"; url: string; amount_msat: number; description: string; one_time?: true }
  | { action: "invoices" }
  | { action: "inspect"; text: string }
  | { action: "preview"; text: string }
  | { action: "preview"; url: string; code: string; amount_msat: number; description: string }
  | ({ action: "pay"; text: string } & Partial<ReceiptLimits>)
  | ({ action: "send"; url: string; code: string; amount_msat: number; description: string } & Partial<ReceiptLimits>)
  | { action: "accept"; text: string }
  | { action: "list" }
  | { action: "sync"; accept?: true }
  | { action: "local" };

const UNEXPECTED: Failure = { kind: "failed", message: "The wallet's answer was not what a receipt looks like." };

const isObject = (x: unknown): x is Record<string, unknown> => typeof x === "object" && x !== null && !Array.isArray(x);
const isText = (x: unknown): x is string => typeof x === "string";
const isCount = (x: unknown): x is number => typeof x === "number" && Number.isSafeInteger(x) && x >= 0;

let known = 0;
const toldBy = new Map<string, number>();
const heightListeners = new Set<() => void>();

/** The highest chain height any receipt answer has said this session; 0 until one has. */
export const knownHeight = (): number => known;

/** Takes the `height` an answer may carry (missing, null or not a count: ignored, as an older core says none), said of the hub at `url`; tells whoever shows time of a new one. */
export function learnHeight(x: unknown, url: unknown = isObject(x) ? x.url : undefined): void {
  if (!isObject(x) || !isCount(x.height)) return;
  const changed = x.height > known || (isText(url) && toldBy.get(url) !== x.height);
  known = Math.max(known, x.height);
  if (isText(url)) toldBy.set(url, x.height);
  if (changed) heightListeners.forEach((listener) => listener());
}

/** The height an expiry at the hub at `url` is read at: the wallet's `own` where it has one, whatever a hub says, else the last said of that hub alone; 0 while neither is known. */
export const heightAt = (own: number | undefined, url: string | null): number => own || (url === null ? 0 : (toldBy.get(url) ?? 0));

/** When a payment comes back, `until` its expiry: said to be the hub's word where the wallet has no height of its own to count from. */
export const refundWords = (until: string, own: number | undefined): string => (own ? until : `${until}, by the hub's count`);

export const onHeight = (listener: () => void): (() => void) => {
  heightListeners.add(listener);
  return () => void heightListeners.delete(listener);
};

const isAttribution = (x: unknown): x is ReceiptAttribution => x === "invoice" || x === "offer";

function inspection(x: unknown): ReceiptInspection | ReceiptProof {
  learnHeight(x);
  if (!isObject(x) || !isCount(x.amount_msat) || !isText(x.description) || !isCount(x.expiry) || !isText(x.url) || !isAttribution(x.attribution)) throw UNEXPECTED;
  const { amount_msat, description, expiry, url, attribution } = x;
  if (x.kind === "proof") {
    if (!isText(x.id) || !isText(x.recipient) || x.recipient === "") throw UNEXPECTED;
    return { kind: "proof", amount_msat, description, expiry, url, id: x.id, attribution, recipient: x.recipient };
  }
  if (x.kind !== "invoice" && x.kind !== "offer") throw UNEXPECTED;
  if (x.id !== undefined && x.id !== null && !isText(x.id)) throw UNEXPECTED;
  if ((x.state !== undefined && !isText(x.state)) || (x.protection !== undefined && !isText(x.protection))) throw UNEXPECTED;
  return {
    kind: x.kind,
    amount_msat,
    description,
    expiry,
    url,
    id: x.id ?? null,
    attribution,
    ...(x.state !== undefined ? { state: x.state } : {}),
    ...(x.protection !== undefined && x.protection !== "" ? { protection: x.protection } : {}),
  };
}

function preview(x: unknown): ReceiptPreview {
  learnHeight(x);
  if (!isObject(x) || !isCount(x.fee_msat) || !isCount(x.locked_msat) || !isCount(x.expiry) || !isCount(x.amount_msat) || !isText(x.url)) throw UNEXPECTED;
  return { fee_msat: x.fee_msat, locked_msat: x.locked_msat, expiry: x.expiry, amount_msat: x.amount_msat, url: x.url };
}

function handover(x: unknown): ReceiptHandover {
  if (!isObject(x) || !isText(x.text) || x.text === "" || !isText(x.id) || !isCount(x.expiry) || typeof x.delivered !== "boolean") throw UNEXPECTED;
  return { text: x.text, id: x.id, expiry: x.expiry, delivered: x.delivered };
}

function issued(x: unknown, url: string): ReceiptIssued {
  learnHeight(x, url);
  if (!isObject(x) || !isText(x.text) || x.text === "" || !isCount(x.expiry)) throw UNEXPECTED;
  return { text: x.text, expiry: x.expiry };
}

function issuedInvoice(x: unknown): IssuedInvoice {
  const orNull = (v: unknown) => v === null || isText(v);
  if (!isObject(x) || !isText(x.id) || !orNull(x.text) || !isCount(x.amount_msat) || !orNull(x.description) || !isCount(x.expiry) || !orNull(x.url)) throw UNEXPECTED;
  if (x.state !== "open" && x.state !== "paid" && x.state !== "expired") throw UNEXPECTED;
  if (x.paid !== null && !isText(x.paid)) throw UNEXPECTED;
  if (typeof x.one_time !== "boolean") throw UNEXPECTED;
  return { id: x.id, text: x.text as string | null, amount_msat: x.amount_msat, description: x.description as string | null, expiry: x.expiry, url: x.url as string | null, state: x.state, paid: x.paid, one_time: x.one_time };
}

function line(x: unknown): ReceiptLine {
  if (!isObject(x) || !isText(x.text) || !isText(x.id) || typeof x.incoming !== "boolean") throw UNEXPECTED;
  if (!isCount(x.amount_msat) || !isText(x.description) || !isCount(x.expiry) || !isText(x.state) || !isAttribution(x.attribution)) throw UNEXPECTED;
  if (x.receipt !== undefined && x.receipt !== null && !isText(x.receipt)) throw UNEXPECTED;
  if (!isText(x.url) || !isCount(x.fee_msat) || (x.at !== null && !isCount(x.at)) || typeof x.stale !== "boolean" || typeof x.delivered !== "boolean") throw UNEXPECTED;
  const receipt = isText(x.receipt) && x.receipt !== "" ? x.receipt : undefined;
  return {
    text: x.text,
    id: x.id,
    incoming: x.incoming,
    amount_msat: x.amount_msat,
    description: x.description,
    expiry: x.expiry,
    state: x.state,
    attribution: x.attribution,
    ...(receipt ? { receipt } : {}),
    url: x.url,
    fee_msat: x.fee_msat,
    at: x.at,
    stale: x.stale,
    delivered: x.delivered,
  };
}

function list<T>(x: unknown, each: (item: unknown) => T): T[] {
  if (!Array.isArray(x)) throw UNEXPECTED;
  return x.map(each);
}

function hub(x: unknown): ReceiptHub {
  learnHeight(x);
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
  invoice: async (core: Core, url: string, amount_msat: number, description: string, oneTime = false) =>
    issued(await ask(core, { action: "invoice", url, amount_msat, description, ...(oneTime ? { one_time: true as const } : {}) }), url),
  /** The invoices this wallet issued, newest first, as the core holds them: no network. */
  invoices: async (core: Core) => list(await ask(core, { action: "invoices" }), issuedInvoice),
  preview: async (core: Core, text: string) => preview(await ask(core, { action: "preview", text })),
  previewStatic: async (core: Core, url: string, code: string, amount_msat: number, description: string) =>
    preview(await ask(core, { action: "preview", url, code, amount_msat, description })),
  pay: async (core: Core, text: string, limits?: ReceiptLimits) => handover(await ask(core, { action: "pay", text, ...limits })),
  send: async (core: Core, url: string, code: string, amount_msat: number, description: string, limits?: ReceiptLimits) =>
    handover(await ask(core, { action: "send", url, code, amount_msat, description, ...limits })),
  accept: async (core: Core, text: string): Promise<{ id: string }> => {
    const answer = await ask(core, { action: "accept", text });
    if (!isObject(answer) || !isText(answer.id)) throw UNEXPECTED;
    return { id: answer.id };
  },
  /** The legacy call, kept as it was: asks the hubs and answers. The live screens use `sync`. */
  list: async (core: Core) => list(await ask(core, { action: "list" }), line),
  /** Asks the hubs, then answers with the same lines as `list`, delivery status included: bounded by the caller, never in a loop. With `accept`, the core also accepts the payments of invoices this wallet issued that it can: the app's own sync asks it, nothing else. */
  sync: async (core: Core, accept = false) => list(await ask(core, { action: "sync", ...(accept ? { accept: true as const } : {}) }), line),
  /** What this device holds, offline: the same lines as `list`, as of the last sync. */
  local: async (core: Core) => list(await ask(core, { action: "local" }), line),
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

function wordsOf(description: string): Checked<string> {
  const words = description.trim();
  if (!words) return { ok: false, why: NEEDS_DESCRIPTION };
  if (new TextEncoder().encode(words).length > MAX_DESCRIPTION || /\p{Cc}/u.test(words)) return { ok: false, why: `Use plain text up to ${MAX_DESCRIPTION} UTF-8 bytes.` };
  return { ok: true, value: words };
}

export function amountAndWords(amount: string, description: string): Checked<{ amount_msat: number; description: string }> {
  const asked = msatOf(amount);
  if (asked === null || asked <= 0) return { ok: false, why: NEEDS_AMOUNT };
  const words = wordsOf(description);
  return words.ok ? { ok: true, value: { amount_msat: asked, description: words.value } } : words;
}

/** An invoice asked of a hub that issues them: the amount in sat as typed, and what it is for. */
export function invoiceRequest(hub: ReceiptHub | undefined, amount: string, description: string, oneTime = false): Checked<Extract<ReceiptRequest, { action: "invoice" }>> {
  if (!hub?.invoices) return { ok: false, why: NO_INVOICE_HUB };
  const checked = amountAndWords(amount, description);
  return checked.ok ? { ok: true, value: { action: "invoice", url: hub.url, ...checked.value, ...(oneTime ? { one_time: true as const } : {}) } } : checked;
}

export type SendRequest = Extract<ReceiptRequest, { action: "send" }>;

/** A payment to a static code under a signature lock, at a hub that holds them: never a plain payment in its place. */
export function sendRequest(hub: ReceiptHub | undefined, code: string, amount: string, description: string): Checked<SendRequest> {
  if (!hub?.signatures) return { ok: false, why: NO_SIGNATURE_HUB };
  const text = code.trim();
  if (!isLicashCode(text)) return { ok: false, why: NOT_A_LICASH_CODE };
  const checked = amountAndWords(amount, description);
  return checked.ok ? { ok: true, value: { action: "send", url: hub.url, code: text, ...checked.value } } : checked;
}

/** The same for a payment whose amount is already known in msat, as a static code's review has it. */
export function signedSendRequest(hub: ReceiptHub | undefined, code: string, amount_msat: number, description: string): Checked<SendRequest> {
  if (!hub?.signatures) return { ok: false, why: NO_SIGNATURE_HUB };
  const text = code.trim();
  if (!isLicashCode(text)) return { ok: false, why: NOT_A_LICASH_CODE };
  if (!Number.isSafeInteger(amount_msat) || amount_msat <= 0) return { ok: false, why: NEEDS_AMOUNT };
  const words = wordsOf(description);
  return words.ok ? { ok: true, value: { action: "send", url: hub.url, code: text, amount_msat, description: words.value } } : words;
}

/** The preview that asks what a send would cost, from the send itself: the two can never differ. */
export const previewOf = ({ url, code, amount_msat, description }: SendRequest): Extract<ReceiptRequest, { action: "preview"; url: string }> => ({ action: "preview", url, code, amount_msat, description });

export const NO_RECEIPT_REFERENCE = "A code with a reference can't carry a signed receipt.";
export const NO_RECEIPT_SWAP = "A signed receipt is for a payment from one hub: this one moves funds between hubs first.";
export const CHECKING_HUBS = "Checking which of your hubs hold payments for a signature.";

const sameHub = (a: string, b: string) => a.replace(/\/+$/, "") === b.replace(/\/+$/, "");

/** Whether an ordinary static Licash payment can ask for a signed receipt: one hub pays it, the code names no reference, and that hub holds locks for a signature. Anything else is a refusal with its reason, never a plain payment. */
export function requireEligibility(quote: { hub: string; swap_from: string | null; reference?: string }, hubs: ReceiptHub[] | null): Checked<ReceiptHub> {
  if (hubs === null) return { ok: false, why: CHECKING_HUBS };
  if (quote.reference) return { ok: false, why: NO_RECEIPT_REFERENCE };
  if (quote.swap_from !== null) return { ok: false, why: NO_RECEIPT_SWAP };
  const hub = hubs.find((h) => h.signatures && sameHub(h.url, quote.hub));
  return hub ? { ok: true, value: hub } : { ok: false, why: NO_SIGNATURE_HUB };
}

/** Why Require signed receipt is off for a payment, in a few words for the switch's own line. */
export function notOfferedWords(why: string): string {
  if (why === CHECKING_HUBS) return "Checking…";
  if (why === NO_RECEIPT_REFERENCE) return "Not for a code with a reference";
  if (why === NO_RECEIPT_SWAP) return "Not when funds move between hubs";
  return "Not offered by this hub";
}

/** What is pasted or scanned, trimmed; null if nothing. A whole file's worth is refused as not a receipt. */
export function pastedText(text: string): string | null {
  const trimmed = text.trim();
  return trimmed && trimmed.length <= 20_000 ? trimmed : null;
}

/** A QR code fits about this many characters: past it, only the text is shown. */
export const QR_LIMIT = 1_800;
export const fitsQr = (text: string): boolean => text.length <= QR_LIMIT;

/** The time left to block `expiry` at chain `height`, in the unit that fits: "45 min", "23 h", "3 days"; null once passed. Blocks take `blockSecs` each. */
export function leftSpan(expiry: number, height: number, blockSecs: number): string | null {
  const seconds = (expiry - height) * blockSecs;
  if (seconds <= 0) return null;
  if (seconds < 7_200) return `${Math.max(1, Math.round(seconds / 60))} min`;
  if (seconds < 172_800) return `${Math.round(seconds / 3_600)} h`;
  return `${Math.round(seconds / 86_400)} days`;
}

/** When something expires, as "in 23 h" or "Expired"; the block itself where the chain's height is not known. */
export function untilWords(expiry: number, height: number, blockSecs: number): string {
  if (height <= 0) return `at block ${digits(expiry)}`;
  const span = leftSpan(expiry, height, blockSecs);
  return span === null ? "Expired" : `in ${span}`;
}

/** The time left, as "23 h left"; null once passed. */
export function leftWords(expiry: number, height: number, blockSecs: number): string | null {
  if (height <= 0) return `until block ${digits(expiry)}`;
  const span = leftSpan(expiry, height, blockSecs);
  return span === null ? null : `${span} left`;
}

/** `until`'s words ("in 23 h") as a line of what expires: "Expires in 23 h". */
export const expiresWords = (until: string): string => (until === "Expired" ? until : `Expires ${until}`);

/** What a receipt of each attribution acknowledges, said as one line under a verified receipt. */
export const ATTRIBUTION: Record<ReceiptAttribution, string> = {
  invoice: "Accepted this order",
  offer: "Accepted this payment",
};

export const HELD_SAYS = "Held until they accept.";

export const CONFIRM_LABEL: Record<"pay" | "send" | "accept", string> = {
  pay: "Lock and pay",
  send: "Lock and send",
  accept: "Accept",
};

export const DELIVERED_SAYS = "Sent to the recipient as an encrypted notice. There is nothing to share.";
export const HANDOVER_SAYS = "Not delivered. Share this text with the recipient yourself: they can't accept without it.";

const STATE_WORDS: Record<string, [string, string]> = {
  pending: ["Waiting for you to accept", "Waiting for the recipient"],
  paid: ["Paid to you", "Paid"],
  refunded: ["Returned to the payer", "Returned to you"],
  expired: ["Expired", "Expired"],
  refunding: ["Returning to the payer", "Returning to you"],
  unknown: ["Waiting", "Waiting"],
  failed: ["Failed", "Failed"],
  duplicate: ["Another payment of this order was accepted", "Another payment of this order was accepted"],
};

/** A line's state in words, from where it stands: unknown states are shown as the core says them. */
export function stateWords(state: string, incoming: boolean): string {
  const words = STATE_WORDS[state];
  return words ? words[incoming ? 0 : 1] : state;
}

/** Whether a line can still be accepted: pending, and coming to this wallet. */
export const canAccept = (line: Pick<ReceiptLine, "incoming" | "state">): boolean => line.incoming && line.state === "pending";

/** Whether a line's state is not to be trusted as it stands: the hub was not reached for it, or it is not known. */
export const needsInspect = (line: Pick<ReceiptLine, "stale" | "state">): boolean => line.stale || line.state === "unknown";

/** Whether an inspected payment can be accepted now: an offer the hub says is pending. A state not said, or any other, is not. */
export const acceptable = (inspected: ReceiptInspection): boolean => inspected.kind === "offer" && inspected.state === "pending";

/** What a payment of an invoice that was already tried says, in place of the core's reason. */
export const ALREADY_TRIED = "This wallet already paid, or tried to pay, this invoice. Nothing more was locked.";

/** What each of the ways to pay an invoice twice does: said on the review of an invoice, before it is paid. */
export const PAID_ONCE_SAYS =
  "Pay this invoice only once. The recipient’s wallet accepts one payment, but the same secret can unlock every payment to this invoice. A refund is not guaranteed.";

export const payFailureWords = (message: string): string => (/already attempted/i.test(message) ? ALREADY_TRIED : message);

/** Those waiting for this wallet to accept first, then the other pending ones, then the rest, each in the order given. */
export function ordered(lines: ReceiptLine[]): ReceiptLine[] {
  const rank = (l: ReceiptLine) => (canAccept(l) ? 0 : l.state === "pending" ? 1 : 2);
  return lines.map((l, i) => ({ l, i })).sort((a, b) => rank(a.l) - rank(b.l) || a.i - b.i).map(({ l }) => l);
}

export const RECEIPT_PREFIX = "licash-receipt:";
export const PROOF_PREFIX = "licash-proof:";

/** The compact form: an optional `licash:` scheme, then `licashreceipt1` or `licashproof1` (a `t` before them off mainnet), in any one case (a QR code carries it in capitals). */
const COMPACT_RECEIPT = /^(?:licash:)?t?licash(?:receipt|proof)1/i;

/** Whether pasted or scanned text is a receipt's: an invoice or payment offer, or a signed receipt to verify, in the legacy or the compact form. The core's inspect says which. */
export const isReceiptText = (text: string): boolean => {
  const t = text.trim();
  return t.startsWith(RECEIPT_PREFIX) || t.startsWith(PROOF_PREFIX) || COMPACT_RECEIPT.test(t);
};

/** The text a QR code of a receipt carries: a compact one in capitals, which a QR code holds in fewer modules (the core reads either case); a legacy one as it is. */
export const qrTextOf = (text: string): string => (COMPACT_RECEIPT.test(text.trim()) ? text.trim().toUpperCase() : text);

export const REVIEW_WAITING = "Waiting for your wallet to check.";

/** Why a payment can't be accepted yet, when the hub has not said where it stands: the core's own reason, else a short line. */
export const waitingWords = (inspected: Pick<ReceiptInspection, "protection">): string => inspected.protection?.trim() || REVIEW_WAITING;

export const CONFIRM_PAYMENT = "Confirm payment";

export const ONE_TIME_SAYS = "Hides your usual address from the payer.";

export const REQUIRE_SAYS = "The payment is held until its recipient signs for it, and is not made at all if they can't. Nothing falls back to an ordinary payment.";

/** How often, at most, opening a screen asks the hubs for receipts: the rest is read from this device. */
export const SYNC_EVERY_MS = 30_000;
export const syncDue = (last: number | null, now: number): boolean => last === null || now - last >= SYNC_EVERY_MS || now < last;
