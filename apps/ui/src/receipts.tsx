// Signed receipts, in the places a payment is made or taken: the pieces they
// share (what a receipt proves, what a payment left to hand over, what
// accepting reveals), and the invoice made in Receive. Where a receipt is
// reviewed, paid or accepted is in receipt-review.tsx and receipt-activity.tsx.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { useExpiry, useReceiptLines } from "./receipt-lines";
import { failureOf } from "./core";
import { msat, shortHost } from "./format";
import { Actions, AmountField, Button, Copy, Field, Figures, Group, Line, More, Outcome, Problem, Qr, Segmented, Toggle } from "./parts";
import {
  ATTRIBUTION,
  DELIVERED_SAYS,
  HANDOVER_SAYS,
  MAX_DESCRIPTION,
  NEEDS_AMOUNT,
  NEEDS_DESCRIPTION,
  NO_INVOICE_HUB,
  ONE_TIME_SAYS,
  acceptable,
  amountAndWords,
  expiresWords,
  fitsQr,
  invoiceRequest,
  qrTextOf,
  receipts,
  receiptsAre,
  stateWords,
  waitingWords,
  type ReceiptHandover,
  type ReceiptHub,
  type ReceiptInspection,
  type ReceiptIssued,
  type ReceiptProof,
} from "./receipts-logic";
import type { Failure } from "./types";

/** The hubs, as `receipt_action` lists them: null while asked. */
export function useReceiptHubs(): { hubs: ReceiptHub[] | null; failure: Failure | null } {
  const core = useCore();
  const [hubs, setHubs] = useState<ReceiptHub[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    let current = true;
    receipts.hubs(core).then(
      (found) => current && setHubs(found),
      (e) => current && setFailure(failureOf(e)),
    );
    return () => {
      current = false;
    };
  }, [core]);
  return { hubs, failure };
}

/** The hub to use, asked only where there is a choice: one hub alone is not shown. */
export function HubPicker(props: { hubs: ReceiptHub[]; chosen: string; choose: (url: string) => void }) {
  if (props.hubs.length < 2) return null;
  return (
    <Segmented name="receipt-hub" label="Hub" options={props.hubs.map((h) => ({ value: h.url, label: shortHost(h.url) }))} chosen={props.chosen} choose={props.choose} />
  );
}

/** The hub chosen of `hubs`: the first until another is picked. */
export function useChosenHub(hubs: ReceiptHub[] | null): [ReceiptHub | undefined, (url: string) => void] {
  const [url, setUrl] = useState<string | null>(null);
  const chosen = hubs?.find((h) => h.url === url) ?? hubs?.[0];
  return [chosen, setUrl];
}

/** A text as a QR code where it fits one, and to copy and, where there is a share sheet, share. */
export function Qrs(props: { text: string; testid: string }) {
  return (
    <>
      {fitsQr(props.text) ? <Qr text={qrTextOf(props.text)} /> : <p class="quiet center">Too long for a QR code: copy it.</p>}
      <Copy text={props.text} testid={props.testid} />
    </>
  );
}

/** What a receipt is of, as the head of a review: the amount big, what it is for under it. */
export function ReceiptHead(props: { amount_msat: number; description: string; amountTestid: string; forTestid: string }) {
  return (
    <>
      <Figures msat={props.amount_msat} testid={props.amountTestid} compared />
      <p class="center wrap" data-testid={props.forTestid}>{props.description || "No description"}</p>
    </>
  );
}

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
export function Proof(props: { proof: ReceiptProof; close: () => void }) {
  const p = props.proof;
  return (
    <div class="proof" data-testid="receipt-proof">
      <Outcome
        mark="done"
        title="Valid receipt"
        detail={
          <div class="proof-detail">
            <Group>
              <Line label="Amount" value={msat(p.amount_msat)} testid="proof-amount" />
              <Line label="For" value={p.description || "No description"} testid="proof-description" />
              <Line label="Hub" value={shortHost(p.url)} testid="proof-hub" />
              <Copy text={p.recipient} label="Signed by" compact testid="proof-recipient" />
            </Group>
            <p class="quiet" data-testid={`attribution-${p.attribution}`}>{ATTRIBUTION[p.attribution]}</p>
            <More label="Details">
              <Copy text={p.id} label={p.attribution === "invoice" ? "Order" : "Lock"} compact testid="proof-id" />
            </More>
          </div>
        }
      >
        <Button label="Close" kind="quiet" onClick={props.close} testid="proof-close" />
      </Outcome>
    </div>
  );
}

