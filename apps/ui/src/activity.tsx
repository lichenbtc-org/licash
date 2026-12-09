// What happened, after Android's History: the payments on their way first,
// then the history newest first, cut into days; a line says what, whom, what
// for, when and how much, and opens its Details. Stats is an icon of the top
// bar. The row is shared with Home.

import { useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { PullToLook } from "./pull";
import { useContactNames } from "./contacts";
import { costOnly, groupByDay, keyOf, shownHistory, signOf, timeOf } from "./everyday";
import { middle, msat } from "./format";
import { Icon, type IconName } from "./icons";
import { BearerLine } from "./bearer";
import { Entry, Group, Segmented, TopBar } from "./parts";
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
    optimized: "Keeping notes in shape",
    closed: "Contract closed",
    sent_onchain: "Sent onchain",
    bearer: "Bearer note",
    sent_to_self: "Paid to yourself",
  };
  return words[a.kind];
}

function glyph(a: Item, coming: boolean): IconName {
  if (a.state === "failed" && !coming) return "warning";
  if (coming) return "down";
  switch (a.kind) {
    case "lightning":
    case "invoice":
      return "bolt";
    case "swap":
    case "optimized":
    case "sent_to_self":
      return "swap";
    case "contract":
    case "closed":
      return "shield";
    case "sent":
    case "payout":
    case "sent_onchain":
    case "bearer":
      return "up";
    default:
      return "down";
  }
}

/** What an optimization or a payment to oneself cost, said as Android says it. */
export function optimizationCost(fee: number, failed: boolean): string {
  return failed ? "Not charged" : fee === 0 ? "Free" : `Fee ${msat(fee)}`;
}

/**
 * One thing that happened: what it was, whom it was with, what it said it was
 * for, the code it was paid at, where it stands or when, and the amount at the end.
 */
export function ActivityRow(props: { activity: Item; contact?: string | null; coming?: boolean; open?: () => void; now?: number }) {
  const a = props.activity;
  const coming = props.coming ?? false;
  const failed = !coming && a.state === "failed";
  const under = coming || a.state === "pending";
  const sign = coming ? "+" : signOf(a.kind);
  const who = props.contact ? `${a.kind === "sent" ? "To" : "From"} ${props.contact}` : "";
  // A bearer note says where it stands: Waiting, Taken, Taken back (Bearer.kt `bearerLineState`).
  const bearer = a.kind === "bearer" && !coming;
  const when = failed ? "Failed" : bearer ? bearerLineState(a.state, a.detail) : under ? "Pending" : a.at ? timeOf(a.at) : "";
  const sub = [who, a.memo ?? "", a.code ? `To ${middle(a.code)}` : "", when].filter(Boolean);
  return (
    <Entry
      title={bearer ? "Bearer note" : titleOf(a, coming)}
      sub={sub.join(" · ")}
      icon={glyph(a, coming)}
      tone={failed ? "error" : sign === "+" && !under ? "primary" : a.kind === "swap" ? "secondary" : "secondary"}
      value={costOnly(a.kind) ? optimizationCost(a.fee_msat, failed) : `${sign}${msat(a.amount_msat)}`}
      onClick={props.open}
      testid="activity"
    />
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
  const names = useContactNames(history);
  const now = Date.now() / 1000;
  const open = core.caps.details ? (a: Item) => () => router.push({ page: "details", sub: keyOf(a) }) : () => undefined;
  const [advanced] = useAdvanced();
  const [pending, setPending] = useState(false);
  const [bearer, setBearer] = useState<string | null>(null);
  const shown = linesOf(shownHistory(history ?? [], advanced), pending);
  const days = groupByDay(shown, now);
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
        {incoming.length ? (
          <Group title="On their way">
            {incoming.map((a) => (
              <ActivityRow key={`coming-${a.id}`} activity={a} coming open={open(a)} />
            ))}
          </Group>
        ) : null}
        {days.map((day) => (
          <Group key={day.label} title={day.label}>
            {day.items.map((a) => (
              <ActivityRow
                key={keyOf(a)}
                activity={a}
                contact={names[keyOf(a)]}
                // A bearer note waiting shows its code, to hand over or take back.
                open={a.kind === "bearer" && a.state === "pending" ? () => setBearer(a.detail) : open(a)}
              />
            ))}
          </Group>
        ))}
        {history && !shown.length && !incoming.length ? <p class="empty start" data-testid="history-none">{pending ? "Nothing pending" : "Nothing yet"}</p> : null}
        {bearer ? <BearerLine id={bearer} close={() => setBearer(null)} /> : null}
      </PullToLook>
    </main>
  );
}
