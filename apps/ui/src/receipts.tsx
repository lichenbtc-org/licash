// Signed receipts, in the places a payment is made or taken: the pieces they
// share (what a receipt proves, what a payment left to hand over, what
// accepting reveals), and the invoice made in Receive. Where a receipt is
// reviewed, paid or accepted is in receipt-review.tsx and receipt-activity.tsx.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { useReceiptLines } from "./receipt-lines";
import { failureOf } from "./core";
import { msat, shortHost } from "./format";
import { Actions, AmountField, Button, Copy, Field, Line, More, Notice, Outcome, Problem, Qr, Segmented } from "./parts";
import {
  ATTRIBUTION,
  DELIVERED_SAYS,
  HANDOVER_SAYS,
  INVOICE_PRIMARY_ONLY,
  INVOICE_SAYS,
  MAX_DESCRIPTION,
  NO_INVOICE_HUB,
  REVIEW_UNAVAILABLE,
  acceptable,
  capacityRisk,
  expiryWords,
  fitsQr,
  invoiceRequest,
  receipts,
  receiptsAre,
  stateWords,
  type ReceiptAttribution,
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

export function HubPicker(props: { hubs: ReceiptHub[]; chosen: string; choose: (url: string) => void }) {
  if (props.hubs.length < 2) return props.hubs[0] ? <Line label="Hub" value={shortHost(props.hubs[0].url)} testid="receipt-hub" /> : null;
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
      {fitsQr(props.text) ? <Qr text={props.text} /> : <p class="quiet center">Too long for a QR code: copy it.</p>}
      <Copy text={props.text} testid={props.testid} />
    </>
  );
}

export function Attribution(props: { kind: ReceiptAttribution }) {
  const a = ATTRIBUTION[props.kind];
  return (
    <p class="quiet wrap" data-testid={`attribution-${props.kind}`}>
      <strong>{a.title}.</strong> {a.says}
    </p>
  );
}

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
export function Proof(props: { proof: ReceiptProof; close: () => void }) {
  const p = props.proof;
  return (
    <div class="proof" data-testid="receipt-proof">
      <Outcome
        mark="done"
        title="Receipt verified"
        line="The recipient's signature checks out on this device."
        detail={
          <>
            <Line label="Amount" value={msat(p.amount_msat)} testid="proof-amount" />
            <Line label="For" value={p.description || "No description"} testid="proof-description" />
            <Copy text={p.url} label="Keyset" full testid="proof-hub" />
            <Copy text={p.id} label={p.attribution === "invoice" ? "Order reference" : "Lock"} full testid="proof-id" />
            <Line label="Expires" value={expiryWords(p.expiry)} testid="proof-expiry" />
            <p class="quiet wrap">Signed by this recipient. Compare it with who you meant to pay: a valid signature from someone else is not your recipient's.</p>
            <Copy text={p.recipient} label="Recipient" full testid="proof-recipient" />
            <Attribution kind={p.attribution} />
            <Button label="Close" kind="quiet" onClick={props.close} testid="proof-close" />
          </>
        }
      />
    </div>
  );
}

/** What a payment locked leaves to do: hand its text to the recipient where it did not go by itself. */
export function HandoverResult(props: { handover: ReceiptHandover; attribution: ReceiptAttribution; done: () => void }) {
  const h = props.handover;
  return (
    <Outcome mark="done" title="Locked" line={`Expires at ${expiryWords(h.expiry)}`} cheer>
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
        <Attribution kind={props.attribution} />
      </div>
      <Button label="Done" kind="quiet" onClick={props.done} testid="receipt-done" />
    </Outcome>
  );
}

/**
 * A payment offered to this wallet, to accept or leave: what it says, the
 * protection warning of the core, and Accept payment only where the hub says
 * it is still pending. Anything else says where it stands, and unknown can be
 * asked again.
 */
