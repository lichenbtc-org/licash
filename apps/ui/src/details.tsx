// One line of the history on its own, after Android's Details.kt: its amount
// and where it stands, what it cost, where it went or came from and when;
// for a payout, its steps; in advanced mode everything known of it. Reads
// `details`, `notes_of` and `handover` of the host.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { titleOf, refreshCost } from "./activity";
import { SaveContact, useContactNames } from "./contacts";
import { useDonees } from "./dust";
import { failureOf } from "./core";
import { ShowBearer } from "./bearer";
import { costOnly, keyOf, paidOut, signOf } from "./everyday";
import { EXPORT_DETAILS_MEANS, activityJson, exportName } from "./details-export";
import { ExplorerLink } from "./explorer";
import { canShare, saveFile, shareFile, toBase64 } from "./files";
import { FeeLine } from "./fee-sheet";
import { NotesFlow } from "./notes-flow-view";
import { notesTo } from "./notes-flow";
import { atBlock } from "./vault-logic";
import { breakdown, payoutFee, recordedFee, swapFee, type FeeBreakdown } from "./fees";
import { HandoverActions } from "./handover";
import { explorerLink } from "./send-logic";
import { digits, middle, msat, msatDigits, msatGroup, sat, shortHost } from "./format";
import { useAdvanced } from "./prefs";
import { Button, Copy, Entry, Group, Host, Line, More, Problem, Say, Sheet, Step, TopBar, Value } from "./parts";
import { useRouter } from "./router";
import { SpeedUpSheet } from "./speed-up";
import { canSpeedUp } from "./speed-up-logic";
import type { Activity, Contract, Details, NotesOf, PayoutSteps } from "./types";

/** How long `blocks` take, `secs` each, as a clock says it: `6 days`. Never a block's height. */
export function blocksSpan(blocks: number, secs = 600): string {
  const seconds = blocks * secs;
  const minutes = Math.floor((seconds + 30) / 60);
  const hours = Math.floor((seconds + 1800) / 3600);
  const days = Math.floor((seconds + 43_200) / 86_400);
  if (blocks <= 0) return "now";
  if (seconds < 60) return `${seconds} sec`;
  if (seconds < 3600) return `${minutes} min`;
  if (hours < 48) return hours === 1 ? "1 hour" : `${hours} hours`;
  return `${days} days`;
}

/** Where a failed move stands: what came back, or when its coin does (Details.kt `failedMove`). */
const failedMove = (d: Extract<Details, { type: "moved" }>, secs: number): string => {
  if (d.came_back !== null) {
    const lost = Math.max(0, (d.pays ?? d.came_back) + (d.payment?.fee ?? 0) - d.came_back);
    return `Came back: ${sat(d.came_back)}${lost > 0 ? ` (${sat(lost)} in network fees)` : ""}`;
  }
  if (d.payment === null) return "Not added. Nothing was taken.";
  if (d.refund !== null || !d.refund_blocks) return "Not added. Your money comes back by itself.";
  return `Not added. Your money comes back by itself in about ${blocksSpan(d.refund_blocks, secs)}.`;
};

const notPaid = (blocks: number | null, secs: number) =>
  !blocks ? "Not paid. Your money comes back by itself." : `Not paid. Your money comes back by itself in about ${blocksSpan(blocks, secs)}.`;

const confirming = (secs: number) => `Confirming, about ${blocksSpan(1, secs)}`;

