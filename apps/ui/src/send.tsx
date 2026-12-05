// Send: what was pasted read, then an amount if it names none, then what
// it costs, then paid. A Licash address in Licash, a Lightning invoice or
// address through a provider, a Bitcoin address onchain through one; a
// payment pasted is taken.

import { useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { feeOf, msat, parseSats, sat, satsOf } from "./format";
import { ContactPicker, SaveContact } from "./contacts";
import { HandoverActions } from "./handover";
import { ShareWhich, codeName, hasIdentities, useCodes } from "./identities";
import { Actions, AmountField, Button, Copy, Entry, Field, Figures, Group, Host, Line, Outcome, Problem, TopBar, Toggle } from "./parts";
import { useRouter } from "./router";
import type {
  Activity,
  Failure,
  InvoiceQuote,
  LnurlPay,
  Paid,
  PayQuote,
  PayoutQuote,
  Scanned,
} from "./types";

/** What is to be paid, once read, and what paying it costs. */
type Step =
  | { at: "paste" }
  | { at: "amount"; scanned: Scanned; lnurl?: LnurlPay }
  | { at: "code"; quote: PayQuote; amountMsat: number | null }
  | { at: "invoice"; invoice: string; quote: InvoiceQuote }
  | { at: "payout"; quote: PayoutQuote }
  | { at: "trust"; hub: string }
  | { at: "done"; title: string; line: string; waiting?: boolean; handover?: string | null; kept?: boolean; id?: string; code?: string };

export function Send() {
  const core = useCore();
  const router = useRouter();
  const back = () => router.pop();
  const [text, setText] = useState("");
  const [step, setStep] = useState<Step>({ at: "paste" });
  const [amount, setAmount] = useState("");
  const [note, setNote] = useState("");
  // Telling the payee a code of this wallet's: which (0 its own, else an extra code's number).
  const [share, setShare] = useState(false);
  const [shareAs, setShareAs] = useState(0);
  const [choosing, setChoosing] = useState(false);
  const { codes } = useCodes();
  const [failure, setFailure] = useState<Failure | null>(null);
  const pasted = text.trim();

  const attempt = async (work: () => Promise<void>) => {
    setFailure(null);
    try {
      await work();
    } catch (e) {
      const failure = failureOf(e);
      if (failure.kind === "unknown_hub" && typeof failure.url === "string") {
        setStep({ at: "trust", hub: failure.url });
      } else {
        setFailure(failure);
      }
    }
  };

  /** Quote what `scanned` asks, `sats` if it names no amount. */
  const quote = (scanned: Scanned, sats: number | null, lnurl?: LnurlPay) =>
    attempt(async () => {
      switch (scanned.type) {
        case "code":
        case "visit": {
          const amountMsat = scanned.amount_msat ?? (sats ? sats * 1000 : null);
          if (amountMsat === null) return setStep({ at: "amount", scanned });
          const quote = await core.call<PayQuote>("pay_quote", { code: pasted, amount_msat: scanned.amount_msat ? null : amountMsat });
          return setStep({ at: "code", quote, amountMsat: scanned.amount_msat ? null : amountMsat });
        }
        case "invoice":
          return invoiceStep(pasted);
        case "lnurl": {
          const pay = lnurl ?? (await core.call<LnurlPay>("lnurl_pay", { text: pasted }));
          const fixed = pay.min_msat === pay.max_msat ? pay.min_msat : null;
          const amountMsat = fixed ?? (sats ? sats * 1000 : null);
          if (amountMsat === null) return setStep({ at: "amount", scanned, lnurl: pay });
          const invoice = await core.call<string>("lnurl_invoice", { pay, amount_msat: amountMsat });
          return invoiceStep(invoice);
        }
        case "bitcoin": {
          const amountSat = scanned.amount ?? sats;
          if (amountSat === null) return setStep({ at: "amount", scanned });
          const offers = await core.call<PayoutQuote[]>("payout_offers", { address: scanned.address, amount: amountSat, hub: null });
          if (!offers.length) throw { kind: "unavailable", message: "No one pays out onchain for this wallet now" };
          return setStep({ at: "payout", quote: offers[0]! });
        }
        case "payment": {
          const taken = await core.call<Activity>("receive", { payment: pasted, trust: false });
          return setStep({ at: "done", title: "Received", line: msat(taken.amount_msat) });
        }
      }
    });

  const invoiceStep = async (invoice: string) => {
    const offers = await core.call<InvoiceQuote[]>("invoice_offers", { text: invoice });
    if (!offers.length) throw { kind: "unavailable", message: "No one pays this invoice for this wallet now" };
    setStep({ at: "invoice", invoice, quote: offers[0]! });
  };

  const read = () =>
    attempt(async () => {
      const scanned = await core.call<Scanned>("scanned", { text: pasted });
      await quote(scanned, null);
    });

  const header = <TopBar title="Send" back={back} />;
  const problem = failure ? <Problem title="Couldn't pay" failure={failure} /> : null;

  switch (step.at) {
    case "paste":
      return (
        <main class="page" data-testid="send">
          {header}
          <Field label="Pay to">
            <textarea
              rows={4}
              value={text}
              onInput={(e) => setText(e.currentTarget.value)}
              placeholder="A Licash or Bitcoin address, a Lightning invoice or address"
              spellcheck={false}
              autoComplete="off"
              data-testid="pay-to"
            />
          </Field>
          {problem}
          <Actions>
            <Button label="Continue" onClick={read} disabled={!pasted} testid="continue" />
          </Actions>
          <ContactPicker pick={(c) => setText(c.code)} />
        </main>
      );
    case "amount": {
      const sats = parseSats(amount);
      const lnurl = step.lnurl;
      return (
        <main class="page" data-testid="send-amount">
          {header}
          <AmountField label="Amount" value={amount} set={setAmount} testid="amount" />
          {lnurl ? <p class="quiet center wrap">To {lnurl.payee}{lnurl.description ? `: ${lnurl.description}` : ""}</p> : null}
          {lnurl ? <p class="quiet center">From {msat(lnurl.min_msat)} to {msat(lnurl.max_msat)}</p> : null}
          {problem}
          <Actions>
            <Button label="Review" onClick={() => quote(step.scanned, sats, lnurl)} disabled={!sats} testid="review" />
          </Actions>
        </main>
      );
    }
    case "code": {
      const q = step.quote;
      const pay = () =>
        attempt(async () => {
          const paid = await core.call<Paid>("pay", { code: pasted, amount_msat: step.amountMsat, note: note.trim() || null, share: share ? shareAs : null });
          setStep({ at: "done", title: "Sent", line: msat(paid.amount_msat), handover: paid.handover, kept: paid.kept, id: paid.id, code: pasted });
        });
      return (
        <Review header={header} problem={problem} onPay={pay} amountMsat={q.amount_msat} feeMsat={q.fee_msat + q.swap_fee_msat} from={q.hub}>
          <Field label="A note for them (optional)">
            <input value={note} maxLength={140} onInput={(e) => setNote(e.currentTarget.value)} />
          </Field>
          {hasIdentities(core) ? (
            <>
              <Toggle
                title="Share my address"
                sub={share ? "They'll know it's you" : "They won't know who paid"}
                on={share}
                set={setShare}
                means="Tells them your Licash address, so they know the payment is from you and can pay you back. Anyone they show it to can link it to you."
                testid="share-address"
              />
              {share && codes.length ? <Entry title="Share as" value={codeName(shareAs, codes)} onClick={() => setChoosing(true)} testid="share-as" /> : null}
              {choosing ? <ShareWhich codes={codes} close={() => setChoosing(false)} pick={(i) => (setShareAs(i), setChoosing(false))} /> : null}
            </>
          ) : null}
        </Review>
      );
    }
    case "invoice": {
      const q = step.quote;
      const pay = () =>
        attempt(async () => {
          const args = { text: step.invoice, hub: q.hub, provider: q.provider.url, max_fee_msat: q.provider.fee_msat, lock_fee_msat: q.provider.lock_fee_msat };
          const paid = await core.call<Activity>("pay_invoice_via", args);
          const waiting = paid.state === "pending";
          setStep({ at: "done", title: waiting ? "On its way" : "Sent", line: msat(paid.amount_msat), waiting });
        });
      return (
        <Review header={header} problem={problem} onPay={pay} amountMsat={q.amount_msat} feeMsat={q.fee_msat} from={q.hub}>
          {q.description ? <Line label="For" value={q.description} /> : null}
        </Review>
      );
    }
    case "payout": {
      const q = step.quote;
      const pay = () =>
        attempt(async () => {
          const paid = await core.call<Activity>("pay_out", { quote: q });
          setStep({ at: "done", title: "On its way", line: `${sat(paid.amount_msat / 1000)} onchain`, waiting: true });
        });
      return <Review header={header} problem={problem} onPay={pay} amountMsat={q.amount * 1000} feeMsat={q.fee_msat} from={q.hub} />;
    }
    case "trust":
      return (
        <main class="page" data-testid="send-trust">
          {header}
          <Outcome mark="waiting" title="A payment at a hub" line="A hub you don't trust yet holds it. Trust it to take the payment.">
            <p class="line-text">
              <Host url={step.hub} />
            </p>
            <Button
              label="Trust this hub and take it"
              onClick={() =>
                attempt(async () => {
                  const taken = await core.call<Activity>("receive", { payment: pasted, trust: true });
                  setStep({ at: "done", title: "Received", line: msat(taken.amount_msat) });
                })
              }
              testid="trust"
            />
          </Outcome>
          {problem}
        </main>
      );
    case "done":
      return (
        <main class="page" data-testid="send-done">
          {header}
          <Outcome mark={step.waiting ? "waiting" : "done"} title={step.title} line={step.line} cheer>
            {step.kept ? <p class="line-text">Kept at their hub for them to collect</p> : null}
            {step.handover != null ? (
              <Group title="Hand this to the payee">
                <div class="stack">
                  <Copy text={step.handover} testid="handover" />
                  <HandoverActions id={step.id ?? "payment"} text={step.handover} />
                </div>
              </Group>
            ) : null}
            {step.code ? <SaveContact code={step.code} /> : null}
            <Button label="Done" onClick={back} testid="done" />
          </Outcome>
        </main>
      );
  }
}

function Review(props: {
  header: preact.JSX.Element;
  problem: preact.JSX.Element | null;
  onPay: () => Promise<void>;
  amountMsat: number;
  feeMsat: number;
  /** The hub's URL. */
  from: string;
  children?: preact.ComponentChildren;
}) {
  return (
    <main class="page" data-testid="send-review">
      {props.header}
      <Figures sats={satsOf(props.amountMsat)} testid="review-amount" />
      <Group>
        <Line label="Fee" value={feeOf(props.feeMsat, props.amountMsat)} testid="fee" />
        <Line label="Total" value={msat(props.amountMsat + props.feeMsat)} testid="total" />
        <Line label="From" value={<Host url={props.from} />} />
        {props.children}
      </Group>
      {props.problem}
      <Actions>
        <Button label="Pay" onClick={props.onPay} testid="pay" />
      </Actions>
    </main>
  );
}
