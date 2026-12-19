// Signed receipts, an optional section opened from Receive and Send: ask to be
// paid by an invoice, pay one or accept a payment handed over, send to a
// static code under a signature lock, and the list of each with its receipt.
// Nothing here is a default way to pay or be paid.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { msat, shortHost } from "./format";
import { shortCode } from "./send-logic";
import { Actions, AmountField, Button, Copy, Entry, Field, Group, Line, More, Notice, Outcome, Problem, Qr, Segmented, Sheet, TopBar } from "./parts";
import {
  ATTRIBUTION,
  CONFIRM_LABEL,
  DELIVERED_SAYS,
  HANDOVER_SAYS,
  INVOICE_SAYS,
  MAX_DESCRIPTION,
  NO_INVOICE_HUB,
  NO_SIGNATURE_HUB,
  canAccept,
  capacityRisk,
  expiryWords,
  fitsQr,
  invoiceRequest,
  ordered,
  pastedText,
  receipts,
  receiptsAre,
  sendRequest,
  stateWords,
  type ReceiptHandover,
  type ReceiptHub,
  type ReceiptInspection,
  type ReceiptIssued,
  type ReceiptAttribution,
  type ReceiptProof,
  type ReceiptLine,
} from "./receipts-logic";
import { useRouter } from "./router";
import { ScanSheet } from "./scanner";
import type { Failure } from "./types";

/** The way in, on Receive and Send: a row, there only where the wallet serves receipts. */
export function ReceiptsLink() {
  const core = useCore();
  const router = useRouter();
  if (!core.caps.receipts) return null;
  return <Entry title="Signed receipts" sub="Pay or be paid for a signed acknowledgment" onClick={() => router.push({ page: "receipts" })} testid="receipts-entry" />;
}

type Tab = "list" | "invoice" | "pay" | "send";

