// Receive, after Android's Receive.kt: the way to be paid as a tab (in Licash
// at the wallet's code, over Lightning with an invoice a provider makes, or
// onchain), its QR code, what it is and the amount asked under it, what is
// said of it; More, Take a bearer note and Open a payment file as text beside; and, at the
// bottom, Amount and Copy (Cancel and Done while an amount is typed). The ways
// under More have their own pages (receive-more.tsx).

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { ArrivedLine } from "./cheer";
import { failureOf } from "./core";
import { ALREADY_RECEIVED, alreadyReceived } from "./handed";
import { PickFile } from "./files";
import { msat, msatDigits, msatOf, sat, satsOf } from "./format";
import { NewIdentity, WhichIdentity, codeName, hasIdentities, useCodes } from "./identities";
import { canShare, shareText } from "./share";
import { Actions, AmountField, Button, Field, Outcome, Problem, Qr, Segmented, TopBar } from "./parts";
import { MAX_MEMO, NOT_LICASH, TAKE_BEARER, fileWay, NO_LIGHTNING, invoiceWords, lightningOpen, memoOf, type MoreWay } from "./receive-logic";
import { MoreWayView, MoreWays, Unprotected, useMoreWays, useUnprotected } from "./receive-more";
import { useRouter } from "./router";
import { sendSub } from "./send-logic";
import type { Activity, Code, Failure, LightningInvoice, Scanned } from "./types";

type Main = "licash" | "lightning" | "onchain";
type Way = Main | MoreWay;

/** What each of the main ways is called under its code (Receive.kt `Way.label`). */
const LABEL: Record<Main, string> = { licash: "Licash address", lightning: "Lightning invoice", onchain: "Bitcoin address" };