/** Where it stands, in a few words: what a newcomer asks of a payment, not how it is made. */
export function statusOf(a: Activity, coming: boolean, d: Details | null, secs = 600): string {
  if (coming) return confirming(secs);
  if (a.state === "failed") {
    if (d?.type === "payout") return `${a.detail}. ${d.progress.lock === "locked" ? "Your money comes back by itself." : d.progress.lock === "refused" ? "Your money stays set aside until it is recovered." : "Nothing was taken."}`;
    if (d?.type === "swap") return `${a.detail}. ${d.lock === null ? "Nothing was taken." : "Your money comes back by itself."}`;
    if (a.kind === "dust_donation") return "Not donated";
    if (d?.type === "contract" && d.funding === null) return `${a.detail}. Nothing was taken.`;
    if (d?.type === "moved") return failedMove(d, secs);
    return a.detail;
  }
  if (a.state === "pending" && d?.type === "lightning" && d.failure !== null) return notPaid(d.refund_blocks, secs);
  const done = a.state === "done";
  switch (d?.type) {
    case "payout":
      return done ? "Arrived" : d.progress.claim !== null ? `Sent. ${confirming(secs)}` : "On its way";
    case "swap":
      return done ? "Done" : "Moving";
    case "moved": {
      if (done) return "In your balance";
      if (!d.payment) return "Waiting for its payment";
      const left = (d.depth ?? 1) - d.payment.confirmations;
      if (left > 0) return `Confirming, about ${blocksSpan(left, secs)}`;
      return d.waiting ? "Waiting on the hub" : "Almost there";
    }
    case "coin":
      return d.sent_by ? "Sent onchain" : d.moving !== null ? "Being added to your balance" : d.contract ? "Spent on a contract" : "Yours, onchain";
    case "sent_onchain":
      return done ? "Arrived" : `Sent. ${confirming(secs)}`;
    case "invoice":
      return done ? "In your balance" : "Paid, arriving";
    case "contract":
      return done ? "Set up" : d.funding === null ? "Being set up" : confirming(secs);
    default:
      return a.state === "pending" ? "Under way" : a.kind === "dust_donation" ? "Donated" : paidOut(a.kind) ? "Paid" : "Received";
  }
}

/** A step of a coin moving to Licash, as the timeline draws it (Details.kt `MoveStep`). */
export interface MoveStep {
  mark: "done" | "now" | "next" | "failed";
  title: string;
  detail: string | null;
}

/**
 * The steps of bitcoin moving into the balance, from what the wallet knows of it: its coin's
 * transaction seen, confirmed as many blocks as the hub or provider waits for, then added.
 * Failed: the last step says so, told given back if its coin was returned onchain (Details.kt `moveSteps`).
 */
export function moveSteps(state: Activity["state"], move: Extract<Details, { type: "moved" }>): MoveStep[] {
  const failed = state === "failed";
  const done = state === "done";
  const paid = move.payment;
  const depth = move.depth;
  const seen = paid?.confirmations ?? 0;
  const confirmed = done || (!!paid && seen >= (depth ?? 1));
  return [
    {
      mark: paid || done ? "done" : failed ? "failed" : "now",
      title: paid || done ? "Coin sent" : "Sending the coin",
      detail: !paid && !done && !failed ? "Waiting for its transaction" : null,
    },
    {
      mark: confirmed ? "done" : failed || !paid ? "next" : "now",
      title: "Confirmed",
      detail: !confirmed && paid && !failed && depth !== null ? `${seen} of ${depth}` : null,
    },
    {
      mark: done ? "done" : failed ? "failed" : !confirmed ? "next" : "now",
      title: done ? "Added to your balance" : failed ? (move.refund ? "Given back onchain" : "Not added") : "Adding to your balance",
      detail: null,
    },
  ];
}

/** Bitcoin moving to Licash, step by step: the same timeline as a cash-out's. */
function MoveTimeline(props: { activity: Activity; move: Extract<Details, { type: "moved" }> }) {
  const steps = moveSteps(props.activity.state, props.move);
  return (
    <div class="timeline" data-testid="move-steps">
      {steps.map((step, i) => (
        <Step key={step.title} mark={step.mark} title={step.title} detail={step.detail ?? undefined} last={i === steps.length - 1} />
      ))}
    </div>
  );
}

/** What a payout under way needs of its owner, if anything: the app open before its time runs out. */
export function needsOf(a: Activity, p: PayoutSteps, advanced: boolean, secs = 600): string | null {
  const by = p.claim_by;
  if (by === null || a.state !== "pending" || p.claim !== null) return null;
  const block = advanced ? ` (block ${by})` : "";
  if (p.tip === 0) return `Keep the app open to finish it${block}`;
  if (p.tip > by) return `Too late to finish${block}: your money comes back by itself`;
  return `Open the app within ${blocksSpan(by - p.tip, secs)} to finish it${block}`;
}

/** How a finished payout's numbers stand against its quote: confirmed (maybe reduced by a rise of the mining fee) or only the quote. */
export interface PayoutSettlement {
  /** The numbers shown are the quote; what was finally paid is not known. */
  quoted: boolean;
  /** msat sent less than quoted, for a confirmed payout. */
  reducedMsat: number;
  quotedAmount: number | null;
  quotedClaimFee: number | null;
}

