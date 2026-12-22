// What happened, after Android's History: the payments on their way first,
// then the history newest first, as one flat list; a line says what, whom, what
// for, when and how much, and opens its Details. Stats is an icon of the top
// bar. The row is shared with Home.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { PullToLook } from "./pull";
import { useContactNames } from "./contacts";
import { useDonees } from "./dust";
import { costOnly, day, keyOf, shownHistory, signOf } from "./everyday";
import { middle, msat, msatGroup, shortHost } from "./format";
import { Icon, type IconName } from "./icons";
import { BearerLine } from "./bearer";
import { hasWaitingBearer, openLookDue } from "./bearer-logic";
import { Segmented, TopBar, Value } from "./parts";
import { useAdvanced } from "./prefs";
import { InvoiceSheet, ReceiptSheet, useReceiptTools } from "./receipt-activity";
import { useExpiry, useReceiptLines } from "./receipt-lines";
import { invoicesShown, mergeReceipts, receiptNote, receiptTitle, waiting } from "./receipt-merge";
import type { IssuedInvoice, ReceiptLine } from "./receipts-logic";
import { useRouter } from "./router";
import type { Activity as Item, Kind } from "./types";

/** What a line is called (Details.kt `title`); one on its way is `Arriving`. */
export function titleOf(a: Pick<Item, "kind"> & Partial<Pick<Item, "state">>, coming = false): string {
  if (coming && a.kind !== "closed") return "Arriving";
  if (a.kind === "bearer") return a.state === "pending" ? "Bearer note, waiting" : "Bearer note";
  const words: Record<Kind, string> = {
    sent: "Sent",
    received: "Received",
    moved: "From onchain",
    funded: "From onchain",
    onchain: "Onchain",
    lightning: "Paid over Lightning",
    invoice: "Received over Lightning",
    payout: "Sent onchain",
    contract: "Contract",
    swap: "Moved",
    refreshed: "Refreshing your balance",
    hub_backup: "Hub backup",
    closed: "Contract closed",
    sent_onchain: "Sent onchain",
    bearer: "Bearer note",
    sent_to_self: "Paid to yourself",
    dust_donation: "Dust donation",
  };
  return words[a.kind];
}

/** What a failed line says: Failed, or for a move whose coin the wallet gets back, Coming back and then Came back (History.kt `failedLineState`). */
export function failedLineState(a: Pick<Item, "kind" | "detail">): string {
  if (a.kind !== "moved") return "Failed";
  if (a.detail.startsWith("refunded in ")) return "Came back";
  return a.detail.startsWith("refund ") ? "Coming back" : "Failed";
}

function glyph(a: Item, coming: boolean, alarm: boolean): IconName {
  if (alarm) return "warning";
  if (coming) return "down";
  switch (a.kind) {
    case "lightning":
    case "invoice":
      return "bolt";
    case "swap":
    case "refreshed":
    case "hub_backup":
    case "sent_to_self":
      return "swap";
    case "contract":
    case "closed":
      return "shield";
    case "sent":
    case "payout":
    case "sent_onchain":
    case "bearer":
    case "dust_donation":
      return "up";
    default:
      return "down";
  }
}

/** What a refresh or a payment to oneself cost, said as Android says it. */
export function refreshCost(fee: number, failed: boolean): string {
  return failed ? "Not charged" : fee === 0 ? "Free" : `Fee ${msat(fee)}`;
}

/** The amounts of `rows`, listed together, as their lines say them (`msatGroup`); a line that says its cost only counts as none (History.kt `amountsSaid`). */
export const amountsSaid = (rows: Item[], more: number[] = []): string[] => msatGroup([...rows.map((a) => (costOnly(a.kind) ? 0 : a.amount_msat)), ...more]);

/**
 * One thing that happened, as Android's row: an icon in a circle, what it was,
 * then a line each for whom it was with, what it said it was for, the code it
 * was paid at and where it stands or its day, and the amount at the end, as
 * `said` (from `amountsSaid` of the rows listed with it) or alone.
 */