export function AcceptPanel(props: { text: string; inspected: ReceiptInspection; recheck: () => void; done: () => void; notNow: () => void }) {
  const core = useCore();
  const { refresh } = useReceiptLines();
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
  return (
    <div data-testid="receipt-offer">
      <Line label="Amount" value={msat(i.amount_msat)} testid="offer-amount" />
      <Line label="For" value={i.description || "No description"} testid="offer-description" />
      <Line label="Hub" value={shortHost(i.url)} testid="offer-hub" />
      <Line label="Expires" value={expiryWords(i.expiry)} testid="offer-expiry" />
      <Line label="State" value={stateWords(i.state ?? "unknown", true)} testid="offer-state" />
      <Attribution kind={i.attribution} />
      {i.protection ? <Notice strong title="Protection" text={i.protection} testid="receipt-protection" /> : null}
      {!can ? <p class={i.state === "pending" || i.state === undefined || i.state === "unknown" ? "hint error" : "quiet"} data-testid="receipt-unavailable">{i.state === undefined || i.state === "unknown" ? REVIEW_UNAVAILABLE : `This payment is ${stateWords(i.state, true).toLowerCase()}: it can't be accepted.`}</p> : null}
      {can ? <Notice strong title="Capacity risk" text={capacityRisk("accept", i.amount_msat, i.url, i.expiry)} testid="confirm-risk" /> : null}
      {failure ? <Problem title="Couldn't accept" failure={failure} /> : null}
      <Actions>
        {can ? <Button label="Accept payment" onClick={accept} disabled={busy} testid="receipt-accept" /> : null}
        {!can && (i.state === undefined || i.state === "unknown") ? <Button label="Check again" onClick={props.recheck} testid="receipt-recheck" /> : null}
        <Button label="Not now" kind="quiet" onClick={props.notNow} disabled={busy} testid="receipt-not-now" />
      </Actions>
    </div>
  );
}

/**
 * Receive's Invoice: an invoice made at a hub that issues them, for an amount
 * and what it is for, shown as a QR code to copy or share. It is paid to the
 * wallet's main address only, which is said.
 */
export function ReceiptInvoice(props: { extraIdentity: boolean; useMain: () => void; identities: boolean }) {
  const core = useCore();
  const { hubs, failure: hubsFailure } = useReceiptHubs();
  const invoicing = hubs ? receiptsAre(hubs).invoicing : null;
  const [hub, pick] = useChosenHub(invoicing);
  const [amount, setAmount] = useState("");
  const [words, setWords] = useState("");
  const [made, setMade] = useState<(ReceiptIssued & { amount_msat: number; description: string }) | null>(null);
  const [making, setMaking] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  if (props.extraIdentity) {
    return (
      <div data-testid="invoice-limit">
        <Notice title="Main address only" text={INVOICE_PRIMARY_ONLY} />
        <Actions>
          <Button label="Use main address" onClick={props.useMain} testid="invoice-primary" />
        </Actions>
      </div>
    );
  }
  if (hubsFailure) return <Problem title="Couldn't ask your hubs" failure={hubsFailure} />;
  if (invoicing === null) return <p class="loading">Asking…</p>;
  if (made) {
    return (
      <div class="address" data-testid="invoice-made">
        <Line label="Amount" value={msat(made.amount_msat)} />
        <Line label="For" value={made.description} />
        <Qrs text={made.text} testid="invoice-text" />
        <p class="quiet center">{INVOICE_SAYS}</p>
        <p class="quiet center">Expires at {expiryWords(made.expiry)}.</p>
        <Attribution kind="invoice" />
        <Actions>
          <Button label="New invoice" kind="quiet" onClick={() => (setMade(null), setAmount(""), setWords(""))} testid="invoice-done" />
        </Actions>
      </div>
    );
  }
  const checked = invoiceRequest(hub, amount, words);
  const typed = amount !== "" || words !== "";
  const make = async () => {
    if (!checked.ok || making) return;
    setMaking(true);
    setFailure(null);
    try {
      const { url, amount_msat, description } = checked.value;
      setMade({ ...await receipts.invoice(core, url, amount_msat, description), amount_msat, description });
    } catch (e) {
      setFailure(failureOf(e));
    } finally {
      setMaking(false);
    }
  };
  return (
    <div data-testid="invoice-form">
      {invoicing.length === 0 ? (
        <p class="hint error" data-testid="receipts-blocked">{NO_INVOICE_HUB}</p>
      ) : (
        <HubPicker hubs={invoicing} chosen={hub?.url ?? ""} choose={pick} />
      )}
      <AmountField label="Amount" value={amount} set={setAmount} testid="invoice-amount" />
      <Field label="What it is for" hint={`Up to ${MAX_DESCRIPTION} UTF-8 bytes`}>
        <input value={words} onInput={(e) => setWords(e.currentTarget.value)} maxLength={MAX_DESCRIPTION} autoComplete="off" data-testid="invoice-description" />
      </Field>
      {props.identities ? <p class="hint" data-testid="invoice-main-only">{INVOICE_PRIMARY_ONLY}</p> : null}
      {typed && !checked.ok && invoicing.length > 0 ? <p class="hint" data-testid="invoice-why">{checked.why}</p> : null}
      {failure ? <Problem title="Couldn't make the invoice" failure={failure} /> : null}
      <Actions follow>
        <Button label="Create invoice" onClick={make} disabled={!checked.ok || making} testid="invoice-make" />
      </Actions>
    </div>
  );
}