/** A done payout's settlement, null for one pending or failed (those say nothing of it). A host that does not say it is confirmed leaves it unknown. */
export function payoutSettlement(a: Activity, d: Extract<Details, { type: "payout" }>): PayoutSettlement | null {
  if (a.state !== "done") return null;
  const quotedAmount = d.quoted_amount ?? null;
  const quotedClaimFee = d.quoted_claim_fee ?? null;
  if (d.settlement_known !== true) return { quoted: true, reducedMsat: 0, quotedAmount, quotedClaimFee };
  const reducedMsat = quotedAmount === null ? 0 : Math.max(0, quotedAmount * 1000 - a.amount_msat);
  return { quoted: false, reducedMsat, quotedAmount, quotedClaimFee };
}

const UNKNOWN_SETTLEMENT = "Quoted, actual unknown. The amount and fees are what was quoted; the final ones were not reported to this app.";

/** Why a payout paid less than it was quoted to: the mining fee of its claim rose. */
export function reducedWords(s: PayoutSettlement, claimFee: number): string {
  const claim = s.quotedClaimFee === null ? "" : ` Mining fee: ${sat(s.quotedClaimFee)} quoted, ${sat(claimFee)} paid.`;
  return `The mining fee rose after the quote, so ${msat(s.reducedMsat)} less was sent than quoted.${claim}`;
}

const at = (seconds: number) => new Date(seconds * 1000).toLocaleString("en-US", { dateStyle: "medium", timeStyle: "short" });
const shorten = (address: string) => (address.length <= 20 ? address : `${address.slice(0, 10)}…${address.slice(-8)}`);

/** A fee line: its amount and its share of what it is charged on; a tap opens what it is made of. */
function Fee(props: { label: string; fee: number; of: number; said?: string; parts?: FeeBreakdown; testid?: string }) {
  return <FeeLine label={props.label} fee={props.fee} amount={props.of} value={props.fee > 0 ? (props.said ?? msat(props.fee)) : "None"} parts={props.parts ?? recordedFee(props.of, props.fee)} testid={props.testid ?? "fee"} />;
}