export function ActivityRow(props: { activity: Item; said?: string; contact?: string | null; coming?: boolean; open?: () => void; now?: number; receipt?: ReceiptLine | null; own?: boolean; refund?: string }) {
  const a = props.activity;
  const coming = props.coming ?? false;
  const ended = !coming && a.state === "failed";
  const failedState = failedLineState(a);
  // A payment with a receipt says where it stands in the receipt's own line, quietly: only one that truly failed is an alarm.
  const quietEnd = ended && !!props.receipt && props.receipt.state !== "failed";
  const failed = ended && failedState === "Failed" && !quietEnd;
  const under = coming || a.state === "pending";
  // What a receipt has not settled (to accept, awaiting acceptance, not accepted) is not money moved: no sign, no color.
  const unsettled = !!props.receipt && props.receipt.state !== "paid";
  const sign = coming ? "+" : unsettled ? "" : signOf(a.kind, a.state);
  // A bearer note says where it stands: Waiting, Taken, Taken back (Bearer.kt `bearerLineState`).
  const bearer = a.kind === "bearer" && !coming;
  const tone = failed ? "error" : under ? "quiet" : sign === "+" ? "primary" : a.kind === "swap" ? "secondary" : "quiet";
  // The amount is the text's own color unless it is incoming, failed or still under way (History.kt).
  const amountTone = failed ? "error" : under || unsettled ? "quiet" : sign === "+" ? "primary" : "";
  const lines: { text: string; testid?: string; tone?: "error" | "pending" }[] = [];
  if (props.contact) lines.push({ text: `${a.kind === "sent" || a.kind === "dust_donation" ? "To" : "From"} ${props.contact}`, testid: "row-contact" });
  else if (a.kind === "dust_donation") lines.push({ text: `To ${shortHost(a.detail)}`, testid: "row-contact" });
  else if (a.kind === "lightning" && a.to) lines.push({ text: `To ${a.to}`, testid: "row-contact" });
  if (a.memo && a.memo !== props.receipt?.description) lines.push({ text: a.memo, testid: "row-memo" });
  if (props.receipt) lines.push({ text: receiptNote(props.receipt, props.refund ?? ""), testid: "row-receipt" });
  if (a.code) lines.push({ text: `To ${middle(a.code)}`, testid: "row-code" });
  if (ended && !quietEnd) lines.push({ text: failedState, tone: failed ? "error" : undefined });
  else if (bearer) lines.push({ text: bearerLineState(a.state, a.detail), testid: under ? "pending" : "bearer-state", tone: under ? "pending" : undefined });
  else if (under) {
    if (!props.receipt) lines.push({ text: "Pending", testid: "pending", tone: "pending" });
  } else if (a.at) lines.push({ text: day(a.at, props.now ?? Date.now() / 1000) });
  const body = (
    <>
      <span class={`activity-icon ${tone}`}>
        <Icon name={glyph(a, coming, failed)} size={20} />
      </span>
      <span class="activity-text">
        <span class="activity-title">{bearer ? "Bearer note" : props.receipt && (props.own || props.receipt.description) ? receiptTitle(props.receipt) : titleOf(a, coming)}</span>
        {lines.map((l) => (
          <span key={l.text} class={l.tone ? `activity-line ${l.tone}` : "activity-line"} data-testid={l.testid}>
            {l.text}
          </span>
        ))}
      </span>
      <span class={`activity-amount ${amountTone}`}>
        <Value value={costOnly(a.kind) ? refreshCost(a.fee_msat, failed) : `${sign}${props.said ?? msat(a.amount_msat)}`} />
      </span>
    </>
  );
  return props.open ? (
    <button class="activity-row" onClick={props.open} data-testid="activity">
      {body}
    </button>
  ) : (
    <div class="activity-row" data-testid="activity">
      {body}
    </div>
  );
}

/** An invoice this wallet issued: waiting for its payment, or expired. Open, it shows its QR code. */
function InvoiceRow(props: { invoice: IssuedInvoice; said: string; left: string | null; open?: () => void }) {
  const i = props.invoice;
  const body = (
    <>
      <span class="activity-icon quiet">
        <Icon name="history" size={20} />
      </span>
      <span class="activity-text">
        <span class="activity-title">{i.description || "Invoice"}</span>
        <span class="activity-line" data-testid="row-invoice">
          {i.state === "open" ? `Waiting for payment${props.left ? ` · ${props.left}` : ""}` : "Expired"}
        </span>
      </span>
      <span class="activity-amount quiet">
        <Value value={props.said} />
      </span>
    </>
  );
  return props.open ? (
    <button class="activity-row" onClick={props.open} data-testid="activity-invoice">
      {body}
    </button>
  ) : (
    <div class="activity-row" data-testid="activity-invoice">
      {body}
    </div>
  );
}

/** The filters of Activity: everything, or what is still pending (History.kt `ALL`, `PENDING`). */
export const ALL = "All";
export const PENDING = "Pending";

/** The lines to list: all, or with `pending` only those still pending, bearer notes waiting among them (History.kt `lines`). */
export const linesOf = (lines: Item[], pending: boolean): Item[] => lines.filter((a) => !pending || a.state === "pending");

/** Where a bearer note stands, in a word, on its line: Waiting, Taken, Taken back (`detail` is the core's `taken back` once it was). */
export function bearerLineState(state: Item["state"], detail: string): string {
  return state === "pending" ? "Waiting" : state === "failed" ? "Failed" : detail === "taken back" ? "Taken back" : "Taken";
}

/** When, on the page's clock, opening Activity last asked the hubs about the notes waiting. */
let openLook: number | null = null;