export function Receive() {
  const core = useCore();
  const router = useRouter();
  const [way, setWay] = useState<Way>("licash");
  // Which identity is paid at: 0 the wallet's own, else an extra code's number.
  const [index, setIndex] = useState(0);
  const [picking, setPicking] = useState(false);
  const [naming, setNaming] = useState(false);
  const [more, setMore] = useState(false);
  // The amount asked, in msat, and the memo of an invoice: typed in place of the QR code, kept once done.
  const [amount, setAmount] = useState<number | null>(null);
  const [memo, setMemo] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [typed, setTyped] = useState("");
  const [typedMemo, setTypedMemo] = useState("");
  // Whether a swap provider takes Lightning now: asked once, out of sight; unknown until it answers (Receive.kt `providerLightning`).
  const [provider, setProvider] = useState<boolean | null>(null);
  const [closed, setClosed] = useState<string | null>(null);
  const [file, setFile] = useState<{ said: string } | { failure: Failure | string } | null>(null);
  useEffect(() => {
    if (!core.caps.receiveWays) return setProvider(true);
    let live = true;
    core.call<boolean>("provider_takes_lightning").then(
      (takes) => live && setProvider(takes),
      () => live && setProvider(false),
    );
    return () => {
      live = false;
    };
  }, [core]);
  const lightning = lightningOpen(provider);
  // Lightning chosen, then found closed: back to the wallet's code.
  useEffect(() => {
    if (!lightning && way === "lightning") setWay("licash");
  }, [lightning, way]);
  const others = useMoreWays();
  const unprotected = useUnprotected();
  const { codes, add } = useCodes();
  // Which identity the code or the invoice pays is picked in More ways, as Android's (Receive.kt).
  const identity = hasIdentities(core) && (way === "licash" || way === "lightning") ? { value: codeName(index, codes), pick: () => (setMore(false), setPicking(true)) } : undefined;
  const ways: { way: Way; label: string }[] = [
    { way: "licash", label: "Licash" },
    { way: "lightning", label: "Lightning" },
    ...(core.caps.onchain ? [{ way: "onchain" as Way, label: "Onchain" }] : []),
  ];
  const edit = () => {
    setTyped(amount ? msatDigits(amount) : "");
    setTypedMemo(memo ?? "");
    setEditing(true);
  };
  const choose = (w: Way) => {
    // Not open now: why, in place of it.
    if (w === "lightning" && !lightning) return setClosed(NO_LIGHTNING);
    setClosed(null);
    setWay(w);
    // An invoice asks for an amount.
    if (w === "lightning" && amount === null) edit();
    else setEditing(false);
  };
  const done = () => {
    const asked = msatOf(typed);
    setAmount(asked && asked > 0 ? asked : null);
    setMemo(memoOf(typedMemo));
    setEditing(false);
  };
  // Beside the code, always: the other ways, and a payment handed over as a file (Receive.kt `openFile`).
  const beside = (
    <div class="receive-text-actions">
      {others.served || identity ? <Button label="More" kind="text" onClick={() => setMore(true)} testid="other-ways" /> : null}
      <Button label={TAKE_BEARER.label} kind="text" onClick={() => router.push(TAKE_BEARER.route)} testid="take-bearer" />
      <PickFile
        label="Open a payment file"
        kind="text"
        testid="open-file"
        chosen={async ([chosen]) => {
          setFile(null);
          const text = (await chosen!.text()).trim();
          try {
            const kind = await core.call<Scanned>("scanned", { text });
            const way = fileWay(kind.type);
            // A bearer note is read and taken in Send, as if pasted there.
            if (way === "bearer") return router.push({ page: "send", sub: sendSub({ link: text }) });
            if (way !== "payment") return setFile({ failure: NOT_LICASH });
            const taken = await core.call<Activity>("receive", { payment: text, trust: false });
            setFile({ said: `Received ${msat(taken.amount_msat)}` });
          } catch (e) {
            const failure = failureOf(e);
            setFile(alreadyReceived(failure) ? { said: ALREADY_RECEIVED } : { failure });
          }
        }}
      />
      {file && "said" in file ? (
        <p class="hint" data-testid="file-said">
          {file.said}
        </p>
      ) : null}
      {file && "failure" in file ? <Problem title="Couldn't open it" failure={file.failure} /> : null}
    </div>
  );
  const isMain = way === "licash" || way === "lightning" || way === "onchain";
  return (
    <main class="page receive" data-testid="receive">
      <TopBar title="Receive" back={() => router.pop()} />
      <Segmented
        name="way"
        label="Way to receive"
        options={ways.map((w) => ({ value: w.way, label: w.label, testid: `way-${w.way}` }))}
        chosen={way}
        choose={choose}
      />
      {closed ? (
        <p class="hint error" data-testid="way-closed">
          {closed}
        </p>
      ) : null}
      <ArrivedLine />
      {isMain ? (
        <MainWay
          way={way}
          index={index}
          amount={amount}
          memo={memo}
          editing={editing}
          typed={typed}
          typedMemo={typedMemo}
          setTyped={setTyped}
          setTypedMemo={setTypedMemo}
          edit={edit}
          cancel={() => setEditing(false)}
          done={done}
          note={unprotected && way !== "onchain" ? <Unprotected /> : null}
          beside={beside}
        />
      ) : (
        <>
          <MoreWayView way={way} more={others} unprotected={unprotected} />
          {beside}
        </>
      )}
      {more ? <MoreWays more={others} identity={identity} close={() => setMore(false)} pick={(w) => (setWay(w), setMore(false), setEditing(false))} /> : null}
      {picking ? (
        <WhichIdentity
          codes={codes}
          close={() => setPicking(false)}
          pick={(i) => (setIndex(i), setPicking(false))}
          makeNew={() => (setPicking(false), setNaming(true))}
        />
      ) : null}
      {naming ? (
        <NewIdentity add={add} close={() => setNaming(false)} made={(made) => (setIndex(made.index), setNaming(false))} />
      ) : null}
    </main>
  );
}

/**
 * One of the three ways, as Android lays it out: the code, what it is and the
 * amount asked; Amount and Copy under it (Cancel and Done while an amount is
 * typed, with its memo for an invoice).
 */