export function DetailsPage() {
  const core = useCore();
  const router = useRouter();
  const state = useHostState();
  const [advanced] = useAdvanced();
  const sub = router.route.sub ?? "";
  const kind = sub.slice(0, sub.indexOf(":"));
  const id = sub.slice(sub.indexOf(":") + 1);
  const history = useAnswer<Activity[]>("history");
  const coming = state?.incoming.find((a) => a.id === id) ?? null;
  const activity = coming ?? history?.find((a) => a.kind === kind && a.id === id) ?? null;
  const names = { ...useContactNames(activity ? [activity] : null), ...useDonees(activity ? [activity] : null) };
  const [details, setDetails] = useState<Details | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const notes = useAnswer<NotesOf>("notes_of", { kind, id });
  const contracts = useAnswer<Contract[]>("contracts");
  const contract = kind === "contract" ? (contracts?.find((c) => c.id === id) ?? null) : null;
  const revision = state?.revision ?? -1;
  const [exporting, setExporting] = useState(false);
  const [speeding, setSpeeding] = useState(false);
  useEffect(() => {
    let current = true;
    core.call<Details>("details", { kind, id }).then(
      (d) => current && (setDetails(d), setFailure(null)),
      (e) => current && setFailure(failureOf(e).message),
    );
    return () => {
      current = false;
    };
  }, [core, kind, id, revision]);

  const back = () => router.pop();
  if (!activity) {
    return (
      <main class="page" data-testid="details">
        <TopBar title="Payment" back={back} />
        {history ? <p class="empty">Not found</p> : null}
      </main>
    );
  }
  const secs = state?.network === "mutinynet" ? 30 : 600;
  // The chain's height as the wallet reads it, or a payout's own from its progress.
  const tip = Math.max(state?.scan?.height ?? 0, details?.type === "payout" ? details.progress.tip : 0);
  const isComing = coming !== null;
  const failed = activity.state === "failed";
  const sign = isComing ? "+" : signOf(activity.kind, activity.state);
  const needs = details?.type === "payout" ? needsOf(activity, details.progress, advanced, secs) : null;
  const amountQuoted = details?.type === "payout" && payoutSettlement(activity, details)?.quoted === true;
  const contact = names[keyOf(activity)];
  const noted = activity.kind === "sent" || activity.kind === "received";
  // The transaction it is, as Android links it: its own coin, else a payout's claim or the provider's coin, else a vault's funding.
  const txid =
    details?.type === "moved" ? details.payment?.txid : details?.type === "coin" ? details.tx.txid : details?.type === "sent_onchain" ? details.tx.txid : details?.type === "payout" ? (details.progress.claim ?? details.progress.coin) : details?.type === "contract" ? details.funding : null;
  const explorer = txid ? explorerLink(state?.network ?? null, txid) : null;
  // A coin that was sent: the line of its sending opens, if the history has it, else its transaction is linked.
  const sentBy = details?.type === "coin" ? (details.sent_by ?? null) : null;
  const sentLine = sentBy ? (history?.find((h) => h.kind === "sent_onchain" && h.id === sentBy) ?? null) : null;
  const sentIn = sentLine ? { open: () => router.push({ page: "details", sub: keyOf(sentLine) }) } : null;
  const sentLink = sentBy && !sentLine ? explorerLink(state?.network ?? null, sentBy) : null;
  return (
    <main class="page" data-testid="details">
      <TopBar title={titleOf(activity, isComing)} back={back} />
      <div class="figures heading" data-testid="amount">
        {costOnly(activity.kind) ? (
          <span class="figure-number small">
            <Value value={refreshCost(activity.fee_msat, failed)} />
          </span>
        ) : (
          <>
            <span class="figure-number">
              <Value value={`${sign}${msatDigits(activity.amount_msat)}`} />
            </span>
            <span class="figure-unit">{amountQuoted ? " sat, quoted" : " sat"}</span>
          </>
        )}
      </div>
      <p class={failed ? "state failed" : "state"} data-testid="state">
        {statusOf(activity, isComing, details, secs)}
      </p>
      {needs ? <p class="needs" data-testid="needs">{needs}</p> : null}
      {failure ? <Problem title="Couldn't read it" failure={failure} /> : null}
      {details?.type === "moved" ? <MoveTimeline activity={activity} move={details} /> : null}
      <Group>
        <Summary activity={activity} details={details} contract={contract} contact={contact} advanced={advanced} notes={notes} noted={noted} explorer={explorer} sentIn={sentIn} sentLink={sentLink} />
      </Group>
      {activity.kind === "received" && activity.from && core.caps.contacts ? <SaveContact code={activity.from} payer /> : null}
      {activity.kind === "sent" && activity.state === "done" && core.caps.details ? <HandOver id={activity.id} /> : null}
      {!isComing && canSpeedUp(activity) ? <Button label="Speed up" kind="quiet" onClick={() => setSpeeding(true)} testid="speed-up" /> : null}
      {speeding ? <SpeedUpSheet activity={activity} close={() => setSpeeding(false)} done={back} /> : null}
      {details?.type === "payout" ? (
        <More label="Steps">
          <PayoutTimeline activity={activity} payout={details} secs={secs} />
        </More>
      ) : null}
      {advanced && notes && (notes.spent.length > 0 || notes.made.length > 0) ? (
        <More label="Notes">
          <NotesFlow activity={activity} notes={notes} />
          <NotesBreakdown notes={notes} kind={activity.kind} />
        </More>
      ) : null}
      {exporting ? (
        <Sheet title="Export as JSON" close={() => setExporting(false)}>
          <Say text={EXPORT_DETAILS_MEANS} />
          <Button
            label="Export"
            onClick={() => {
              saveFile(exportName(activity), toBase64(new TextEncoder().encode(activityJson(activity, details, notes))), "application/json");
              setExporting(false);
            }}
            testid="export-details-confirm"
          />
          {canShare() ? (
            <Button
              label="Share"
              kind="quiet"
              onClick={() => {
                void shareFile(exportName(activity), toBase64(new TextEncoder().encode(activityJson(activity, details, notes))), "application/json");
                setExporting(false);
              }}
              testid="export-details-share"
            />
          ) : null}
        </Sheet>
      ) : null}
      {advanced ? (
        <More label="Advanced">
          <Technical activity={activity} details={details} tip={tip} secs={secs} />
          <Group>
            <Entry title="Export as JSON" sub="Everything known of it, for debugging" onClick={() => setExporting(true)} testid="export-details" />
          </Group>
        </More>
      ) : null}
    </main>
  );
}

