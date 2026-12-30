// Send: what was pasted read, then an amount if it names none, then what
// it costs, then paid. A Licash address in Licash, a Lightning invoice or
// address through a provider, a Bitcoin address onchain through one; a
// payment pasted is taken.

import { useEffect, useState } from "preact/hooks";
import { attemptFetch, dropFetchWords } from "./bearer-logic";
import { BearerTake, MakeBearer } from "./bearer";
import { useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { ALREADY_RECEIVED, alreadyReceived, paymentText } from "./handed";
import { FeeLine } from "./fee-sheet";
import { highFee, invoiceFee, payoutFee, usualFeeMsat } from "./fees";
import { PickFile } from "./files";
import { compared, feeOf, msat, msatOf, parseSats, satsOf, shortHost } from "./format";
import { COIN_SEND_FINAL, COINS_INSTEAD_ACTION, COINS_INSTEAD_SAYS, COINS_INSTEAD_TITLE, coinsInstead } from "./coin-send-logic";
import { ContactPicker, SaveContact } from "./contacts";
import { HandoverActions } from "./handover";
import { ShareWhich, codeName, hasIdentities, useCodes } from "./identities";
import { Actions, AmountField, Button, Copy, Entry, Field, Figures, Group, Host, Line, Outcome, Problem, Qr, Say, Segmented, TopBar, Toggle } from "./parts";
import { Providers } from "./providers";
import { NO_QR, readImage } from "./qr-decode";
import { NOT_LICASH } from "./receive-logic";
import { ScanSheet, useImageTarget } from "./scanner";
import { useAdvanced } from "./prefs";
import { Trail, useTrail } from "./trail";
import { useExpiry } from "./receipt-lines";
import { ReceiptReview, RequireReceiptControls, useRequireReceipt } from "./receipt-review";
import { HandoverResult } from "./receipts";
import { CONFIRM_PAYMENT, HELD_SAYS, isReceiptText, receipts, type ReceiptHandover, type ReceiptInspection, type ReceiptProof } from "./receipts-logic";
import { useRouter } from "./router";
import {
  ADDING,
  ADDRESS_OR_INVOICE,
  BEARER_NOTE,
  FINISHES_BY_ITSELF,
  addable,
  arrives,
  contractEndsSoonSaid,
  explain,
  heldBack,
  lack,
  noHub,
  noPayout,
  nearestAllowed,
  noteSent,
  nothingAfterFees,
  payoutFailedSaid,
  payoutLeastSaid,
  payoutOffer,
  sendIntent,
  shortAddress,
  shortCode,
  spikeLeast,
  takes,
  takesWords,
} from "./send-logic";
import { blockSeconds, blocksSpan, heldSub } from "./vault-logic";
import { raises } from "./settings-hubs";
import { AddFirst, NothingYet, OutsideRange, TypedAmount } from "./send-short";
import type {
  Activity,
  Balance,
  BearerDropScanned,
  BearerScanned,
  ContractOffer,
  ContractQuote,
  Contract,
  Failure,
  FeesRaised,
  Hub,
  InvoiceQuote,
  LnurlPay,
  Paid,
  PayOffer,
  PayQuote,
  PayoutQuote,
  PayoutRange,
  Scanned,
  SendableCoin,
} from "./types";

/** The failures `attempt` asks about, as a payment's own page: not a failure to say (Send.kt `unpaid`). */
const ASKED = ["unknown_hub", "fee_rose", "fees_raised", "note_unkept"];

/** What is to be paid, once read, and what paying it costs. */
type Step =
  | { at: "paste" }
  | { at: "amount"; scanned: Scanned; lnurl?: LnurlPay }
  /** A code to pay in notes asking no amount: typed, with what it will cost; `visit` at a hub not added. */
  | { at: "paying"; visit: boolean }
  /** Too little to pay with, but bitcoin held or coming: added first, protected if a vault is offered. */
  | { at: "short"; why: string; notes: number; canAdd: boolean; offered: ContractQuote | null; coins: boolean }
  /** Too little to pay with, and nothing held at all. */
  | { at: "nothing"; why: string }
  /** No provider pays out as much as asked: about `most` sat instead. */
  | { at: "outside-range"; range: PayoutRange; address: string; asked: number | null; nearest: number | null }
  | { at: "code"; quote: PayQuote; amountMsat: number | null; provider?: string; through?: string }
  | { at: "invoice"; invoice: string; quote: InvoiceQuote; address?: string }
  | { at: "address"; address: string }
  | { at: "payout"; quote: PayoutQuote; asked: number | null }
  | { at: "trust"; hub: string }
  /** A bearer note read: what taking it gives. */
  | { at: "bearer"; scanned: BearerScanned }
  /** A bearer note left on relays, not fetched yet: fetching tells them this device's address. */
  | { at: "bearer-drop"; scanned: BearerDropScanned }
  /** A receipt read: an invoice to pay, a payment to accept or a receipt to verify, each reviewed on its own page. */
  | { at: "receipt"; text: string; inspected: ReceiptInspection | ReceiptProof }
  /** A payment locked for a signed receipt: what to hand the recipient, if it did not go by itself. */
  | { at: "receipt-done"; handover: ReceiptHandover; url: string | null }
  /** A question, or a failure that has its own page: what to do about it, or leave. */
  | { at: "ask"; title: string; why: string; action: string; act: () => void }
  | { at: "done"; title: string; line: string; waiting?: boolean; handover?: string | null; kept?: boolean; id?: string; code?: string; progress?: Activity };

export function Send() {
  const wallet = useCore();
  const router = useRouter();
  const state = useHostState();
  const [advanced] = useAdvanced();
  const { trail, act, core } = useTrail(wallet);
  const { settle, dismiss } = act;
  const intent = sendIntent(router.route.sub);
  const cashOut = intent.cashOut ?? null;
  const bearerOnly = intent.bearerOnly ?? false;
  const secs = blockSeconds(state?.network ?? null);
  const hubs = useAnswer<Hub[]>("hubs");
  const back = () => router.pop();
  const [text, setText] = useState(intent.link ?? "");
  // Read what is in the field: asked by a link or a file, once its text is set.
  const [reading, setReading] = useState(intent.link ? 1 : 0);
  const [step, setStep] = useState<Step>({ at: "paste" });
  const [amount, setAmount] = useState(intent.amount ? intent.amount.toLocaleString("en-US") : "");
  const [note, setNote] = useState("");
  // This wallet's own address, once cashing out to it.
  const [own, setOwn] = useState<string | null>(intent.own ?? null);
  // Telling the payee a code of this wallet's: which (0 its own, else an extra code's number).
  const [share, setShare] = useState(false);
  const [shareAs, setShareAs] = useState(0);
  const [choosing, setChoosing] = useState(false);
  const { codes } = useCodes();
  const [failure, setFailure] = useState<{ title: string; failure: Failure } | null>(null);
  const pasted = text.trim();
  // What providers pay out to the address being paid, once known: said on the amount step (Send.kt `addressRange`).
  const [addressRange, setAddressRange] = useState<PayoutRange | null>(null);
  const addressing = step.at === "address" ? step.address : null;
  useEffect(() => {
    setAddressRange(null);
    if (addressing === null) return;
    let live = true;
    wallet.call<PayoutRange | null>("payout_range", { address: addressing, hub: cashOut }).then((r) => live && setAddressRange(r), () => {});
    return () => {
      live = false;
    };
  }, [addressing]);
  const [payee, setPayee] = useState<string | null>(null);
  const referenced = step.at === "code" && Boolean(step.quote.reference);

  /** Said in the app's words, as Android's `explain` has it. */
  const fail = (failure: Failure, title = "Couldn't pay") => {
    settle("failed");
    setFailure({ title, failure: { ...failure, message: explain(failure) } });
  };

  /** Run `work`; what fails is said, or asked about where the wallet says what to do: `again` pays once approved, `requote` sees the new price. */
  const attemptWork = async (work: () => Promise<void>, again?: () => Promise<void>, requote?: () => Promise<void>) => {
    setFailure(null);
    try {
      await work();
    } catch (e) {
      settle("failed");
      const failure = failureOf(e);
      if (failure.kind === "unknown_hub" && typeof failure.url === "string") {
        setStep({ at: "trust", hub: failure.url });
      } else if (failure.kind === "fee_rose" && requote) {
        const agreed = Number(failure.agreed_msat);
        const asked = Number(failure.asked_msat);
        setStep({
          at: "ask",
          title: "The fee went up",
          why: `The fee went up from ${msat(agreed)} to ${msat(asked)} since it was quoted. Nothing was paid: see the new price to accept it.`,
          action: "See new price",
          act: () => void attempt(requote),
        });
      } else if (failure.kind === "fees_raised" && typeof failure.hub === "string" && again) {
        const raised = (await core.call<FeesRaised[]>("fees_raised").catch(() => [])).find((r) => r.hub === failure.hub);
        if (!raised) return fail(failure);
        setStep({
          at: "ask",
          title: "Approve higher fees?",
          why: `${shortHost(raised.hub)} raised its fees since your contract there opened.\n\n${raises(raised).map((r) => `${r.what}: ${r.now}, was ${r.agreed}`).join("\n")}`,
          action: "Approve and pay",
          act: () =>
            void attempt(async () => {
              await core.call("approve_fees", { hub: raised.hub, charged: raised.charged });
              await again();
            }),
        });
      } else if (failure.kind === "note_unkept" && typeof failure.hub === "string" && again && !referenced) {
        setStep({
          at: "ask",
          title: "Send without the note?",
          why: `${shortHost(failure.hub)} can't carry a note with a payment. They would get the payment, but not your note${share ? " or your address." : "."}`,
          action: "Send without the note",
          act: () => {
            setNote("");
            setShare(false);
            void attempt(again);
          },
        });
      } else {
        fail(failure);
      }
    }
  };

  /** `attemptWork` as one action of the trail: `joining` it runs within the action under way (the one that asked), else a new one takes over from any other. */
  const attempt = (work: () => Promise<void>, again?: () => Promise<void>, requote?: () => Promise<void>, joining = false) => act(() => attemptWork(work, again, requote), joining);

  /** The step for a payment that found too little to pay with, as Android's `tooLittle`; null if it failed some other way. */
  const tooLittle = async (failure: Failure, coins = false): Promise<Step | null> => {
    const b = await core.call<Balance>("balance").catch(() => null);
    if (!b) return null;
    const insufficient = failure.kind === "insufficient" || nothingAfterFees(failure);
    const offer = core.caps.vaults ? await core.call<ContractOffer | null>("contract_offer").catch(() => null) : null;
    const contracts = core.caps.vaults ? await core.call<Contract[]>("contracts").catch(() => []) : [];
    const opening = contracts.some((c) => c.state.type === "opening");
    const coming = (state?.incoming ?? []).reduce((n, a) => n + a.amount_msat, 0);
    const bitcoin = (b.onchain + b.moving + b.opening) * 1000 + coming;
    const why = [explain(failure), heldBack(insufficient, b.reserved)].filter(Boolean).join(" ");
    switch (lack(insufficient, noHub(failure), b.notes_msat, bitcoin, offer?.type === "quoted")) {
      case "offer":
      case "bitcoin":
        return {
          at: "short",
          why,
          notes: b.notes_msat,
          canAdd: core.caps.onchain && addable(b, opening),
          offered: offer?.type === "quoted" && !opening ? offer.quote : null,
          coins,
        };
      case "nothing":
        return { at: "nothing", why };
      case "other":
        return null;
    }
  };

  /** Run a quote: one that finds too little to pay with goes to what to do about it, undefined then. */
  const short = async <T,>(work: () => Promise<T>): Promise<T | undefined> => {
    try {
      return await work();
    } catch (e) {
      const next = await tooLittle(failureOf(e));
      if (!next) throw e;
      settle("failed");
      setStep(next);
      return undefined;
    }
  };

  /** Quote what `scanned` asks, `asked` msat if it names no amount. */
  const quote = (scanned: Scanned, asked: number | null, lnurl?: LnurlPay, joining = false) =>
    attempt(async () => {
      if (cashOut && scanned.type !== "bitcoin") {
        return fail({ kind: "invalid", message: "To cash out, scan or paste an onchain address." }, "Not an onchain address");
      }
      // Taking a bearer note: nothing else is read.
      if (bearerOnly && scanned.type !== "bearer" && scanned.type !== "bearer_drop") return fail({ kind: "invalid", message: "This is not a bearer note." }, "Not a bearer note");
      switch (scanned.type) {
        case "visit":
          // Their hub is not one of this wallet's: asked first.
          return setStep({
            at: "ask",
            title: "Pay at their hub?",
            why: "Their hub is not one of yours.",
            action: "Pay there",
            act: () =>
              scanned.amount_msat === null && asked === null
                ? setStep({ at: "paying", visit: true })
                : void quote({ type: "code", amount_msat: scanned.amount_msat, notes: true, reference: scanned.reference, memo: scanned.memo }, asked),
          });
        case "code": {
          // A code of a hub not one of those used, with no onchain address beside it (Send.kt).
          if (!scanned.notes) return fail({ kind: "invalid", message: "This address names no hub you use, and no onchain address to pay." }, "Can't pay this");
          const amountMsat = scanned.amount_msat ?? asked;
          if (amountMsat === null) return setStep({ at: "paying", visit: false });
          const quote = await short(() => core.call<PayQuote>("pay_quote", { code: pasted, amount_msat: scanned.amount_msat ? null : amountMsat }));
          if (!quote) return;
          return setStep({ at: "code", quote, amountMsat: scanned.amount_msat ? null : amountMsat });
        }
        case "invoice":
          return invoiceStep(pasted);
        case "lnurl": {
          const pay = lnurl ?? (await core.call<LnurlPay>("lnurl_pay", { text: pasted }));
          const fixed = pay.min_msat === pay.max_msat ? pay.min_msat : null;
          const amountMsat = fixed ?? asked;
          if (amountMsat === null) return setStep({ at: "amount", scanned, lnurl: pay });
          const invoice = await core.call<string>("lnurl_invoice", { pay, amount_msat: amountMsat });
          return short(() => invoiceStep(invoice, pay.payee.includes("@") ? pay.payee : undefined));
        }
        case "bitcoin":
          return payoutStep(scanned.address, scanned.amount ?? (asked === null ? null : satsOf(asked)), scanned.amount !== null || asked !== null);
        case "bearer":
          return setStep({ at: "bearer", scanned });
        case "bearer_drop":
          return setStep({ at: "bearer-drop", scanned });
        case "payment": {
          try {
            const taken = await core.call<Activity>("receive", { payment: pasted, trust: false });
            return setStep({ at: "done", title: "Received", line: msat(taken.amount_msat) });
          } catch (e) {
            // Delivered before: nothing went wrong, and nothing more is to be done (Send.kt `AlreadyHeld`).
            if (alreadyReceived(failureOf(e))) return setStep({ at: "done", title: "Already received", line: ALREADY_RECEIVED });
            throw e;
          }
        }
      }
    }, undefined, undefined, joining);

  /** The contract at `hub` ends too soon for the payout: renewed on the hub's page first (Send.kt `Step.ContractEnds`). */
  const contractEnds = (hub: string): Step => ({
    at: "ask",
    title: "Can't send yet",
    why: contractEndsSoonSaid(hub),
    action: "Renew",
    act: () => router.push({ page: "money", sub: heldSub(hub) }),
  });

  /** To Money's onchain page, where a coin is sent whole. */
  const seeCoins = () => router.push({ page: "money", sub: "onchain" });

  /** An address to pay: its amount first if none is named, `asked` sat or all of it. */
  const payoutStep = async (address: string, asked: number | null, chosen: boolean) => {
    if (!chosen) return setStep({ at: "address", address });
    let quote: PayoutQuote;
    try {
      quote = await core.call<PayoutQuote>("payout_quote", { address, amount: asked, hub: cashOut });
    } catch (e) {
      settle("failed");
      const failure = failureOf(e);
      // An amount outside what providers pay out: said with the range, the nearest allowed to send instead.
      // The contract at the hub ends too soon for any lock the payout needs: renewed first, not tried again.
      if (failure.kind === "contract_ends_soon") return setStep(contractEnds(String(failure.hub)));
      const said = failure.kind === "outside_range" ? { least: Number(failure.least), most: Number(failure.most) } : null;
      // The range the notes held pay, if any, to offer the nearest allowed.
      const held = said || noPayout(failure) ? await core.call<PayoutRange | null>("payout_range", { address, hub: cashOut }).catch(() => null) : null;
      const range = said ?? held;
      const nearest = nearestAllowed(asked, held);
      if (range !== null && (said !== null || nearest !== null)) return setStep({ at: "outside-range", range, address, asked, nearest });
      // The coins held onchain can still be sent, one at a time, from the Onchain page, whatever stops Licash paying this address.
      const coins = core.caps.onchain ? await core.call<SendableCoin[]>("sendable_coins").catch(() => []) : [];
      // Nothing in Licash to pay from, or no provider to pay it out: the coins are the way.
      if (coinsInstead(failure, coins.length)) {
        return setStep({ at: "ask", title: COINS_INSTEAD_TITLE, why: COINS_INSTEAD_SAYS, action: COINS_INSTEAD_ACTION, act: seeCoins });
      }
      // Too little in the balance: adding the coins is offered first, sending one is the other way.
      const next = await tooLittle(failure, coins.length > 0);
      if (next) return setStep(next);
      return fail(failure, "Can't send onchain");
    }
    setStep({ at: "payout", quote, asked });
  };

  const invoiceStep = async (invoice: string, address?: string) => {
    const offers = await core.call<InvoiceQuote[]>("invoice_offers", { text: invoice });
    if (!offers.length) throw { kind: "unavailable", message: "No one pays this invoice for this wallet now" };
    setStep({ at: "invoice", invoice, quote: offers[0]!, address });
  };

  const receiptText = wallet.caps.receipts && !cashOut && !bearerOnly && isReceiptText(pasted);
  const read = () =>
    attempt(async () => {
      if (receiptText) return setStep({ at: "receipt", text: pasted, inspected: await receipts.inspect(core, pasted) });
      const scanned = await core.call<Scanned>("scanned", { text: pasted });
      await quote(scanned, null, undefined, true);
    });

  useEffect(() => {
    if (reading) void read();
  }, [reading]);

  /** What a QR code said (scanned, or in an image): read as if pasted, then Continue. */
  const fromScan = (found: string) => {
    setText(found.trim());
    setReading((n) => n + 1);
  };

  // An image pasted into the field or dropped on it: its code read; null, something else dropped.
  const [scanning, setScanning] = useState(false);
  // The first step's other mode: a bearer note made, in place of paying (Send.kt `bearerMode`).
  const [bearerMode, setBearerMode] = useState(false);
  const image = useImageTarget(async (file) => {
    setFailure(null);
    const found = file ? await readImage(file) : null;
    if (found) return fromScan(found);
    fail({ kind: "invalid", message: file ? NO_QR : "Drop an image of a QR code." }, "Couldn't read it");
  });

  // Whom a code pays, to check before paying: a contact's name, else the code shortened.
  const code = step.at === "code" || (step.at === "paying" && !step.visit) ? pasted : null;
  useEffect(() => {
    setPayee(null);
    if (code === null || !core.caps.contacts) return;
    wallet.call<{ name: string } | null>("contact_of", { code }).then((c) => setPayee(c?.name ?? null), () => {});
  }, [code]);

  const required = useRequireReceipt(step.at === "code" && !cashOut && !intent.own && !bearerOnly ? step.quote : null, pasted);
  const { refund } = useExpiry();

  const header = <TopBar title={bearerOnly ? "Receive" : cashOut || intent.own ? "Cash out" : "Send"} back={back} />;
  /** What is under the screen: the stages of the action under way, or the failure of the last. */
  const problem = (
    <>
      {trail ? <Trail trail={trail} dismiss={dismiss} /> : null}
      {failure ? <Problem title={failure.title} failure={failure.failure} /> : null}
    </>
  );
  const several = (hubs?.length ?? 0) > 1;
  // Whom a code pays: a contact's name, else the code shortened.
  const toWhom = payee ?? shortCode(pasted);

  switch (step.at) {
    case "paste": {
      // Money in text, for whoever has it, is a mode of its own: not what most come for.
      const modes =
        cashOut || intent.own || bearerOnly ? null : (
          <Segmented
            name="mode"
            label="Send to"
            options={[
              { value: "someone", label: ADDRESS_OR_INVOICE, testid: "mode-someone" },
              { value: "bearer", label: BEARER_NOTE, testid: "mode-bearer" },
            ]}
            chosen={bearerMode ? "bearer" : "someone"}
            choose={(m) => setBearerMode(m === "bearer")}
          />
        );
      if (modes && bearerMode) {
        // Straight to an amount; past notes are in Activity.
        return <MakeBearer header={header} modes={modes} done={back} moved={(moved) => setStep({ at: "done", title: `Adding ${msat(moved.amount_msat)}`, line: ADDING, waiting: true })} />;
      }
      return (
        <main class="page" data-testid="send">
          {header}
          {modes}
          {cashOut ? (
            <Actions inline>
              <Button
                label="To this wallet"
                testid="to-own"
                onClick={() =>
                  attempt(async () => {
                    const address = await core.call<string>("bitcoin_address");
                    setOwn(address);
                    setStep({ at: "address", address });
                  })
                }
              />
            </Actions>
          ) : null}
          <Field label={bearerOnly ? "Bearer note" : cashOut ? "Or an address to pay" : "Address or invoice"}>
            <textarea
              rows={4}
              value={text}
              onInput={(e) => setText(e.currentTarget.value)}
              placeholder={bearerOnly ? "A bearer note" : cashOut ? "A Bitcoin address" : "A Licash or Bitcoin address, a Lightning invoice or address"}
              spellcheck={false}
              autoComplete="off"
              data-testid="pay-to"
              class={image.dropping ? "dropping" : undefined}
              {...image.target}
            />
          </Field>
          {problem}
          <Actions follow>
            <Button label="Continue" onClick={read} disabled={!pasted} testid="continue" />
            <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="scan" />
            {typeof navigator !== "undefined" && navigator.clipboard?.readText ? (
              <Button label="Paste" kind="quiet" onClick={() => void navigator.clipboard.readText().then((t) => t.trim() && setText(t.trim()), () => {})} testid="paste" />
            ) : null}
            {cashOut || bearerOnly ? null : (
              <PickFile
                label="Open a payment file"
                testid="open-file"
                chosen={async ([file]) => {
                  const held = await paymentText(file!);
                  if (held === null) return fail({ kind: "invalid", message: NOT_LICASH }, "Couldn't read it");
                  setText(held);
                  setReading((n) => n + 1);
                }}
              />
            )}
          </Actions>
          {cashOut || bearerOnly ? null : <ContactPicker pick={(c) => setText(c.code)} />}
          {scanning ? <ScanSheet close={() => setScanning(false)} onText={fromScan} what={cashOut ? "Scan an address" : "Scan"} continuous={!cashOut} /> : null}
        </main>
      );
    }
    case "amount": {
      const typed = msatOf(amount);
      const asked = typed !== null && typed > 0 ? typed : null;
      const lnurl = step.lnurl;
      const ok = lnurl ? takes(lnurl, asked) : asked !== null;
      return (
        <main class="page" data-testid="send-amount">
          {header}
          <AmountField label="Amount" value={amount} set={setAmount} testid="amount" />
          {lnurl ? <p class="quiet center wrap" data-testid="to">To {lnurl.payee}</p> : null}
          {lnurl?.description ? <p class="quiet center wrap" data-testid="for">{lnurl.description}</p> : null}
          {lnurl ? (
            <p class={asked && !ok ? "hint error center" : "quiet center"} data-testid="takes">
              {takesWords(lnurl)}
            </p>
          ) : null}
          {problem}
          <Actions follow>
            <Button label="Review" onClick={() => quote(step.scanned, asked, lnurl)} disabled={!ok} testid="review" />
          </Actions>
        </main>
      );
    }
    case "paying":
      return (
        <TypedAmount
          header={header}
          problem={problem}
          code={pasted}
          to={toWhom}
          hubs={hubs}
          visit={step.visit}
          amount={amount}
          set={setAmount}
          next={(asked) => void quote({ type: "code", amount_msat: null, notes: true }, asked)}
          all={() =>
            void attempt(async () => {
              const all = await short(() => core.call<PayQuote>("pay_all_quote", { code: pasted }));
              if (all) setStep({ at: "code", quote: all, amountMsat: all.amount_msat });
            })
          }
        />
      );
    case "address": {
      const sats = parseSats(amount);
      const mine = step.address === own;
      return (
        <main class="page" data-testid="send-address">
          {header}
          <AmountField label="Amount" value={amount} set={setAmount} testid="amount" wholeSat />
          <p class="quiet center wrap" data-testid="to">
            {mine ? "To this wallet" : `To ${shortAddress(step.address)}`}
          </p>
          {addressRange ? (
            <p class="quiet center wrap" data-testid="least">
              {payoutLeastSaid(addressRange)}
            </p>
          ) : null}
          {problem}
          <Actions follow>
            <Button label="Continue" onClick={() => attempt(() => payoutStep(step.address, sats, true))} disabled={!sats} testid="continue" />
            <Button label={cashOut ? "Cash out all" : "Send all"} kind="quiet" onClick={() => attempt(() => payoutStep(step.address, null, true))} testid="all" />
          </Actions>
        </main>
      );
    }
    case "code": {
      const q = step.quote;
      const swap = q.swap_from;
      const pay = (): Promise<void> =>
        attempt(
          async () => {
            const paid = await core.call<Paid>("pay", { code: pasted, amount_msat: step.amountMsat, note: noteSent(q, note), share: share ? shareAs : null, max_fee_msat: q.fee_msat });
            setStep({ at: "done", title: "Sent", line: msat(paid.amount_msat), handover: paid.handover, kept: paid.kept, id: paid.id, code: pasted });
          },
          pay,
          async () => {
            const quote = await core.call<PayQuote>("pay_quote", { code: pasted, amount_msat: step.amountMsat });
            setStep({ at: "code", quote, amountMsat: step.amountMsat });
          },
        );
      const signed = required.on;
      const payReceipt = () =>
        attempt(async () => {
          setStep({ at: "receipt-done", handover: await required.send(), url: required.preview?.url ?? null });
        });
      const high = swap ? highFee(q.swap_fee_msat, q.swapped_msat, usualFeeMsat(q.swapped_msat)) : null;
      const through = async (): Promise<(ReturnType<typeof payoutOffer> & { choose: () => void })[]> => {
        const offers = (await core.call<PayOffer[]>("pay_offers", { code: pasted, amount_msat: step.amountMsat })).filter((o) => o.provider !== null);
        const current = step.provider ?? offers[0]?.provider;
        return offers.map((o) => {
          const name = o.provider_name ?? shortHost(o.provider!);
          return {
            name,
            cost: feeOf(o.quote.fee_msat, o.quote.amount_msat),
            detail: o.known ? "used before" : null,
            current: o.provider === current,
            choose: () =>
              void attempt(async () => {
                const chosen = await core.call<PayQuote>("choose_pay_offer", { code: pasted, amount_msat: step.amountMsat, provider: o.provider });
                setStep({ at: "code", quote: chosen, amountMsat: step.amountMsat, provider: o.provider!, through: name });
              }),
          };
        });
      };
      return (
        <Review
          header={header}
          problem={problem}
          onPay={signed ? payReceipt : pay}
          action={signed ? CONFIRM_PAYMENT : undefined}
          confirmTestid={signed ? "receipt-confirm" : undefined}
          disabled={signed && !required.ready}
          locked={signed ? required.preview?.locked_msat : undefined}
          amountMsat={q.amount_msat}
          feeMsat={signed ? required.preview?.fee_msat : q.fee_msat + q.swap_fee_msat}
          arrives={signed ? undefined : swap ? "Shortly" : "Instantly"}
          head={
            <>
              {!q.trusted ? (
                <p class="quiet center wrap" data-testid="not-added">
                  At {shortHost(q.hub)}, a hub you have not added
                </p>
              ) : null}
              {high ? (
                <p class="hint error center" data-testid="high-fee">
                  {high}
                </p>
              ) : null}
            </>
          }
          to={toWhom}
          rows={
            <>
              {swap ? <Line label="Moved first" value={`${msat(q.swapped_msat)} from ${shortHost(swap)}`} testid="moves" /> : null}
              {advanced && step.through ? <Line label="Through" value={step.through} testid="through" /> : null}
              {q.memo ? <Line label="For" value={q.memo} testid="memo" /> : null}
              {q.reference ? <Line label="Reference" value={q.reference} testid="reference" /> : null}
              {signed && required.preview ? <Line label="Refund if not accepted" value={refund(required.preview.expiry, required.preview.url)} testid="expires" /> : null}
            </>
          }
          foot={signed && required.preview ? <p class="quiet wrap" data-testid="held-says">{HELD_SAYS}</p> : null}
          providers={advanced && swap ? <Providers load={through} /> : null}
        >
          <RequireReceiptControls r={required} />
          {signed ? null : (
            <>
          {q.reference ? null : (
            <Field label="A note for them (optional)">
              <input value={note} maxLength={140} onInput={(e) => setNote(e.currentTarget.value)} />
            </Field>
          )}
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
            </>
          )}
        </Review>
      );
    }
    case "invoice": {
      const q = step.quote;
      const pay = (): Promise<void> =>
        attempt(
          async () => {
            const args = { text: step.invoice, lightning_address: step.address ?? null, hub: q.hub, provider: q.provider.url, max_fee_msat: q.provider.fee_msat, lock_fee_msat: q.provider.lock_fee_msat };
            const paid = await core.call<Activity>("pay_invoice_via", args);
            const waiting = paid.state === "pending";
            if (paid.state !== "done") settle(paid.state);
            setStep({ at: "done", title: waiting ? "Under way" : "Paid", line: waiting ? FINISHES_BY_ITSELF : msat(paid.amount_msat), waiting, progress: waiting ? paid : undefined });
          },
          pay,
          async () => invoiceStep(step.invoice, step.address),
        );
      const high = highFee(q.provider.fee_msat, q.amount_msat, usualFeeMsat(q.amount_msat));
      const offers = async () =>
        (await core.call<InvoiceQuote[]>("invoice_offers", { text: step.invoice })).map((o) => ({
          name: o.provider.name ?? shortHost(o.provider.url),
          cost: feeOf(o.fee_msat, o.amount_msat),
          detail: `from ${shortHost(o.hub)}`,
          current: o.provider.url === q.provider.url && o.hub === q.hub,
          choose: () => setStep({ ...step, quote: o }),
        }));
      return (
        <Review
          header={header}
          problem={problem}
          onPay={pay}
          amountMsat={q.amount_msat}
          feeMsat={q.fee_msat}
          arrives="In seconds"
          parts={invoiceFee(q)}
          to={step.address}
          head={
            <>
              {q.description ? <p class="center wrap" data-testid="for">{q.description}</p> : null}
              {high ? (
                <p class="hint error center" data-testid="high-fee">
                  {high}
                </p>
              ) : null}
            </>
          }
          rows={
            <>
              <Line label="From" value={<Host url={q.hub} />} />
              <Line label="Through" value={q.provider.name ?? <Host url={q.provider.url} />} testid="through" />
            </>
          }
          foot={
            <p class="quiet center wrap" data-testid="refund-wait">
              If the provider declines or fails the payment, your sats come back by themselves, in about {blocksSpan(q.provider.refund_blocks, secs)}.
            </p>
          }
          providers={advanced ? <Providers load={offers} /> : null}
        />
      );
    }
    case "payout": {
      const q = step.quote;
      const pay = (): Promise<void> =>
        attempt(
          async () => {
            try {
              const paid = await core.call<Activity>("pay_out", { quote: q });
              if (paid.state !== "done") settle(paid.state);
              setStep({ at: "done", title: `Sending ${msat(paid.amount_msat)}`, line: `Arrives in ${arrives(q.depth, secs)}`, progress: paid });
            } catch (e) {
              settle("failed");
              const failure = failureOf(e);
              if (failure.kind === "contract_ends_soon") return setStep(contractEnds(String(failure.hub)));
              if (ASKED.includes(failure.kind)) throw e;
              // A sentence and one action; the core's reason is Advanced's (Send.kt `payOut`).
              setStep({
                at: "ask",
                title: "Couldn't pay",
                why: advanced ? `${payoutFailedSaid(failure)}\n\n${explain(failure)}` : payoutFailedSaid(failure),
                action: "Try again",
                act: () => void attempt(async () => payoutStep(q.address, step.asked, true)),
              });
            }
          },
          pay,
          async () => payoutStep(q.address, step.asked, true),
        );
      const offers = async () =>
        (await core.call<PayoutQuote[]>("payout_offers", { address: q.address, amount: step.asked, hub: q.hub })).map((o) => ({
          ...payoutOffer(o, q.provider),
          choose: () => setStep({ at: "payout", quote: o, asked: step.asked }),
        }));
      return (
        <Review
          header={header}
          problem={problem}
          onPay={pay}
          action="Send"
          amountMsat={q.amount * 1000}
          feeMsat={q.fee_msat}
          arrives={arrives(q.depth, secs).replace(/^./, (c) => c.toUpperCase())}
          parts={payoutFee(q.amount * 1000, q.fee_msat, q.lock_fee_msat, q.provider_fee_msat, q.claim_fee * 1000, true)}
          to={q.address === own ? "This wallet" : q.address}
          foot={q.address === own ? null : <Say text={COIN_SEND_FINAL} />}
          rows={
            <>
              {several ? <Line label="From" value={<Host url={q.hub} />} /> : null}
              {spikeLeast(q) ? <Line label="If fees spike" value={spikeLeast(q)} testid="spike-least" /> : null}
            </>
          }
          providers={advanced ? <Providers load={offers} /> : null}
        />
      );
    }
    case "short":
      return (
        <AddFirst
          header={header}
          problem={problem}
          why={step.why}
          notes={step.notes}
          canAdd={step.canAdd}
          offered={step.offered}
          seeCoins={step.coins ? seeCoins : undefined}
          cancel={back}
          moved={(moved) => setStep({ at: "done", title: `Adding ${msat(moved.amount_msat)}`, line: ADDING, waiting: true })}
        />
      );
    case "nothing":
      return <NothingYet header={header} why={step.why} receive={() => router.replace({ page: "receive" })} cancel={back} />;
    case "outside-range":
      return (
        <OutsideRange
          header={header}
          range={step.range}
          asked={step.asked}
          nearest={step.nearest}
          cancel={back}
          use={() => attempt(() => payoutStep(step.address, step.nearest, true))}
        />
      );
    case "ask":
      return (
        <main class="page" data-testid="send-ask">
          {header}
          <Outcome mark="ask" title={step.title} detail={
              <p class="line-text pre" data-testid="ask">
              {step.why}
            </p>
            }>
            <Button label={step.action} onClick={step.act} testid="confirm" />
            <Button label="Cancel" kind="quiet" onClick={back} testid="cancel" />
          </Outcome>
          {problem}
        </main>
      );
    case "bearer":
      return <BearerTake header={header} scanned={step.scanned} back={back} />;
    case "bearer-drop": {
      const drop = step.scanned;
      const fetch = () =>
        act(async () => {
          setFailure(null);
          const found = await attemptFetch(() => core.call<Scanned>("open_bearer_drop", { text: drop.text }));
          if (found.type === "fetched") setStep({ at: "bearer", scanned: found.scanned });
          else fail(found.failure, "Couldn't fetch the note");
        });
      return (
        <main class="page" data-testid="send-bearer-drop">
          {header}
          <Outcome mark="ask" title="A bearer note was left for you" line={dropFetchWords(drop.relays)}>
            <Button label="Fetch note" onClick={fetch} testid="bearer-drop-fetch" />
            <Button label="Cancel" kind="quiet" onClick={back} testid="cancel" />
          </Outcome>
          {problem}
        </main>
      );
    }
    case "receipt":
      return <ReceiptReview header={header} text={step.text} inspected={step.inspected} recheck={() => read()} back={back} />;
    case "receipt-done":
      return (
        <main class="page" data-testid="send-receipt-done">
          {header}
          <HandoverResult handover={step.handover} url={step.url} done={back} />
        </main>
      );
    case "trust":
      return (
        <main class="page" data-testid="send-trust">
          {header}
          <Outcome mark="ask" title="A payment at a hub" line="A hub you don't trust yet holds it. Trust it to take the payment.">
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
            {step.handover != null ? <p class="line-text">{step.kept ? "They collect it from the hub. If they can't, hand them this" : "Hand them this to finish"}</p> : null}
            {step.handover != null ? (
              <Group title="Hand this to the payee">
                <div class="stack">
                  {step.handover.length <= 1500 ? <Qr text={step.handover} /> : null}
                  <Copy text={step.handover} testid="handover" />
                  <HandoverActions id={step.id ?? "payment"} text={step.handover} />
                </div>
              </Group>
            ) : null}
            {step.code ? <SaveContact code={step.code} saved={back} /> : null}
            <Button label="Done" onClick={back} testid="done" />
            {step.progress ? (
              <Button label="See progress" kind="quiet" onClick={() => router.replace({ page: "details", sub: `${step.progress!.kind}:${step.progress!.id}` })} testid="see-progress" />
            ) : null}
          </Outcome>
          {trail ? <Trail trail={trail} dismiss={dismiss} /> : null}
        </main>
      );
  }
}

/** A payment to confirm, as Android's Confirm: how much, what it costs and when it arrives, the button, `providers` under it. */
function Review(props: {
  header: preact.JSX.Element;
  problem: preact.JSX.Element | null;
  onPay: () => Promise<void>;
  amountMsat: number;
  feeMsat: number | undefined;
  arrives?: string;
  action?: string;
  confirmTestid?: string;
  /** The button is shut until what it needs is in. */
  disabled?: boolean;
  /** What the payment holds in all, shown only where it is not the amount and fee. */
  locked?: number;
  /** Under the amount. */
  head?: preact.ComponentChildren;
  /** Whom or where to, first of the facts. */
  to?: string;
  /** What the fee is made of, if known. */
  parts?: ReturnType<typeof invoiceFee>;
  /** The facts after what it costs. */
  rows?: preact.ComponentChildren;
  /** Under the facts. */
  foot?: preact.ComponentChildren;
  providers?: preact.ComponentChildren;
  children?: preact.ComponentChildren;
}) {
  return (
    <main class="page" data-testid="send-review">
      {props.header}
      <Figures msat={props.amountMsat} testid="review-amount" compared />
      {props.head}
      <Group>
        {props.to ? <Line label="To" value={props.to} testid="to" /> : null}
        {props.feeMsat !== undefined ? <FeeLine label="Fee" fee={props.feeMsat} amount={props.amountMsat} parts={props.parts} testid="fee" /> : null}
        {props.feeMsat !== undefined && props.feeMsat > 0 ? <Line label="Total" value={compared(props.amountMsat + props.feeMsat)} testid="total" /> : null}
        {props.locked !== undefined && props.locked !== props.amountMsat + (props.feeMsat ?? 0) ? <Line label="Held" value={compared(props.locked)} testid="locked" /> : null}
        {props.arrives ? <Line label="Arrives" value={props.arrives} testid="arrives" /> : null}
        {props.rows}
        {props.children}
      </Group>
      {props.foot}
      {props.providers}
      {props.problem}
      <Actions follow>
        <Button label={props.action ?? "Pay"} onClick={props.onPay} disabled={props.disabled} testid={props.confirmTestid ?? "pay"} />
      </Actions>
    </main>
  );
}