function MainWay(props: {
  way: Main;
  index: number;
  amount: number | null;
  memo: string | null;
  editing: boolean;
  typed: string;
  typedMemo: string;
  setTyped: (typed: string) => void;
  setTypedMemo: (memo: string) => void;
  edit: () => void;
  cancel: () => void;
  done: () => void;
  note: preact.JSX.Element | null;
  beside: preact.JSX.Element;
}) {
  const core = useCore();
  const { way, amount, memo, editing, index } = props;
  const lightning = way === "lightning";
  const [code, setCode] = useState<Code | null>(null);
  const [invoice, setInvoice] = useState<LightningInvoice | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [copied, setCopied] = useState(false);

  // The wallet's code, or an address onchain: asked again for another amount or identity.
  useEffect(() => {
    if (lightning) return;
    setCode(null);
    setFailure(null);
    const asked =
      way === "onchain"
        ? core.call<Code>("bitcoin_code", { amount: amount === null ? null : satsOf(amount) })
        : index
          ? core.call<Code>("extra_code", { index, amount_msat: amount })
          : core.call<Code>("payment_code", amount === null ? {} : { amount_msat: amount });
    let live = true;
    asked.then(
      (made) => live && setCode(made),
      (e) => live && setFailure(failureOf(e)),
    );
    return () => {
      live = false;
    };
  }, [core, way, index, amount]);

  // An invoice, for an amount and a memo, once typed.
  useEffect(() => {
    setInvoice(null);
    setFailure(null);
    if (!lightning || editing || !amount) return;
    let live = true;
    (index
      ? core.call<LightningInvoice>("ask_code_invoice_for", { index, invoiced_msat: amount, memo })
      : core.call<LightningInvoice>("ask_invoice", { amount_msat: amount, memo })
    ).then(
      (made) => live && setInvoice(made),
      (e) => live && setFailure(failureOf(e)),
    );
    return () => {
      live = false;
    };
  }, [core, lightning, editing, amount, memo, index]);

  useEffect(() => {
    if (!invoice || invoice.state !== "pending") return;
    const timer = setInterval(() => {
      const follow = index ? core.call<LightningInvoice>("follow_code_invoice", { index, hash: invoice.hash }) : core.call<LightningInvoice>("follow_invoice", { hash: invoice.hash });
      follow.then(setInvoice, () => {});
    }, 2000);
    return () => clearInterval(timer);
  }, [core, invoice?.hash, invoice?.state, index]);

  if (!editing && invoice?.state === "done") return <Outcome mark="done" title="Received" line={msat(invoice.amount_msat)} cheer />;
  if (!editing && invoice?.state === "failed") {
    return (
      <Outcome mark="failed" title="Couldn't receive" line={invoice.reason ?? undefined} />
    );
  }

  const request = lightning ? invoice?.request : null;
  // What is shown and copied.
  const shown = lightning ? request : code?.text;
  const waiting = !editing && !failure && (lightning ? amount !== null && !request : !code);
  const asking = lightning ? (amount !== null ? msat(amount) : "Choose an amount") : amount !== null ? (way === "onchain" ? sat(satsOf(amount)) : msat(amount)) : "Any amount";
  const paying = invoice?.request && amount ? invoiceWords(amount, invoice.asks_msat ?? amount, invoice.amount_msat) : null;
  const says = way === "onchain" ? "Any Bitcoin wallet or exchange. Arrives once in a block, about 10 minutes." : paying ?? (lightning && amount !== null && !request ? invoice?.reason : null);
  const copy = async () => {
    if (!shown) return;
    await navigator.clipboard.writeText(shown);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  const ok = !lightning || (msatOf(props.typed) ?? 0) > 0;
  return (
    <>
      <div class="receive-body">
        {editing ? (
          <>
            <AmountField label="Amount" value={props.typed} set={props.setTyped} testid="amount" />
            {lightning ? (
              <>
                <Field label="Memo (optional)">
                  <input value={props.typedMemo} maxLength={MAX_MEMO} onInput={(e) => props.setTypedMemo(e.currentTarget.value)} data-testid="memo-field" />
                </Field>
                <p class="hint center">The payer sees it, and so do the provider and its Lightning node.</p>
              </>
            ) : null}
          </>
        ) : (
          <>
            {request ? (
              <div data-testid="invoice">
                <Qr text={request.toUpperCase()} />
              </div>
            ) : code && !lightning ? (
              <Qr text={code.qr} />
            ) : waiting ? (
              <p class="loading" data-testid="receive-waiting">
                {lightning ? "Making the invoice…" : "Asking…"}
              </p>
            ) : null}
            {way === "onchain" && code ? <p class="receive-code">{code.text}</p> : null}
            {shown ? <span class="sr" data-testid={lightning ? "invoice-text" : "address"}>{shown}</span> : null}
            {failure ? (
              <Problem title={lightning ? "Couldn't make an invoice" : "Couldn't show the address"} failure={failure} />
            ) : null}
            <p class="address-label" data-testid="way">
              {LABEL[way]}
            </p>
            <p class="way-asking" data-testid="asking">
              {asking}
            </p>
            {memo && lightning ? (
              <p class="receive-memo" data-testid="memo">
                {`\u201c${memo}\u201d`}
              </p>
            ) : null}
            {says ? <p class="receive-says" data-testid="receive-says">{says}</p> : null}
            {props.note}
            {/* Where the page has a share sheet (a phone's): the address or the request, shared as text. */}
            {canShare() && shown ? <Button label="Share" kind="text" onClick={() => void shareText(shown)} testid="share-address" /> : null}
            {props.beside}
          </>
        )}
      </div>
      <Actions row>
        {editing ? (
          <>
            <Button label="Cancel" kind="quiet" onClick={props.cancel} testid="cancel-amount" />
            <Button label="Done" disabled={!ok} onClick={props.done} testid="done" />
          </>
        ) : (
          <>
            <Button label="Amount" kind="quiet" onClick={props.edit} testid="set-amount" />
            <Button label={copied ? "Copied" : "Copy"} disabled={!shown} onClick={copy} testid="copy" />
          </>
        )}
      </Actions>
    </>
  );
}