/** What it cost, where it went or came from, and when: its amount is above. */
function Summary(props: { activity: Activity; details: Details | null; contract?: Contract | null; contact?: string; advanced: boolean; notes: NotesOf | null; noted: boolean; explorer: string | null; sentIn?: { open: (() => void) | null } | null; sentLink?: string | null }) {
  const { activity: a, details: d, advanced } = props;
  const failed = a.state === "failed";
  // The fee and the total, read against each other: to the same decimals (Details.kt).
  const costs = (parts: FeeBreakdown = recordedFee(a.amount_msat, a.fee_msat), fee = a.fee_msat, quoted = false) => {
    if (failed) return null;
    const [said, total] = msatGroup([fee, a.amount_msat + fee]) as [string, string];
    return (
      <>
        <Fee label={quoted ? "Fee, quoted" : "Fee"} fee={fee} of={a.amount_msat} said={said} parts={parts} testid="fee" />
        {fee > 0 ? <Line label={quoted ? "Total, quoted" : "Total"} value={total} testid="total" /> : null}
      </>
    );
  };
  const hub = (label: string, url: string, testid?: string) => <Line label={label} value={<Host url={url} />} testid={testid} />;
  let rows: preact.ComponentChildren = null;
  if (a.kind === "closed") {
    rows = (
      <>
        <Line label="From" value={`Contract at ${a.detail}`} />
        <Line label="To" value="Onchain" />
      </>
    );
  } else {
    switch (d?.type) {
      case "moved":
        rows = (
          <>
            <Fee label={d.provider ? "Provider fee" : "Hub fee"} fee={a.fee_msat} of={a.amount_msat} parts={recordedFee(a.amount_msat, a.fee_msat, [[d.provider ? "Provider" : "Hub", a.fee_msat]])} testid={d.provider ? "fee-provider" : "fee-hub"} />
            {d.payment?.fee ? (
              <Fee
                label="Network fee"
                fee={d.payment.fee * 1000}
                of={a.amount_msat}
                parts={breakdown(a.amount_msat, d.payment.fee * 1000, {
                  components: [["Bitcoin network", d.payment.fee * 1000]],
                  explanation: "Fee of the full funding transaction. It is not a per-deposit allocation or a hub fee.",
                })}
                testid="fee-network"
              />
            ) : null}
            {hub("At", d.hub)}
            {d.provider ? <Line label="Through" value={<Host url={d.provider} />} testid="through" /> : null}
          </>
        );
        break;
      case "coin":
        rows = (
          <>
            <Line label="From" value={d.change ? "Your own change" : "Onchain"} />
            {/* A coin that was sent: the line of its sending, if the history has it, else its transaction. */}
            {d.sent_by && props.sentIn ? <Entry title="Sent in" sub={middle(d.sent_by)} onClick={props.sentIn.open ?? undefined} testid="sent-in" /> : null}
            {d.sent_by && !props.sentIn && props.sentLink ? <ExplorerLink label="Sent in" url={props.sentLink} testid="sent-in" /> : null}
          </>
        );
        break;
      // A coin sent whole: where, and what the miners took of the coin.
      case "sent_onchain":
        rows = (
          <>
            <Line label="To" value={shorten(d.to)} testid="to" />
            <Fee label="Network fee" fee={a.fee_msat} of={a.amount_msat + a.fee_msat} testid="fee-network" />
          </>
        );
        break;
      case "lightning":
        rows = (
          <>
            {failed ? <Fee label="Refund fee" fee={a.fee_msat} of={a.amount_msat} testid="refund-fee" /> : costs()}
            {a.to ? <Line label="To" value={a.to} testid="to" /> : null}
            {hub("From", d.hub)}
            <Line label="Through" value={<Host url={d.provider} />} testid="through" />
          </>
        );
        break;
      case "payout": {
        const settled = payoutSettlement(a, d);
        rows = (
          <>
            {costs(payoutFee(a.amount_msat, a.fee_msat, d.lock_fee_msat, d.provider_fee_msat, d.claim_fee * 1000, settled?.quoted ?? false), a.fee_msat, settled?.quoted ?? false)}
            {settled?.quoted ? <Say text={UNKNOWN_SETTLEMENT} /> : null}
            {settled && !settled.quoted && settled.reducedMsat > 0 && settled.quotedAmount !== null ? (
              <>
                <Line label="Quoted amount" value={sat(settled.quotedAmount)} testid="payout-quoted" />
                <Say text={reducedWords(settled, d.claim_fee)} />
              </>
            ) : null}
            <Line label="To" value={shorten(d.address)} testid="to" />
            {hub("From", d.hub)}
            {advanced ? <Line label="Through" value={<Host url={d.provider} />} /> : null}
          </>
        );
        break;
      }
      case "invoice": {
        const asks = d.asks_msat !== null && d.asks_msat > a.amount_msat ? d.asks_msat - a.amount_msat : 0;
        rows = (
          <>
            {asks ? <Fee label="Fee" fee={asks} of={a.amount_msat} parts={recordedFee(a.amount_msat, asks)} testid="payer-fee" /> : null}
            {hub("At", d.hub)}
          </>
        );
        break;
      }
      // Its amount above is what it cost: its reserve stays hers, and her part of the coin is in her balance (Details.kt).
      case "contract":
        rows = (
          <>
            {props.contract?.reserve ? <Line label="Reserve, stays yours" value={sat(props.contract.reserve)} testid="contract-reserve" /> : null}
            {props.contract && props.contract.funded > 0 ? <Line label="Into your balance" value={sat(props.contract.funded)} testid="contract-into" /> : null}
            <Line label="Paid from" value="Onchain" testid="paid-from" />
            {hub("At", d.hub, "at")}
          </>
        );
        break;
      case "swap":
        rows = (
          <>
            {costs(swapFee(a.amount_msat, a.fee_msat, d.lock_fee_msat, d.provider_fee_msat))}
            {hub("From", d.from)}
            {hub("To", d.to)}
            {advanced ? <Line label="Through" value={<Host url={d.provider} />} /> : null}
          </>
        );
        break;
      default:
        if (a.kind === "dust_donation") {
          rows = (
            <>
              <Line label="To" value={props.contact ?? shortHost(a.detail)} testid="dust-to" />
              <Line label="Fee" value={msat(0)} testid="fee" />
            </>
          );
        } else if (a.kind === "sent" || a.kind === "bearer" || a.kind === "sent_to_self") {
          rows = (
            <>
              {costs()}
              {d?.type === "notes" ? hub("From", d.hub) : null}
              {a.kind === "bearer" && a.state === "pending" ? <ShowBearer id={a.detail} /> : null}
            </>
          );
        } else {
          rows = (
            <>
              {/* A received line says what came, its fee beside it; the balance rose by the one less the other (everyday.ts `netOf`). */}
              {a.kind === "received" && !failed && a.fee_msat > 0 ? <Fee label="Fee" fee={a.fee_msat} of={a.amount_msat} testid="fee" /> : null}
              {d?.type === "notes" ? hub("At", d.hub) : null}
              {a.kind === "refreshed" || a.kind === "hub_backup" ? (
                <>
                  {advanced && !failed && props.notes ? <Line label="Notes" value={`${props.notes.spent.length} in, ${props.notes.made.length} out`} testid="refreshed-notes" /> : null}
                  <p class="say">
                    {a.kind === "refreshed"
                      ? "Notes their hub knew the amount of, paid to this wallet again so that the hub no longer knows it."
                      : "The price this hub asks to keep part of this wallet's encrypted backup, which only the recovery words open, and its fee for the payment."}
                  </p>
                </>
              ) : null}
            </>
          );
        }
    }
  }
  return (
    <>
      {rows}
      {props.contact && a.kind === "sent" ? <Line label="To" value={props.contact} testid="contact" /> : null}
      {a.memo ? <Line label={props.noted ? "Note" : "Memo"} value={a.memo} testid="memo" /> : null}
      {a.code ? (
        <>
          <Line label="To" value={<span title={a.code}>{middle(a.code)}</span>} testid="code" />
          {a.fee_msat > 0 ? <Fee label="Fee to move it to your balance" fee={a.fee_msat} of={a.amount_msat} parts={breakdown(a.amount_msat, a.fee_msat)} testid="move-fee" /> : null}
        </>
      ) : null}
      {advanced && d?.type === "coin" ? <Line label="Confirmations" value={`${d.tx.confirmations}`} /> : null}
      {a.at ? <Line label="Date" value={at(a.at)} testid="date" /> : null}
      {props.explorer ? <ExplorerLink label="View onchain" url={props.explorer} testid="explorer" /> : null}
    </>
  );
}

