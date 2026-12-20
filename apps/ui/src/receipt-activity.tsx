// Signed receipts in the places a payment is already looked at: Incoming
// review on Home and Receive (payments waiting to be accepted), the sheet a
// line of Activity opens (accept, leave, share the offer, view or share its
// receipt, verify it), and Activity's Verify receipt and Export receipts.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { day } from "./everyday";
import { msat } from "./format";
import { Actions, Button, Entry, Field, Group, Line, More, Problem, Sheet } from "./parts";
import { useReceiptLines, type ReceiptLines } from "./receipt-lines";
import { exportReceipts } from "./receipt-merge";
import { AcceptPanel, Attribution, Proof, Qrs } from "./receipts";
import { DELIVERED_SAYS, HANDOVER_SAYS, canAccept, expiryWords, needsInspect, pastedText, receipts, stateWords, type ReceiptInspection, type ReceiptLine, type ReceiptProof } from "./receipts-logic";
import { ScanSheet } from "./scanner";
import { shareFile } from "./share";
import type { Failure } from "./types";

/** Payments waiting for this wallet to accept, on Home and Receive: each opens its own review. Nothing where there are none. */
export function IncomingReview() {
  const core = useCore();
  return core.caps.receipts ? <IncomingList /> : null;
}

function IncomingList() {
  const { lines, refresh, snoozed } = useReceiptLines();
  const [open, setOpen] = useState<ReceiptLine | null>(null);
  const waiting = (lines ?? []).filter((l) => canAccept(l) && !snoozed.has(l.id));
  if (!waiting.length && !open) return null;
  return (
    <>
      <div data-testid="incoming-review">
        <Group title="Awaiting your acceptance">
          {waiting.map((l) => (
            <Entry key={l.id} title={msat(l.amount_msat)} sub={`${l.description || "No description"} · ${stateWords(l.state, true)}`} wrap onClick={() => setOpen(l)} testid="incoming-review-line" />
          ))}
        </Group>
      </div>
      {open ? <ReceiptSheet line={open} close={() => setOpen(null)} changed={refresh} /> : null}
    </>
  );
}

/** What a line of receipts is, its way to accept or leave it, share its offer, view or share its receipt and verify it. */
export function ReceiptSheet(props: { line: ReceiptLine; close: () => void; changed: () => void; details?: () => void }) {
  const { snoozed } = useReceiptLines();
  const core = useCore();
  const l = props.line;
  const [inspected, setInspected] = useState<ReceiptInspection | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [round, setRound] = useState(0);
  const [proof, setProof] = useState<ReceiptProof | null>(null);
  const [verifyFailure, setVerifyFailure] = useState<Failure | null>(null);
  const inspecting = l.incoming && (l.state === "pending" || needsInspect(l));
  useEffect(() => {
    if (!inspecting) return;
    setInspected(null);
    setFailure(null);
    let live = true;
    receipts.inspect(core, l.text).then(
      (found) => live && (found.kind === "proof" ? setFailure({ kind: "invalid", message: "This is a receipt, not a payment to accept." }) : setInspected(found)),
      (e) => live && setFailure(failureOf(e)),
    );
    return () => {
      live = false;
    };
  }, [core, l.text, inspecting, round]);
  const verify = async () => {
    setVerifyFailure(null);
    try {
      const found = await receipts.inspect(core, l.receipt!);
      if (found.kind === "proof") setProof(found);
      else setVerifyFailure({ kind: "invalid", message: "This is not a signed receipt." });
    } catch (e) {
      setVerifyFailure(failureOf(e));
    }
  };
  const done = () => {
    props.changed();
    props.close();
  };
  if (proof) {
    return (
      <Sheet title="Verify receipt" close={() => setProof(null)}>
        <Proof proof={proof} close={() => setProof(null)} />
      </Sheet>
    );
  }
  return (
    <Sheet title={l.incoming ? "Payment offer" : "Signed payment"} close={props.close}>
      <div data-testid="receipt-sheet" data-state={l.state}>
        {inspecting ? (
          failure ? (
            <>
              <Problem title="Couldn't read it" failure={failure} />
              <Actions>
                <Button label="Check again" onClick={() => setRound((n) => n + 1)} testid="receipt-recheck" />
              </Actions>
            </>
          ) : inspected ? (
            <AcceptPanel
              text={l.text}
              inspected={inspected}
              recheck={() => setRound((n) => n + 1)}
              done={done}
              notNow={() => {
                snoozed.add(l.id);
                props.close();
              }}
            />
          ) : (
            <p class="loading">Asking…</p>
          )
        ) : (
          <>
            <Line label="Amount" value={msat(l.amount_msat)} testid="receipt-amount" />
            <Line label="For" value={l.description || "No description"} testid="receipt-for" />
            <Line label="State" value={stateWords(l.state, l.incoming)} testid="receipt-state" />
            {l.fee_msat > 0 ? <Line label="Fee" value={msat(l.fee_msat)} testid="receipt-fee" /> : null}
            <Line label="Expires" value={expiryWords(l.expiry)} testid="receipt-expiry" />
            {l.at ? <Line label="When" value={day(l.at, Date.now() / 1000)} testid="receipt-when" /> : null}
            <Attribution kind={l.attribution} />
          </>
        )}
        {!l.incoming && l.state === "pending" ? (
          <More label="Share payment offer">
            <Qrs text={l.text} testid="receipt-offer-text" />
            <p class="quiet center" data-testid="receipt-offer-says">{l.delivered ? DELIVERED_SAYS : HANDOVER_SAYS}</p>
          </More>
        ) : null}
        {l.receipt ? (
          <>
            <More label="View receipt">
              <Qrs text={l.receipt} testid="receipt-text-out" />
            </More>
            <Actions>
              <Button label="Verify receipt" kind="quiet" onClick={verify} testid="receipt-verify" />
            </Actions>
            {verifyFailure ? <Problem title="Couldn't verify it" failure={verifyFailure} /> : null}
          </>
        ) : null}
        <Actions>
          {props.details ? <Button label="Details" kind="quiet" onClick={props.details} testid="receipt-details" /> : null}
          <Button label="Close" kind="quiet" onClick={props.close} testid="receipt-close" />
        </Actions>
      </div>
    </Sheet>
  );
}

