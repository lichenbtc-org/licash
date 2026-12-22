// Reviewing a receipt on the way to paying or taking it: what Send opens when
// it reads a `licash:licashreceipt1…` or `licash:licashproof1…` text (or the
// legacy `licash-receipt:` and `licash-proof:`), and what an ordinary
// static Licash payment asks when Require signed receipt is on. Each pays,
// accepts or verifies on its own explicit page; none falls back to another.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { failureOf } from "./core";
import { FeeLine } from "./fee-sheet";
import { compared, shortHost } from "./format";
import { Actions, Button, Field, Group, Info, Line, Problem, Toggle } from "./parts";
import { AcceptPanel, HandoverResult, Proof, ReceiptHead } from "./receipts";
import { useExpiry, useReceiptLines } from "./receipt-lines";
import {
  CONFIRM_PAYMENT,
  HELD_SAYS,
  PAID_ONCE_SAYS,
  REQUIRE_SAYS,
  limitsOf,
  notOfferedWords,
  payFailureWords,
  previewOf,
  receipts,
  requireEligibility,
  signedSendRequest,
  type Checked,
  type ReceiptHandover,
  type ReceiptHub,
  type ReceiptInspection,
  type ReceiptPreview,
  type ReceiptProof,
  type SendRequest,
} from "./receipts-logic";
import type { Failure, Hub, PayQuote } from "./types";

/** A receipt read in Send: an invoice to pay, a payment to accept or a receipt to verify, each on its own page. */
export function ReceiptReview(props: { header: preact.JSX.Element; text: string; inspected: ReceiptInspection | ReceiptProof; recheck: () => Promise<void>; back: () => void }) {
  const i = props.inspected;
  if (i.kind === "proof") {
    return (
      <main class="page" data-testid="receipt-review-proof">
        {props.header}
        <Proof proof={i} close={props.back} />
      </main>
    );
  }
  if (i.kind === "offer") {
    return (
      <main class="page" data-testid="receipt-review-offer">
        {props.header}
        <AcceptPanel text={props.text} inspected={i} recheck={props.recheck} done={props.back} notNow={props.back} />
      </main>
    );
  }
  return <InvoiceReview header={props.header} text={props.text} inspected={i} back={props.back} />;
}

function InvoiceReview(props: { header: preact.JSX.Element; text: string; inspected: ReceiptInspection; back: () => void }) {
  const core = useCore();
  const { refresh } = useReceiptLines();
  const { refund } = useExpiry();
  const hubs = useAnswer<Hub[]>("hubs");
  const [paying, setPaying] = useState(false);
  const i = props.inspected;
  const [preview, setPreview] = useState<ReceiptPreview | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [round, setRound] = useState(0);
  const [handed, setHanded] = useState<ReceiptHandover | null>(null);
  useEffect(() => {
    setPreview(null);
    let live = true;
    receipts.preview(core, props.text).then(
      (p) => live && (setFailure(null), setPreview(p)),
      (e) => {
        const f = failureOf(e);
        if (live) setFailure({ ...f, message: payFailureWords(f.message) });
      },
    );
    return () => {
      live = false;
    };
  }, [core, props.text, round]);
  if (handed) {
    return (
      <main class="page" data-testid="receipt-review-done">
        {props.header}
        <HandoverResult handover={handed} url={i.url} done={props.back} />
      </main>
    );
  }
  const pay = async () => {
    if (!preview || paying) return;
    setPaying(true);
    try {
      setFailure(null);
      setHanded(await receipts.pay(core, props.text, limitsOf(preview)));
    } catch (e) {
      const f = failureOf(e);
      setFailure({ ...f, message: payFailureWords(f.message) });
      setPreview(null);
    } finally {
      refresh();
      setPaying(false);
    }
  };
  return (
    <main class="page" data-testid="receipt-review-invoice">
      {props.header}
      <ReceiptHead amount_msat={i.amount_msat} description={i.description} amountTestid="review-amount" forTestid="for" />
      <Group>
        {(hubs?.length ?? 0) > 1 ? <Line label="Hub" value={shortHost(i.url)} testid="confirm-hub" /> : null}
        {preview ? <FeeLine label="Fee" fee={preview.fee_msat} amount={preview.amount_msat} testid="fee" /> : null}
        {preview ? <Line label="Total" value={compared(preview.amount_msat + preview.fee_msat)} testid="receipt-total" /> : null}
        {preview && preview.locked_msat !== preview.amount_msat + preview.fee_msat ? <Line label="Held" value={compared(preview.locked_msat)} testid="locked" /> : null}
        {preview ? <Line label="Refund if not accepted" value={refund(preview.expiry, preview.url)} testid="confirm-expiry" /> : null}
      </Group>
      {!preview && !failure ? <p class="loading">Asking…</p> : null}
      <p class="quiet wrap with-info" data-testid="paid-once">
        <span>{HELD_SAYS} Pay this invoice once.</span>
        <Info title="Pay once" text={PAID_ONCE_SAYS} />
      </p>
      {failure ? <Problem title="Couldn't go through" failure={failure} /> : null}
      <Actions follow>
        <Button label={paying ? "Confirming…" : CONFIRM_PAYMENT} onClick={pay} disabled={!preview || paying} testid="receipt-confirm" />
        {failure && !preview ? <Button label="Check again" kind="quiet" onClick={() => setRound((n) => n + 1)} /> : null}
        <Button label="Cancel" kind="quiet" onClick={props.back} testid="confirm-cancel" />
      </Actions>
    </main>
  );
}