export function Receipts() {
  const core = useCore();
  const router = useRouter();
  const [tab, setTab] = useState<Tab>("list");
  const [hubs, setHubs] = useState<ReceiptHub[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [again, setAgain] = useState(0);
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
  const changed = () => setAgain((n) => n + 1);
  const found = hubs ? receiptsAre(hubs) : null;
  return (
    <main class="page receipts" data-testid="receipts">
      <TopBar title="Signed receipts" back={() => router.pop()} />
      <Segmented
        name="receipts-tab"
        label="Receipts"
        options={[
          { value: "list", label: "Receipts", testid: "receipts-list-tab" },
          { value: "invoice", label: "Invoice", testid: "receipts-invoice-tab" },
          { value: "pay", label: "Pay", testid: "receipts-pay-tab" },
          { value: "send", label: "Send", testid: "receipts-send-tab" },
        ]}
        chosen={tab}
        choose={setTab}
      />
      {failure ? <Problem title="Couldn't ask your hubs" failure={failure} /> : null}
      {tab === "list" ? <ReceiptList again={again} changed={changed} /> : null}
      {tab === "invoice" ? <InvoiceTab hubs={found?.invoicing ?? null} /> : null}
      {tab === "pay" ? <PayTab changed={changed} /> : null}
      {tab === "send" ? <SendTab hubs={found?.signing ?? null} changed={changed} /> : null}
    </main>
  );
}

function HubPicker(props: { hubs: ReceiptHub[]; chosen: string; choose: (url: string) => void }) {
  if (props.hubs.length < 2) return props.hubs[0] ? <Line label="Hub" value={shortHost(props.hubs[0].url)} testid="receipt-hub" /> : null;
  return (
    <Segmented
      name="receipt-hub"
      label="Hub"
      options={props.hubs.map((h) => ({ value: h.url, label: shortHost(h.url) }))}
      chosen={props.chosen}
      choose={props.choose}
    />
  );
}

/** The hub chosen of `hubs`: the first until another is picked. */
function useChosenHub(hubs: ReceiptHub[] | null): [ReceiptHub | undefined, (url: string) => void] {
  const [url, setUrl] = useState<string | null>(null);
  const chosen = hubs?.find((h) => h.url === url) ?? hubs?.[0];
  return [chosen, setUrl];
}

function Qrs(props: { text: string; testid: string }) {
  return (
    <>
      {fitsQr(props.text) ? <Qr text={props.text} /> : <p class="quiet center">Too long for a QR code: copy it.</p>}
      <Copy text={props.text} testid={props.testid} />
    </>
  );
}

function Attribution(props: { kind: ReceiptAttribution }) {
  const a = ATTRIBUTION[props.kind];
  return (
    <p class="quiet wrap" data-testid={`attribution-${props.kind}`}>
      <strong>{a.title}.</strong> {a.says}
    </p>
  );
}

function Blocked(props: { why: string }) {
  return (
    <p class="hint error" data-testid="receipts-blocked">
      {props.why}
    </p>
  );
}

function InvoiceTab(props: { hubs: ReceiptHub[] | null }) {
  const core = useCore();
  const [hub, pick] = useChosenHub(props.hubs);
  const [amount, setAmount] = useState("");
  const [words, setWords] = useState("");
  const [made, setMade] = useState<ReceiptIssued | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  if (props.hubs === null) return <p class="loading">Asking…</p>;
  if (made) {
    return (
      <div class="address" data-testid="invoice-made">
        <Qrs text={made.text} testid="invoice-text" />
        <p class="quiet center">{INVOICE_SAYS}</p>
        <p class="quiet center">Expires at {expiryWords(made.expiry)}.</p>
        <Attribution kind="invoice" />
        <Actions>
          <Button label="Done" kind="quiet" onClick={() => (setMade(null), setAmount(""), setWords(""))} testid="invoice-done" />
        </Actions>
      </div>
    );
  }
  const checked = invoiceRequest(hub, amount, words);
  const typed = amount !== "" || words !== "";
  const make = async () => {
    if (!checked.ok) return;
    setFailure(null);
    try {
      const { url, amount_msat, description } = checked.value;
      setMade(await receipts.invoice(core, url, amount_msat, description));
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  return (
    <>
      {props.hubs.length === 0 ? <Blocked why={NO_INVOICE_HUB} /> : <HubPicker hubs={props.hubs} chosen={hub?.url ?? ""} choose={pick} />}
      <AmountField label="Amount" value={amount} set={setAmount} testid="invoice-amount" />
      <Field label="What it is for" hint={`Up to ${MAX_DESCRIPTION} UTF-8 bytes`}>
        <input value={words} onInput={(e) => setWords(e.currentTarget.value)} maxLength={MAX_DESCRIPTION} autoComplete="off" data-testid="invoice-description" />
      </Field>
      {typed && !checked.ok && props.hubs.length > 0 ? <p class="hint" data-testid="invoice-why">{checked.why}</p> : null}
      {failure ? <Problem title="Couldn't make the invoice" failure={failure} /> : null}
      <Actions follow>
        <Button label="Make invoice" onClick={make} disabled={!checked.ok} testid="invoice-make" />
      </Actions>
    </>
  );
}

type Done = { what: "handed"; handover: ReceiptHandover; attribution: ReceiptAttribution } | { what: "accepted"; id: string };

function Result(props: { done: Done; again: () => void }) {
  const d = props.done;
  return (
    <Outcome mark="done" title={d.what === "handed" ? "Locked" : "Accepted"} line={d.what === "handed" ? `Expires at ${expiryWords(d.handover.expiry)}` : undefined} cheer>
      {d.what === "handed" ? (
        <div class="address" data-testid="handover">
          {d.handover.delivered ? (
            <>
              <p class="quiet center" data-testid="handover-delivered">{DELIVERED_SAYS}</p>
              <More label="Show the text anyway">
                <Qrs text={d.handover.text} testid="handover-text" />
              </More>
            </>
          ) : (
            <>
              <Qrs text={d.handover.text} testid="handover-text" />
              <p class="quiet center" data-testid="handover-share">{HANDOVER_SAYS}</p>
            </>
          )}
          <Copy text={d.handover.id} label="Lock" compact testid="handover-id" />
          <Attribution kind={d.attribution} />
        </div>
      ) : (
        <p class="quiet center" data-testid="accepted">Accepted. Your signature is now revealed to the payer.</p>
      )}
      <Button label="Done" kind="quiet" onClick={props.again} testid="receipt-done" />
    </Outcome>
  );
}

/** What is about to happen, said whole, and the one tap that does it. */
function Confirm(props: {
  action: "pay" | "send" | "accept";
  amount_msat: number;
  description: string;
  hub: string;
  expiry: number | null;
  attribution: ReceiptAttribution;
  to?: string;
  run: () => Promise<void>;
  close: () => void;
}) {
  const [failure, setFailure] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setFailure(null);
    setBusy(true);
    try {
      await props.run();
    } catch (e) {
      setFailure(failureOf(e));
      setBusy(false);
    }
  };
  const title = props.action === "accept" ? "Accept this payment?" : props.action === "send" ? "Send with a receipt?" : "Pay this invoice?";
  return (
    <Sheet title={title} close={props.close} busy={busy}>
      <div data-testid="receipt-confirm">
        <Line label="Amount" value={msat(props.amount_msat)} testid="confirm-amount" />
        <Line label="For" value={props.description || "No description"} testid="confirm-description" />
        {props.to ? <Line label="To" value={shortCode(props.to)} testid="confirm-to" /> : null}
        <Line label="Hub" value={shortHost(props.hub)} testid="confirm-hub" />
        <Line label="Expires" value={props.expiry === null ? "At the latest your hub allows" : expiryWords(props.expiry)} testid="confirm-expiry" />
        <Attribution kind={props.attribution} />
        <Notice strong title={props.action === "accept" ? "Capacity risk" : "Funds locked"} text={capacityRisk(props.action, props.amount_msat, props.hub, props.expiry)} testid="confirm-risk" />
        {failure ? <Problem title="Couldn't go through" failure={failure} /> : null}
        <Actions>
          <Button label={CONFIRM_LABEL[props.action]} onClick={go} disabled={busy} testid="confirm-go" />
          <Button label="Cancel" kind="quiet" onClick={props.close} disabled={busy} testid="confirm-cancel" />
        </Actions>
      </div>
    </Sheet>
  );
}

/** A receipt checked on this device: what it says and whose, to compare. Nothing here pays or accepts. */
function Proof(props: { proof: ReceiptProof; close: () => void }) {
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

function PayTab(props: { changed: () => void }) {
  const core = useCore();
  const [text, setText] = useState("");
  const [scanning, setScanning] = useState(false);
  const [found, setFound] = useState<{ text: string; inspected: ReceiptInspection | ReceiptProof } | null>(null);
  const [done, setDone] = useState<Done | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const pasted = pastedText(text);
  const read = async (typed: string | null = pasted) => {
    if (!typed) return;
    setFailure(null);
    try {
      setFound({ text: typed, inspected: await receipts.inspect(core, typed) });
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  if (done) return <Result done={done} again={() => (setDone(null), setText(""))} />;
  const finish = (d: Done) => {
    setFound(null);
    setDone(d);
    props.changed();
  };
  return (
    <>
      <p class="quiet">Paste an invoice to pay it, a payment handed to you to accept it, or a receipt (licash-proof:) to check it.</p>
      <Field label="Invoice, payment or receipt">
        <textarea
          rows={4}
          value={text}
          onInput={(e) => setText(e.currentTarget.value)}
          placeholder="An invoice, a payment handed over or a licash-proof: receipt"
          spellcheck={false}
          autoComplete="off"
          data-testid="receipt-text"
        />
      </Field>
      {failure ? <Problem title="Couldn't read it" failure={failure} /> : null}
      <Actions follow>
        <Button label="Continue" onClick={() => read()} disabled={!pasted} testid="receipt-continue" />
        <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="receipt-scan" />
        {typeof navigator !== "undefined" && navigator.clipboard?.readText ? (
          <Button label="Paste" kind="quiet" onClick={() => void navigator.clipboard.readText().then((t) => t.trim() && setText(t.trim()), () => {})} testid="receipt-paste" />
        ) : null}
      </Actions>
      {scanning ? (
        <ScanSheet
          close={() => setScanning(false)}
          what="Scan an invoice"
          onText={(scanned) => {
            setScanning(false);
            setText(scanned.trim());
            void read(pastedText(scanned));
          }}
        />
      ) : null}
      {found?.inspected.kind === "proof" ? <Proof proof={found.inspected} close={() => setFound(null)} /> : null}
      {found && found.inspected.kind !== "proof" ? (
        <Confirm
          action={found.inspected.kind === "invoice" ? "pay" : "accept"}
          amount_msat={found.inspected.amount_msat}
          description={found.inspected.description}
          hub={found.inspected.url}
          expiry={found.inspected.expiry}
          attribution={found.inspected.attribution}
          close={() => setFound(null)}
          run={async () => {
            const { kind, attribution } = found.inspected;
            if (kind === "invoice") finish({ what: "handed", handover: await receipts.pay(core, found.text), attribution });
            else finish({ what: "accepted", id: (await receipts.accept(core, found.text)).id });
          }}
        />
      ) : null}
    </>
  );
}

function SendTab(props: { hubs: ReceiptHub[] | null; changed: () => void }) {
  const core = useCore();
  const [hub, pick] = useChosenHub(props.hubs);
  const [code, setCode] = useState("");
  const [amount, setAmount] = useState("");
  const [words, setWords] = useState("");
  const [scanning, setScanning] = useState(false);
  const [reviewing, setReviewing] = useState(false);
  const [done, setDone] = useState<Done | null>(null);
  if (props.hubs === null) return <p class="loading">Asking…</p>;
  if (done) return <Result done={done} again={() => (setDone(null), setCode(""), setAmount(""), setWords(""))} />;
  const checked = sendRequest(hub, code, amount, words);
  const typed = code !== "" || amount !== "" || words !== "";
  return (
    <>
      <p class="quiet">Pay a static Licash code so that the payment is only paid once its owner signs for it. If the hub can't hold it for a signature, nothing is sent.</p>
      {props.hubs.length === 0 ? <Blocked why={NO_SIGNATURE_HUB} /> : <HubPicker hubs={props.hubs} chosen={hub?.url ?? ""} choose={pick} />}
      <Field label="Licash code">
        <textarea rows={3} value={code} onInput={(e) => setCode(e.currentTarget.value)} placeholder="The recipient's static Licash code" spellcheck={false} autoComplete="off" data-testid="send-code" />
      </Field>
      <AmountField label="Amount" value={amount} set={setAmount} testid="send-amount" />
      <Field label="What it is for" hint={`Up to ${MAX_DESCRIPTION} UTF-8 bytes`}>
        <input value={words} onInput={(e) => setWords(e.currentTarget.value)} maxLength={MAX_DESCRIPTION} autoComplete="off" data-testid="send-description" />
      </Field>
      {typed && !checked.ok && props.hubs.length > 0 ? <p class="hint" data-testid="send-why">{checked.why}</p> : null}
      <Actions follow>
        <Button label="Review" onClick={() => setReviewing(true)} disabled={!checked.ok} testid="send-review" />
        <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="send-scan" />
      </Actions>
      {scanning ? <ScanSheet close={() => setScanning(false)} what="Scan a code" onText={(scanned) => (setCode(scanned.trim()), setScanning(false))} /> : null}
      {reviewing && checked.ok ? (
        <Confirm
          action="send"
          amount_msat={checked.value.amount_msat}
          description={checked.value.description}
          hub={checked.value.url}
          expiry={null}
          attribution="offer"
          to={checked.value.code}
          close={() => setReviewing(false)}
          run={async () => {
            const { url, code: to, amount_msat, description } = checked.value;
            const handover = await receipts.send(core, url, to, amount_msat, description);
            setReviewing(false);
            setDone({ what: "handed", handover, attribution: "offer" });
            props.changed();
          }}
        />
      ) : null}
    </>
  );
}

function ReceiptList(props: { again: number; changed: () => void }) {
  const core = useCore();
  const [lines, setLines] = useState<ReceiptLine[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [accepting, setAccepting] = useState<ReceiptLine | null>(null);
  useEffect(() => {
    let current = true;
    receipts.list(core).then(
      (found) => current && (setFailure(null), setLines(ordered(found))),
      (e) => current && setFailure(failureOf(e)),
    );
    return () => {
      current = false;
    };
  }, [core, props.again]);
  if (failure) return <Problem title="Couldn't list your receipts" failure={failure} />;
  if (lines === null) return <p class="loading">Asking…</p>;
  return (
    <>
      <Button label="Refresh" kind="quiet" onClick={props.changed} testid="receipts-refresh" />
      {!lines.length ? <p class="quiet center" data-testid="receipts-empty">No receipts yet.</p> : null}
      <Group>
        {lines.map((l) => (
          <LineRow key={l.id + l.text} line={l} accept={() => setAccepting(l)} />
        ))}
      </Group>
      {accepting ? <AcceptLine line={accepting} close={() => setAccepting(null)} done={() => (setAccepting(null), props.changed())} /> : null}
    </>
  );
}

function LineRow(props: { line: ReceiptLine; accept: () => void }) {
  const l = props.line;
  const open = canAccept(l);
  return (
    <div class="receipt-line" data-testid="receipt-line" data-state={l.state}>
      <Entry
        title={`${l.incoming ? "From payer" : "To recipient"} · ${msat(l.amount_msat)}`}
        sub={`${l.description || "No description"} · ${stateWords(l.state, l.incoming)}`}
        wrap
        testid="receipt-line-entry"
      />
      <Attribution kind={l.attribution} />
      <p class="quiet">Expires at {expiryWords(l.expiry)}</p>
      {!l.incoming && l.state === "pending" ? <Copy text={l.text} label="Share offer" compact testid="receipt-share-offer" /> : null}
      {open ? (
        <>
          <p class="quiet" data-testid="receipt-ignore">Leave it alone to ignore it: it expires.</p>
          <Actions inline>
            <Button label="Accept" onClick={props.accept} testid="receipt-accept" />
          </Actions>
        </>
      ) : null}
      {l.receipt ? (
        <ReceiptShown receipt={l.receipt} />
      ) : null}
    </div>
  );
}

function ReceiptShown(props: { receipt: string }) {
  return (
    <More label="Signed receipt">
      <Qrs text={props.receipt} testid="receipt-text-out" />
    </More>
  );
}

/** Accepting a line of the list: its terms read from its own text, then confirmed. */
function AcceptLine(props: { line: ReceiptLine; close: () => void; done: () => void }) {
  const core = useCore();
  const [inspected, setInspected] = useState<ReceiptInspection | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    let current = true;
    receipts.inspect(core, props.line.text).then(
      (found) => current && (found.kind === "proof" ? setFailure({ kind: "invalid", message: "This is a receipt, not a payment to accept." }) : setInspected(found)),
      (e) => current && setFailure(failureOf(e)),
    );
    return () => {
      current = false;
    };
  }, [core, props.line.text]);
  if (failure) {
    return (
      <Sheet title="Couldn't read it" close={props.close}>
        <Problem title="Couldn't read it" failure={failure} />
        <Actions>
          <Button label="Close" kind="quiet" onClick={props.close} />
        </Actions>
      </Sheet>
    );
  }
  if (!inspected) {
    return (
      <Sheet title="Reading" close={props.close}>
        <p class="loading">Asking…</p>
      </Sheet>
    );
  }
  return (
    <Confirm
      action="accept"
      amount_msat={inspected.amount_msat}
      description={inspected.description}
      hub={inspected.url}
      expiry={inspected.expiry}
      attribution={inspected.attribution}
      close={props.close}
      run={async () => {
        await receipts.accept(core, props.line.text);
        props.done();
      }}
    />
  );
}