/** What a payment locked leaves to do: hand its text to the recipient where it did not go by itself. */
export function HandoverResult(props: { handover: ReceiptHandover; url: string | null; done: () => void }) {
  const h = props.handover;
  const { until } = useExpiry();
  return (
    <Outcome mark="done" title="Locked" line={expiresWords(until(h.expiry, props.url))} cheer>
      <div class="address" data-testid="handover">
        {h.delivered ? (
          <>
            <p class="quiet center" data-testid="handover-delivered">{DELIVERED_SAYS}</p>
            <More label="Show the text anyway">
              <Qrs text={h.text} testid="handover-text" />
            </More>
          </>
        ) : (
          <>
            <Qrs text={h.text} testid="handover-text" />
            <p class="quiet center" data-testid="handover-share">{HANDOVER_SAYS}</p>
          </>
        )}
        <Copy text={h.id} label="Lock" compact testid="handover-id" />
      </div>
      <Button label="Done" kind="quiet" onClick={props.done} testid="receipt-done" />
    </Outcome>
  );
}

/**
 * A payment offered to this wallet, to accept or leave: what it says, the
 * core's note of what accepting leaves unprotected (only where it says there
 * is some), and Accept only where the hub says it is still pending. Anything
 * else says where it stands; where the hub has not said, the core's reason
 * is shown and the check can be made again.
 */