/** Activity's own receipt actions: check a receipt text on its own, save the receipts held, ask the hubs again. */
export function ReceiptTools(props: { receipts: ReceiptLines }) {
  const core = useCore();
  const [verifying, setVerifying] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  if (!core.caps.receipts) return null;
  const lines = props.receipts.lines ?? [];
  const save = async () => {
    const exported = exportReceipts(lines);
    if (!exported) return;
    const how = await shareFile(exported.name, exported.base64, "application/json");
    setSaid(`${how === "shared" ? "Shared" : "Saved"} ${exported.count} ${exported.count === 1 ? "receipt" : "receipts"}.`);
  };
  return (
    <div data-testid="receipt-tools">
      <Actions inline>
        <Button label="Verify receipt" kind="quiet" onClick={() => setVerifying(true)} testid="activity-receipt-verify" />
        <Button label="Export receipts" kind="quiet" onClick={save} disabled={!lines.some((l) => l.receipt)} testid="activity-receipt-export" />
        <Button label={props.receipts.syncing ? "Asking…" : "Refresh receipts"} kind="quiet" onClick={props.receipts.refresh} disabled={props.receipts.syncing} testid="activity-receipt-refresh" />
      </Actions>
      {said ? <p class="hint center" data-testid="receipts-exported">{said}</p> : null}
      {props.receipts.failure ? <Problem title="Couldn't ask your hubs for receipts" failure={props.receipts.failure} /> : null}
      {verifying ? <VerifySheet close={() => setVerifying(false)} /> : null}
    </div>
  );
}

/** A receipt text pasted or scanned, checked on this device: nothing here pays or accepts. */
function VerifySheet(props: { close: () => void }) {
  const core = useCore();
  const [text, setText] = useState("");
  const [scanning, setScanning] = useState(false);
  const [proof, setProof] = useState<ReceiptProof | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const check = async (typed: string | null) => {
    if (!typed) return;
    setFailure(null);
    try {
      const found = await receipts.inspect(core, typed);
      if (found.kind === "proof") setProof(found);
      else setFailure({ kind: "invalid", message: "This is not a signed receipt. To pay or accept it, paste it in Send." });
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  if (proof) {
    return (
      <Sheet title="Verify receipt" close={props.close}>
        <Proof proof={proof} close={props.close} />
      </Sheet>
    );
  }
  const pasted = pastedText(text);
  return (
    <Sheet title="Verify receipt" close={props.close}>
      <Field label="Signed receipt">
        <textarea rows={4} value={text} onInput={(e) => setText(e.currentTarget.value)} placeholder="A licash-proof: receipt" spellcheck={false} autoComplete="off" data-testid="verify-text" />
      </Field>
      {failure ? <Problem title="Couldn't verify it" failure={failure} /> : null}
      <Actions>
        <Button label="Verify" onClick={() => check(pasted)} disabled={!pasted} testid="verify-go" />
        <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="verify-scan" />
      </Actions>
      {scanning ? (
        <ScanSheet
          close={() => setScanning(false)}
          what="Scan a receipt"
          onText={(scanned) => {
            setScanning(false);
            setText(scanned.trim());
            void check(pastedText(scanned));
          }}
        />
      ) : null}
    </Sheet>
  );
}
