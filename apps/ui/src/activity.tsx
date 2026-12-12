// What happened, after Android's History: the payments on their way first,
// then the history newest first, as one flat list; a line says what, whom, what
// for, when and how much, and opens its Details. Stats is an icon of the top
// bar. The row is shared with Home.

import { useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { PullToLook } from "./pull";
import { useContactNames } from "./contacts";
import { useDonees } from "./dust";
import { costOnly, day, keyOf, shownHistory, signOf } from "./everyday";
import { middle, msat, shortHost } from "./format";
import { Icon, type IconName } from "./icons";
import { BearerLine } from "./bearer";
import { Segmented, TopBar, Value } from "./parts";
import { useAdvanced } from "./prefs";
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
    refreshed: "Refreshing notes",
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

function glyph(a: Item, coming: boolean): IconName {
  if (a.state === "failed" && !coming && failedLineState(a) === "Failed") return "warning";
  if (coming) return "down";
  switch (a.kind) {
    case "lightning":
    case "invoice":
      return "bolt";
    case "swap":
    case "refreshed":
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

/**
 * One thing that happened, as Android's row: an icon in a circle, what it was,
 * then a line each for whom it was with, what it said it was for, the code it
 * was paid at and where it stands or its day, and the amount at the end.
 */
export function ActivityRow(props: { activity: Item; contact?: string | null; coming?: boolean; open?: () => void; now?: number }) {
  const a = props.activity;
  const coming = props.coming ?? false;
  const ended = !coming && a.state === "failed";
  const failedState = failedLineState(a);
  const failed = ended && failedState === "Failed";
  const under = coming || a.state === "pending";
  const sign = coming ? "+" : signOf(a.kind, a.state);
  // A bearer note says where it stands: Waiting, Taken, Taken back (Bearer.kt `bearerLineState`).
  const bearer = a.kind === "bearer" && !coming;
  const tone = failed ? "error" : under ? "quiet" : sign === "+" ? "primary" : a.kind === "swap" ? "secondary" : "quiet";
  // The amount is the text's own color unless it is incoming, failed or still under way (History.kt).
  const amountTone = failed ? "error" : under ? "quiet" : sign === "+" ? "primary" : "";
  const lines: { text: string; testid?: string; tone?: "error" | "pending" }[] = [];
  if (props.contact) lines.push({ text: `${a.kind === "sent" || a.kind === "dust_donation" ? "To" : "From"} ${props.contact}`, testid: "row-contact" });
  else if (a.kind === "dust_donation") lines.push({ text: `To ${shortHost(a.detail)}`, testid: "row-contact" });
  if (a.memo) lines.push({ text: a.memo, testid: "row-memo" });
  if (a.code) lines.push({ text: `To ${middle(a.code)}`, testid: "row-code" });
  if (ended) lines.push({ text: failedState, tone: failed ? "error" : undefined });
  else if (bearer) lines.push({ text: bearerLineState(a.state, a.detail), testid: under ? "pending" : "bearer-state", tone: under ? "pending" : undefined });
  else if (under) lines.push({ text: "Pending", testid: "pending", tone: "pending" });
  else if (a.at) lines.push({ text: day(a.at, props.now ?? Date.now() / 1000) });
  const body = (
    <>
      <span class={`activity-icon ${tone}`}>
        <Icon name={glyph(a, coming)} size={20} />
      </span>
      <span class="activity-text">
        <span class="activity-title">{bearer ? "Bearer note" : titleOf(a, coming)}</span>
        {lines.map((l) => (
          <span key={l.text} class={l.tone ? `activity-line ${l.tone}` : "activity-line"} data-testid={l.testid}>
            {l.text}
          </span>
        ))}
      </span>
      <span class={`activity-amount ${amountTone}`}>
        <Value value={costOnly(a.kind) ? refreshCost(a.fee_msat, failed) : `${sign}${msat(a.amount_msat)}`} />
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

/** The filters of Activity: everything, or what is still pending (History.kt `ALL`, `PENDING`). */
export const ALL = "All";
export const PENDING = "Pending";

/** The lines to list: all, or with `pending` only those still pending, bearer notes waiting among them (History.kt `lines`). */
export const linesOf = (lines: Item[], pending: boolean): Item[] => lines.filter((a) => !pending || a.state === "pending");

/** Where a bearer note stands, in a word, on its line: Waiting, Taken, Taken back (`detail` is the core's `taken back` once it was). */
export function bearerLineState(state: Item["state"], detail: string): string {
  return state === "pending" ? "Waiting" : state === "failed" ? "Failed" : detail === "taken back" ? "Taken back" : "Taken";
}

export function Activity() {
  const core = useCore();
  const router = useRouter();
  const state = useHostState();
  const history = useAnswer<Item[]>("history");
  const incoming = state?.incoming ?? [];
  const names = { ...useContactNames(history), ...useDonees(history) };
  const now = Date.now() / 1000;
  const open = core.caps.details ? (a: Item) => () => router.push({ page: "details", sub: keyOf(a) }) : () => undefined;
  const [advanced] = useAdvanced();
  const [pending, setPending] = useState(false);
  const [bearer, setBearer] = useState<string | null>(null);
  const shown = linesOf(shownHistory(history ?? [], advanced), pending);
  return (
    <main class="page" data-testid="activity-page">
      <TopBar title="Activity" back={() => router.pop()}>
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
          {incoming.map((a) => (
            <ActivityRow key={`coming-${a.id}`} activity={a} coming open={open(a)} now={now} />
          ))}
          {shown.map((a) => (
            <ActivityRow
              key={keyOf(a)}
              activity={a}
              contact={names[keyOf(a)]}
              now={now}
              // A bearer note waiting shows its code, to hand over or take back.
              open={a.kind === "bearer" && a.state === "pending" ? () => setBearer(a.detail) : open(a)}
            />
          ))}
        </div>
        {history && !shown.length && !incoming.length ? <p class="empty start" data-testid="history-none">{pending ? "Nothing pending" : "Nothing yet"}</p> : null}
        {bearer ? <BearerLine id={bearer} close={() => setBearer(null)} /> : null}
      </PullToLook>
    </main>
  );
}