/** The payment of a sent line, to hand its payee again should they not have it. */
function HandOver(props: { id: string }) {
  const core = useCore();
  const [text, setText] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const show = async () => {
    try {
      setText(await core.call<string>("handover", { id: props.id }));
      setFailure(null);
    } catch (e) {
      setFailure(failureOf(e).message);
    }
  };
  return (
    <div class="stack">
      {text === null ? <Button label="Hand over again" kind="quiet" onClick={show} testid="hand-over" /> : null}
      {text !== null ? (
        <Group title="Hand this to the payee">
          <div class="stack">
            <Copy text={text} testid="handover" />
            <HandoverActions id={props.id} text={text} />
          </div>
        </Group>
      ) : null}
      {failure ? <Problem title="Couldn't read it" failure={failure} /> : null}
    </div>
  );
}

/** Each step of a payout: its notes set aside, the provider's coin, its confirmation, the claim, its arrival. */
function PayoutTimeline(props: { activity: Activity; payout: Extract<Details, { type: "payout" }>; secs: number }) {
  const { activity: a, payout } = props;
  const p = payout.progress;
  const failed = a.state === "failed";
  const done = a.state === "done";
  const coin = p.coin ?? payout.coin;
  const claim = p.claim ?? payout.claim;
  const coinConfirmed = p.coin_height !== null;
  const depthOf = (height: number | null) => (height !== null && p.tip >= height ? p.tip - height + 1 : 0);
  const now = (ok: boolean) => (failed ? "next" : ok ? "now" : "next");
  const lock = ((): ["done" | "now" | "next", string] => {
    // The hub is named, as Android names it (Details.kt `PayoutTimeline`).
    const where = shortHost(payout.hub);
    switch (p.lock) {
      case null:
        return [failed ? "next" : "now", `Locking them at ${where}`];
      case "requested":
        return [failed ? "next" : "now", `Waiting for ${where} to certify the lock`];
      case "locked":
        return ["done", `At ${where}. The provider gets them only once you claim its coin; else they come back to you after block ${p.lock_expiry ?? "?"}.`];
      case "paid":
        return ["done", `Paid to the provider at ${where}`];
      case "refunded":
        return ["next", `Given back to you at ${where}`];
      case "abandoned":
        return ["next", "Never made: your notes stayed yours"];
      case "refused":
        return ["next", `Refused by ${where}; funds stay reserved until recovered`];
      case "voided":
        return ["next", `Refused by ${where}; refunded`];
    }
    return ["next", where];
  })();
  return (
    <div class="timeline" data-testid="payout-steps">
      <Step mark={lock[0]} title="Set aside" detail={lock[1]} />
      <Step mark={coin ? "done" : now(p.lock === "locked")} title="Coin ready onchain" detail={coin ? `Transaction ${middle(coin)}${p.timeout !== null ? `, yours to claim before block ${p.timeout}` : ""}` : undefined} />
      <Step
        mark={coinConfirmed ? "done" : failed || !coin ? "next" : "now"}
        title="Confirmed"
        detail={coinConfirmed ? (p.coin_height !== null ? `In block ${digits(p.coin_height)}` : undefined) : coin && !failed ? `About ${blocksSpan(1, props.secs)}` : undefined}
      />
      <Step mark={claim ? "done" : failed || !coinConfirmed ? "next" : "now"} title="Sent to the address" detail={claim ? `Transaction ${middle(claim)}` : coinConfirmed && !failed ? "Claiming it" : undefined} />
      <Step
        mark={done ? "done" : failed || !claim ? "next" : "now"}
        title="Arrived"
        detail={done ? (p.claim_height !== null ? `In block ${digits(p.claim_height)}` : undefined) : p.claim_height !== null ? `${depthOf(p.claim_height)} of ${p.depth} confirmations` : claim && !failed ? `About ${blocksSpan(1, props.secs)}` : undefined}
        last
      />
    </div>
  );
}