export function Activity() {
  const core = useCore();
  const router = useRouter();
  const state = useHostState();
  const [looked, setLooked] = useState(0);
  const history = useAnswer<Item[]>("history", undefined, looked);
  // Opened: the hubs are asked once whether a note waiting was taken, as Android's Activity does; never acted on.
  useEffect(() => {
    const now = Date.now();
    if (!history || !hasWaitingBearer(history) || !openLookDue(openLook, now)) return;
    openLook = now;
    core.call("check_bearers").then(
      () => setLooked((n) => n + 1),
      () => {},
    );
  }, [history === null]);
  const incoming = state?.incoming ?? [];
  const names = { ...useContactNames(history), ...useDonees(history) };
  const now = Date.now() / 1000;
  const open = core.caps.details ? (a: Item) => () => router.push({ page: "details", sub: keyOf(a) }) : () => undefined;
  const [advanced] = useAdvanced();
  const [pending, setPending] = useState(false);
  const [bearer, setBearer] = useState<string | null>(null);
  const receipts = useReceiptLines();
  const { until, left } = useExpiry();
  const tools = useReceiptTools(receipts.lines ?? []);
  const [receipt, setReceipt] = useState<{ line: ReceiptLine; of: Item | null } | null>(null);
  const [invoice, setInvoice] = useState<IssuedInvoice | null>(null);
  const all = mergeReceipts(shownHistory(history ?? [], advanced), receipts.lines ?? []);
  const kept = new Set(linesOf(all.map((r) => r.activity), pending));
  const merged = all.filter((r) => kept.has(r.activity));
  const shown = merged.map((r) => r.activity);
  // My invoices still waiting come after what waits on a receipt; the expired ones, in All, after the rest.
  const mine = invoicesShown(receipts.invoices, pending);
  const said = amountsSaid([...incoming, ...shown], mine.map((i) => i.amount_msat));
  const rows = merged.map((r, i) => ({ ...r, said: said[incoming.length + i] }));
  const invoiceRow = (i: IssuedInvoice) => (
    <InvoiceRow key={`invoice:${i.id}`} invoice={i} said={said[incoming.length + shown.length + mine.indexOf(i)]!} left={left(i.expiry, i.url)} open={i.state === "open" ? () => setInvoice(i) : undefined} />
  );
  const row = ({ key, activity: a, line, own, said: amount }: (typeof rows)[number]) => (
    <ActivityRow
      key={key}
      activity={a}
      said={amount}
      contact={names[keyOf(a)]}
      now={now}
      receipt={line}
      own={own}
      refund={line ? until(line.expiry, line.url) : undefined}
      // A bearer note waiting shows its code, to hand over or take back; a payment with a receipt, its receipt.
      open={line ? () => setReceipt({ line, of: own ? null : a }) : a.kind === "bearer" && a.state === "pending" ? () => setBearer(a.detail) : open(a)}
    />
  );
  return (
    <main class="page" data-testid="activity-page">
      <TopBar title="Activity" back={() => router.pop()}>
        {tools.buttons}
        {core.caps.stats ? (
          <button class="icon-button" aria-label="Stats" onClick={() => router.push({ page: "stats" })} data-testid="stats-open">
            <Icon name="stats" />
          </button>
        ) : null}
      </TopBar>
      <Segmented
        name="filter"
        label="Show"
        options={[
          { value: "all", label: ALL, testid: "filter-all" },
          { value: "pending", label: PENDING, testid: "filter-pending" },
        ]}
        chosen={pending ? "pending" : "all"}
        choose={(f) => setPending(f === "pending")}
      />
      <PullToLook>
        <div class="activity-list">
          {incoming.map((a, i) => (
            <ActivityRow key={`coming-${a.id}`} activity={a} said={said[i]} coming open={open(a)} now={now} />
          ))}
          {rows.filter(waiting).map(row)}
          {mine.filter((i) => i.state === "open").map(invoiceRow)}
          {rows.filter((r) => !waiting(r)).map(row)}
          {mine.filter((i) => i.state !== "open").map(invoiceRow)}
        </div>
        {history && !shown.length && !incoming.length && !mine.length ? <p class="empty start" data-testid="history-none">{pending ? "Nothing pending" : "Nothing yet"}</p> : null}
        {bearer ? <BearerLine id={bearer} close={() => setBearer(null)} /> : null}
        {tools.extras}
        {invoice ? <InvoiceSheet invoice={invoice} close={() => setInvoice(null)} /> : null}
        {receipt ? (
          <ReceiptSheet
            line={receipt.line}
            close={() => setReceipt(null)}
            changed={receipts.refresh}
            details={receipt.of && core.caps.details ? () => router.push({ page: "details", sub: keyOf(receipt.of!) }) : undefined}
          />
        ) : null}
      </PullToLook>
    </main>
  );
}