/** Require signed receipt on the review of an ordinary static Licash payment: eligibility, the signed description, and the terms its preview names. */
export interface RequireReceipt {
  /** The wallet has receipts and there is a Licash payment to ask it of: the switch is shown. */
  offered: boolean;
  /** Whether the toggle can be turned on: one hub pays it, no reference, and that hub holds locks for a signature. */
  eligible: boolean;
  /** Why it can't, in a few words; null when it can. */
  reason: string | null;
  on: boolean;
  set: (on: boolean) => void;
  words: string;
  setWords: (words: string) => void;
  /** Why what is typed can't be sent yet, if on and not. */
  why: string | null;
  preview: ReceiptPreview | null;
  previewFailure: Failure | null;
  /** On, with a preview of exactly what is typed: the one state in which Confirm payment is open. */
  ready: boolean;
  /** Pays as the preview said, only through `receipt_action`: a failure asks for a new preview and is thrown. */
  send: () => Promise<ReceiptHandover>;
}

const PREVIEW_AFTER_MS = 350;

export function useRequireReceipt(quote: PayQuote | null, code: string): RequireReceipt {
  const core = useCore();
  const { refresh } = useReceiptLines();
  const [hubs, setHubs] = useState<ReceiptHub[] | null>(null);
  const [on, setOn] = useState(false);
  const [words, setWords] = useState("");
  const [preview, setPreview] = useState<ReceiptPreview | null>(null);
  const [previewFailure, setPreviewFailure] = useState<Failure | null>(null);
  const [round, setRound] = useState(0);
  const asking = core.caps.receipts && quote !== null;
  useEffect(() => {
    if (!asking || hubs !== null) return;
    let live = true;
    receipts.hubs(core).then(
      (found) => live && setHubs(found),
      () => live && setHubs([]),
    );
    return () => {
      live = false;
    };
  }, [core, asking, hubs]);
  useEffect(() => {
    setOn(false);
    setWords("");
  }, [code]);
  const eligibility = quote && asking ? requireEligibility(quote, hubs) : null;
  const eligible = eligibility?.ok === true;
  const active = on && eligible;
  const request: Checked<SendRequest> | null =
    active && quote && eligibility?.ok ? signedSendRequest(eligibility.value, code, quote.amount_msat, words) : null;
  const key = request?.ok ? JSON.stringify(request.value) : null;
  useEffect(() => {
    setPreview(null);
    setPreviewFailure(null);
    if (!request?.ok) return;
    const asked = previewOf(request.value);
    let live = true;
    const timer = setTimeout(() => {
      receipts.previewStatic(core, asked.url, asked.code, asked.amount_msat, asked.description).then(
        (p) => live && setPreview(p),
        (e) => live && setPreviewFailure(failureOf(e)),
      );
    }, PREVIEW_AFTER_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [core, key, round]);
  return {
    offered: asking,
    eligible,
    reason: eligibility && !eligibility.ok ? notOfferedWords(eligibility.why) : null,
    on: active,
    set: setOn,
    words,
    setWords,
    why: active && request && !request.ok && words !== "" ? request.why : null,
    preview,
    previewFailure,
    ready: active && request?.ok === true && preview !== null,
    send: async () => {
      if (!request?.ok || !preview) throw { kind: "invalid", message: "Wait for the terms of the signed payment." } satisfies Failure;
      const { url, code: to, amount_msat, description } = request.value;
      try {
        return await receipts.send(core, url, to, amount_msat, description, limitsOf(preview));
      } catch (e) {
        setRound((n) => n + 1);
        throw e;
      } finally {
        refresh();
      }
    },
  };
}

/** The switch, always there for a Licash code; off and saying why where the payment can't carry a receipt. Once on, the text that is signed, in place of the note. */
export function RequireReceiptControls(props: { r: RequireReceipt }) {
  const r = props.r;
  if (!r.offered) return null;
  return (
    <>
      <Toggle title="Require signed receipt" sub={r.reason ?? undefined} on={r.on} set={r.set} disabled={!r.eligible} means={REQUIRE_SAYS} testid="require-receipt" />
      {r.on ? (
        <>
          <Field label="For">
            <input value={r.words} onInput={(e) => r.setWords(e.currentTarget.value)} maxLength={160} autoComplete="off" data-testid="receipt-description" />
          </Field>
          {r.why ? <p class="hint" data-testid="receipt-why">{r.why}</p> : null}
          {r.previewFailure ? <Problem title="Couldn't price the signed payment" failure={r.previewFailure} /> : null}
        </>
      ) : null}
    </>
  );
}