/** What each part of a payment spent in notes paid, and the notes it spent and made, the largest first (Android's notes breakdown). */
const PAID_TO: Record<string, string> = { itself: "Your own notes", hub: "Hub fee", kept: "Kept by you" };

function NotesBreakdown(props: { notes: NotesOf; kind: Activity["kind"] }) {
  const { spent, made, paid } = props.notes;
  const notes = (title: string, list: NotesOf["spent"], testid: string) => {
    const said = msatGroup(list.map((n) => n.amount_msat));
    return list.length ? (
      <Group title={`${title} (${list.length})`}>
        {list.map((n, i) => (
          <Line key={n.id} label={<Host url={n.hub} />} value={said[i]!} testid={testid} />
        ))}
      </Group>
    ) : null;
  };
  const paidSaid = msatGroup(paid.map((p) => p.amount_msat));
  return (
    <div class="stack" data-testid="notes-breakdown">
      {notes("Notes spent", spent, "note-spent")}
      {notes("Notes made", made, "note-made")}
      {paid.length ? (
        <Group title="What they paid">
          {paid.map((p, i) => (
            <Line key={i} label={p.to === "payee" ? notesTo(props.kind, p.to) : (PAID_TO[p.to] ?? p.to)} value={paidSaid[i]!} testid="note-paid" />
          ))}
        </Group>
      ) : null}
    </div>
  );
}