export function AcceptPanel(props: { text: string; inspected: ReceiptInspection; recheck: () => Promise<void>; done: () => void; notNow: () => void }) {
  const core = useCore();
  const { refresh } = useReceiptLines();
  const { until } = useExpiry();
  const i = props.inspected;
  const [accepted, setAccepted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  if (accepted) {
    return (
      <Outcome mark="done" title="Accepted" line="Your signature is now revealed to the payer." cheer>
        <Button label="Done" onClick={props.done} testid="receipt-accepted-done" />
      </Outcome>
    );
  }
  const accept = async () => {
    setFailure(null);
    setBusy(true);
    try {
      await receipts.accept(core, props.text);
      refresh();
      setAccepted(true);
    } catch (e) {
      setFailure(failureOf(e));
      setBusy(false);
    }
  };
  const can = acceptable(i);
  const unsaid = i.state === undefined || i.state === "unknown";
  return (
    <div data-testid="receipt-offer">
      <ReceiptHead amount_msat={i.amount_msat} description={i.description} amountTestid="offer-amount" forTestid="offer-description" />
      <Group>
        <Line label="From hub" value={shortHost(i.url)} testid="offer-hub" />
        <Line label="Expires" value={until(i.expiry, i.url)} testid="offer-expiry" />
      </Group>
      {can && i.protection ? <p class="quiet wrap" data-testid="receipt-protection">{i.protection}</p> : null}
      {!can ? <p class={i.state === "pending" ? "hint error" : "quiet"} data-testid="receipt-unavailable">{unsaid ? waitingWords(i) : `This payment is ${stateWords(i.state!, true).toLowerCase()}: it can't be accepted.`}</p> : null}
      {failure ? <Problem title="Couldn't accept" failure={failure} /> : null}
      {!can && unsaid ? (
        <Actions row>
          <Button label="Not now" kind="quiet" onClick={props.notNow} testid="receipt-not-now" />
          <Button label="Check again" onClick={props.recheck} testid="receipt-recheck" />
        </Actions>
      ) : (
        <Actions>
          {can ? <Button label="Accept" onClick={accept} disabled={busy} testid="receipt-accept" /> : null}
          <Button label="Not now" kind="quiet" onClick={props.notNow} disabled={busy} testid="receipt-not-now" />
        </Actions>
      )}
    </div>
  );
}

/** An invoice made: what it asks, its QR code to copy or share (where the wallet has its text), and when it expires. */
export function IssuedInvoiceView(props: { text: string | null; amount_msat: number; description: string | null; expiry: number; url: string | null; testid: string }) {
  const { until } = useExpiry();
  return (
    <>
      {props.description === null ? (
        <Figures msat={props.amount_msat} testid="invoice-amount-made" compared />
      ) : (
        <ReceiptHead amount_msat={props.amount_msat} description={props.description} amountTestid="invoice-amount-made" forTestid="invoice-for-made" />
      )}
      {props.text === null ? null : <Qrs text={props.text} testid={props.testid} />}
      <p class="quiet center" data-testid="invoice-expiry">{expiresWords(until(props.expiry, props.url))}</p>
    </>
  );
}

const NEAR_LIMIT = 120;
const bytesOf = (words: string): number => new TextEncoder().encode(words).length;

/**
 * Receive's Invoice, a way of the Other tab: an amount and what it is for,
 * made at a hub that issues them and shown as a QR code to copy or share. The
 * hubs load behind the form, which can be filled at once; the invoice is paid
 * to the usual address, or to an identity of its own with One-time identity.
 */
export function ReceiptInvoice(props: { done: () => void }) {
  const core = useCore();
  const { refresh } = useReceiptLines();
  const { hubs, failure: hubsFailure } = useReceiptHubs();
  const invoicing = hubs ? receiptsAre(hubs).invoicing : null;
  const [hub, pick] = useChosenHub(invoicing);
  const [amount, setAmount] = useState("");
  const [words, setWords] = useState("");
  const [oneTime, setOneTime] = useState(false);
  const [made, setMade] = useState<(ReceiptIssued & { url: string; amount_msat: number; description: string }) | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  if (made) {
    return (
      <div data-testid="invoice-made">
        <div class="address">
          <IssuedInvoiceView text={made.text} amount_msat={made.amount_msat} description={made.description} expiry={made.expiry} url={made.url} testid="invoice-text" />
        </div>
        <Actions>
          <Button label="Done" onClick={props.done} testid="invoice-done" />
          <Button label="New invoice" kind="quiet" onClick={() => (setMade(null), setAmount(""), setWords(""))} testid="invoice-new" />
        </Actions>
      </div>
    );
  }
  const terms = amountAndWords(amount, words);
  const bytes = bytesOf(words);
  const unsaid = !terms.ok && (terms.why === NEEDS_AMOUNT || terms.why === NEEDS_DESCRIPTION);
  const make = async () => {
    const request = invoiceRequest(hub, amount, words, oneTime);
    if (!request.ok) return setFailure({ kind: "invalid", message: request.why });
    setFailure(null);
    try {
      const { url, amount_msat, description } = request.value;
      setMade({ ...(await receipts.invoice(core, url, amount_msat, description, oneTime)), url, amount_msat, description });
      refresh();
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  return (
    <div data-testid="invoice-form">
      <AmountField label="Amount" value={amount} set={setAmount} testid="invoice-amount" />
      <Field label="For" hint={bytes >= NEAR_LIMIT ? `${bytes} / ${MAX_DESCRIPTION}` : undefined} error={bytes > MAX_DESCRIPTION}>
        <input value={words} onInput={(e) => setWords(e.currentTarget.value)} maxLength={MAX_DESCRIPTION} autoComplete="off" data-testid="invoice-description" />
      </Field>
      <Toggle title="One-time identity" on={oneTime} set={setOneTime} means={ONE_TIME_SAYS} testid="invoice-one-time" />
      {invoicing ? <HubPicker hubs={invoicing} chosen={hub?.url ?? ""} choose={pick} /> : null}
      {invoicing?.length === 0 ? <p class="hint error" data-testid="receipts-blocked">{NO_INVOICE_HUB}</p> : null}
      {!terms.ok && !unsaid ? <p class="hint error" data-testid="invoice-why">{terms.why}</p> : null}
      {hubsFailure ? <Problem title="Couldn't ask your hubs" failure={hubsFailure} /> : null}
      {failure ? <Problem title="Couldn't make the invoice" failure={failure} /> : null}
      <Actions follow>
        <Button label="Create invoice" onClick={make} disabled={!terms.ok || !hub} loading={invoicing === null && !hubsFailure} testid="invoice-make" />
      </Actions>
    </div>
  );
}