/** Everything known of it, in advanced mode: a tap copies a value. */
function Technical(props: { activity: Activity; details: Details | null; tip: number; secs: number }) {
  const { activity: a, details: d } = props;
  const facts: [string, string | number | null][] = [];
  // Each timelock as its block, about when it comes and how long until then, from the tip the wallet reads (Details.kt `Technical`).
  const now = Date.now() / 1000;
  const lock = (height: number | null | undefined): string | null => (height === null || height === undefined ? null : atBlock(height, props.tip, props.secs, now));
  switch (d?.type) {
    case "notes":
      facts.push(["Payment", a.id], ["Hub", d.hub]);
      break;
    case "moved":
      facts.push(["Deposit hash", d.hash], ["Hub", d.hub], ["Address", d.address], ["Pays", d.pays === null ? null : sat(d.pays)], ["Transaction", d.payment?.txid ?? null], ["Block", d.payment?.height ?? null], ["Confirmations needed", d.depth], ["Confirmed by block", lock(d.fund_by)], ["Refundable after block", lock(d.timeout)], ["Refund", d.refund]);
      break;
    case "coin":
      facts.push(["Transaction", d.tx.txid], ["Output", d.vout], ["Block", d.tx.height], ["Change", d.change ? "of a payment of this wallet's" : null], ["Spent by", d.moving]);
      break;
    case "sent_onchain":
      facts.push(["Address", d.to], ["Transaction", d.tx.txid], ["Block", d.tx.height], ["Network fee", d.tx.fee === null ? null : sat(d.tx.fee)]);
      break;
    case "lightning":
      facts.push(["Lock", a.id], ["Hub", d.hub], ["Invoice", d.invoice], ["Preimage", d.preimage], ["Failure", d.failure], ["Provider", d.provider], ["Lock expires, your notes back if unpaid", lock(d.expiry)]);
      break;
    case "payout":
      facts.push(["Payout hash", a.id], ["Address", d.address], ["Hub", d.hub], ["Provider", d.provider], ["Provider's coin", d.progress.coin], ["Its block", d.progress.coin_height], ["Claim", d.progress.claim], ["The claim's block", d.progress.claim_height], ["Lock", d.progress.lock], ["Lock refunded from block", lock(d.progress.lock_expiry)], ["Provider takes its coin back from block", lock(d.progress.timeout)], ["Claimed by block", lock(d.progress.claim_by)], ["Confirmations needed", d.progress.depth], ["Failure", d.failure]);
      break;
    case "invoice":
      facts.push(["Payment hash", a.id], ["Hub", d.hub], ["Invoice", d.invoice], ["Failure", d.failure]);
      break;
    case "contract":
      facts.push(["Contract", a.id], ["Hub", d.hub], ["Funding", d.funding]);
      break;
    case "swap":
      facts.push(["Swap hash", a.id], ["From", d.from], ["To", d.to], ["Provider", d.provider], ["Your lock", d.lock], ["The provider's lock", d.theirs], ["Your lock expires, your notes back if it fails", lock(d.expiry)], ["Failure", d.failure]);
      break;
    default:
      facts.push(["Id", a.id]);
  }
  return (
    <div class="facts">
      {facts.map(([label, value]) => (value === null ? null : <Fact key={label} label={label} value={String(value)} />))}
    </div>
  );
}

/** A long value under its label, whole (an id, an address), copied on a tap. */
function Fact(props: { label: string; value: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      class="fact"
      onClick={async () => {
        await navigator.clipboard.writeText(props.value);
        setDone(true);
        setTimeout(() => setDone(false), 1500);
      }}
    >
      <span class="fact-label">{done ? `${props.label} · Copied` : props.label}</span>
      <span class="fact-value">{props.value}</span>
    </button>
  );
}
