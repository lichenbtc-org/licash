// Receive, after Android's Receive.kt: the way to be paid as a tab (in Licash
// at the wallet's code, of the identity picked above it, over Lightning with
// an invoice a provider makes, or onchain), its QR code, what it is and the
// amount asked under it, what is said of it; and, at the bottom, Amount and
// Copy (Cancel and Done while an amount is typed; New invoice in place of
// Amount once an invoice is asked). Each tab asks its own amount. A fourth
// tab, Other, lists the other ways (they have their own pages,
// receive-more.tsx), Take a bearer note and Open a payment file.

import { useEffect, useRef, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { ArrivedLine } from "./cheer";
import { failureOf } from "./core";
import { ALREADY_RECEIVED, alreadyReceived, paymentText } from "./handed";
import { msat, msatDigits, msatOf, sat, satsOf } from "./format";
import { NewIdentity, WhichIdentity, codeName, hasIdentities, useCodes } from "./identities";
import { canShare, shareText } from "./share";
import { Actions, AmountField, Button, Entry, Field, Outcome, Pill, Problem, Qr, Segmented, TopBar, Value } from "./parts";
import {
  ADD_HUB_ROUTE,
  LOADING_HUBS,
  MAX_MEMO,
  NOT_LICASH,
  NO_HUB,
  TAKE_BEARER,
  fileWay,
  hubsKey,
  NO_LIGHTNING,
  initialWay,
  invoiceOnlineWords,
  invoiceWords,
  licashCodeOpen,
  lightningOpen,
  memoOf,
  tabOf,
  type MoreWay,
  type Tab,
} from "./receive-logic";
import { MoreWayView, OtherWays, Unprotected, useMoreWays, useUnprotected } from "./receive-more";
import { IncomingReview } from "./receipt-activity";
import { ReceiptInvoice } from "./receipts";
import { useRouter } from "./router";
import { blockSeconds, blocksSpan, onchainSenders } from "./vault-logic";
import { sendSub } from "./send-logic";
import type { Activity, Code, Failure, Hub, LightningInvoice, Scanned } from "./types";

type Main = "licash" | "lightning" | "onchain";
type Way = Main | MoreWay;

/** What each of the main ways is called under its code (Receive.kt `Way.label`). */
const LABEL: Record<Main, string> = { licash: "Licash address", lightning: "Lightning invoice", onchain: "Bitcoin address" };

export function Receive() {
  const core = useCore();
  const router = useRouter();
  const [way, setWay] = useState<Way>(() => initialWay(router.route.sub, core.caps.onchain));
  // Which identity is paid at: 0 the wallet's own, else an extra code's number.
  const [index, setIndex] = useState(0);
  const [picking, setPicking] = useState(false);
  const [naming, setNaming] = useState(false);
  // The Other tab's list, in place of a way.
  const [listing, setListing] = useState(false);
  // What the Licash tab shows: its payment code, or a signed invoice (where the wallet makes them).
  const [licashShows, setLicashShows] = useState<"code" | "invoice">("code");
  // The amount each tab asks, in msat, and the memo of an invoice: typed in place of the QR code, kept once done.
  // One's never reaches another's (Receive.kt `codeAmount`, `lightningAmount`, `bitcoinAmount`).
  const [amounts, setAmounts] = useState<Record<Main, number | null>>({ licash: null, lightning: null, onchain: null });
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
  const hubs = useAnswer<Hub[]>("hubs");
  // Which identity the Licash address is, said and picked on its tab, as Android's (Receive.kt).
  const identity = hasIdentities(core) ? { value: codeName(index, codes), pick: () => setPicking(true) } : undefined;
  const tabs: { tab: Tab; label: string }[] = [
    { tab: "licash", label: "Licash" },
    { tab: "lightning", label: "Lightning" },
    ...(core.caps.onchain ? [{ tab: "onchain" as Tab, label: "Onchain" }] : []),
    { tab: "other", label: "Other" },
  ];
  const edit = (w: Main) => {
    const asked = amounts[w];
    setTyped(asked ? msatDigits(asked) : "");
    setTypedMemo(memo ?? "");
    setEditing(true);
  };
  // What an invoice asked is let go of, nothing sent to the provider: the invoice replaced expires on its own.
  const newInvoice = () => {
    setAmounts((before) => ({ ...before, lightning: null }));
    setMemo(null);
    setTyped("");
    setTypedMemo("");
    setEditing(true);
  };
  const choose = (t: Tab) => {
    setClosed(null);
    if (t === "other") {
      setListing(true);
      return setEditing(false);
    }
    setListing(false);
    // Not open now: why, in place of it.
    if (t === "lightning" && !lightning) return setClosed(NO_LIGHTNING);
    const w: Way = t;
    setWay(w);
    // An invoice asks for an amount.
    if (w === "lightning" && amounts.lightning === null) newInvoice();
    else setEditing(false);
  };
  // Picked on the Licash tab, which it pays.
  const pickIdentity = (i: number) => {
    setIndex(i);
    setPicking(false);
  };
  const done = () => {
    if (!main) return;
    const asked = msatOf(typed);
    setAmounts((before) => ({ ...before, [main]: asked && asked > 0 ? asked : null }));
    if (main === "lightning") setMemo(memoOf(typedMemo));
    setEditing(false);
  };
  // What is not a way to be paid, listed under Other: a bearer note to take, and a payment handed over as a file (Receive.kt `openFile`).
  const rows = (
    <>
      <Entry title={TAKE_BEARER.label} onClick={() => router.push(TAKE_BEARER.route)} testid="take-bearer" />
      <OpenFile
        chosen={async (chosen) => {
          setFile(null);
          const text = await paymentText(chosen);
          if (text === null) return setFile({ failure: NOT_LICASH });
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
    </>
  );
  const fileResult = (
    <>
      {file && "said" in file ? (
        <p class="hint" data-testid="file-said">
          {file.said}
        </p>
      ) : null}
      {file && "failure" in file ? <Problem title="Couldn't open it" failure={file.failure} /> : null}
    </>
  );
  const main: Main | null = way === "licash" || way === "lightning" || way === "onchain" ? way : null;
  return (
    <main class="page receive" data-testid="receive">
      <TopBar title="Receive" back={() => router.pop()} />
      <Segmented
        name="way"
        label="Way to receive"
        options={tabs.map((t) => ({ value: t.tab, label: t.label, testid: t.tab === "other" ? "other-ways" : `way-${t.tab}` }))}
        chosen={tabOf(way, listing)}
        choose={choose}
      />
      {closed ? (
        <p class="hint error" data-testid="way-closed">
          {closed}
        </p>
      ) : null}
      <ArrivedLine />
      <IncomingReview />
      {main === "licash" && core.caps.receipts && !listing ? (
        <Segmented
          name="licash-shows"
          label="Licash"
          options={[
            { value: "code", label: "Payment code", testid: "receipt-code" },
            { value: "invoice", label: "Invoice", testid: "receipt-invoice" },
          ]}
          chosen={licashShows}
          choose={setLicashShows}
        />
      ) : null}
      {listing ? (
        <>
          <OtherWays more={others} pick={(w) => (setWay(w), setListing(false), setEditing(false))}>
            {rows}
          </OtherWays>
          {fileResult}
        </>
      ) : main === "licash" && core.caps.receipts && licashShows === "invoice" ? (
        <ReceiptInvoice extraIdentity={index !== 0} useMain={() => setIndex(0)} identities={hasIdentities(core)} />
      ) : main ? (
        <MainWay
          way={main}
          index={index}
          identity={identity}
          amount={amounts[main]}
          memo={memo}
          editing={editing}
          typed={typed}
          typedMemo={typedMemo}
          setTyped={setTyped}
          setTypedMemo={setTypedMemo}
          edit={() => edit(main)}
          newInvoice={newInvoice}
          cancel={() => setEditing(false)}
          done={done}
          note={unprotected && main !== "onchain" ? <Unprotected /> : null}
          hubs={hubs}
        />
      ) : (
        <MoreWayView way={way as MoreWay} more={others} unprotected={unprotected} />
      )}
      {picking ? (
        <WhichIdentity
          codes={codes}
          close={() => setPicking(false)}
          pick={(i) => pickIdentity(i)}
          makeNew={() => (setPicking(false), setNaming(true))}
        />
      ) : null}
      {naming ? (
        <NewIdentity add={add} close={() => setNaming(false)} made={(made) => (pickIdentity(made.index), setNaming(false))} />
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
  /** Which identity the Licash address is, and a way to pick another: none where the core has no identities. */
  identity?: { value: string; pick: () => void };
  amount: number | null;
  memo: string | null;
  editing: boolean;
  typed: string;
  typedMemo: string;
  setTyped: (typed: string) => void;
  setTypedMemo: (memo: string) => void;
  edit: () => void;
  newInvoice: () => void;
  cancel: () => void;
  done: () => void;
  note: preact.JSX.Element | null;
  /** The hubs added, null while they load. */
  hubs: Hub[] | null;
}) {
  const core = useCore();
  const host = useHostState();
  const { way, amount, memo, editing, index } = props;
  const lightning = way === "lightning";
  const [made, setMade] = useState<{ key: string; code: Code } | null>(null);
  const [invoice, setInvoice] = useState<LightningInvoice | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [copied, setCopied] = useState(false);
  // The Licash code is asked only with a hub added, and is shown only as asked for the hubs now added.
  const licashClosed = way === "licash" && !licashCodeOpen(props.hubs);
  const hubs = way === "licash" ? hubsKey(props.hubs) : "";
  const askedKey = `${way}|${index}|${amount}|${hubs}`;
  const code = made?.key === askedKey ? made.code : null;

  // The wallet's code, or an address onchain: asked again for another amount, identity or (Licash) hubs.
  useEffect(() => {
    setFailure(null);
    if (lightning || licashClosed) return;
    const asked =
      way === "onchain"
        ? core.call<Code>("bitcoin_code", { amount: amount === null ? null : satsOf(amount) })
        : index
          ? core.call<Code>("extra_code", { index, amount_msat: amount })
          : core.call<Code>("payment_code", amount === null ? {} : { amount_msat: amount });
    let live = true;
    asked.then(
      (got) => live && setMade({ key: askedKey, code: got }),
      (e) => live && setFailure(failureOf(e)),
    );
    return () => {
      live = false;
    };
  }, [core, way, index, amount, licashClosed, askedKey]);

  // An invoice, for an amount and a memo, once typed.
  useEffect(() => {
    setInvoice(null);
    setFailure(null);
    if (!lightning || editing || !amount) return;
    let live = true;
    // Always through the wallet's own, whichever identity the Licash tab shows: an invoice is
    // paid to a one-time address, which no identity could make more private (Receive.kt).
    core.call<LightningInvoice>("ask_invoice", { amount_msat: amount, memo }).then(
      (made) => live && setInvoice(made),
      (e) => live && setFailure(failureOf(e)),
    );
    return () => {
      live = false;
    };
  }, [core, lightning, editing, amount, memo]);

  useEffect(() => {
    if (!invoice || invoice.state !== "pending") return;
    const timer = setInterval(() => {
      core.call<LightningInvoice>("follow_invoice", { hash: invoice.hash }).then(setInvoice, () => {});
    }, 2000);
    return () => clearInterval(timer);
  }, [core, invoice?.hash, invoice?.state]);

  if (licashClosed) return <NoHub loading={props.hubs === null} />;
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
  const test = !!host?.network && host.network !== "bitcoin";
  const says = way === "onchain" ? `${onchainSenders(test)} Arrives once in a block, about ${blocksSpan(1, blockSeconds(host?.network ?? null))}.` : paying ?? (lightning && amount !== null && !request ? invoice?.reason : null);
  const online = invoiceOnlineWords(way, request);
  const copy = async () => {
    if (!shown) return;
    await navigator.clipboard.writeText(shown);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  const ok = props.typed === "" ? !lightning : (msatOf(props.typed) ?? 0) > 0;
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
            {way === "licash" && props.identity ? (
              <Pill icon="person" text={props.identity.value} onClick={props.identity.pick} testid="which-code" />
            ) : null}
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
              <Value value={asking} />
            </p>
            {memo && lightning ? (
              <p class="receive-memo" data-testid="memo">
                {`\u201c${memo}\u201d`}
              </p>
            ) : null}
            {says ? <p class="receive-says" data-testid="receive-says">{says}</p> : null}
            {online ? <p class="receive-says" data-testid="invoice-online">{online}</p> : null}
            {props.note}
            {/* Where the page has a share sheet (a phone's): the address or the request, shared as text. */}
            {canShare() && shown ? <Button label="Share" kind="text" onClick={() => void shareText(shown)} testid="share-address" /> : null}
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
            {lightning && amount !== null ? (
              <Button label="New invoice" kind="quiet" onClick={props.newInvoice} testid="new-invoice" />
            ) : (
              <Button label="Amount" kind="quiet" onClick={props.edit} testid="set-amount" />
            )}
            <Button label={copied ? "Copied" : "Copy"} disabled={!shown} onClick={copy} testid="copy" />
          </>
        )}
      </Actions>
    </>
  );
}

/** The Licash tab while no hub is added (or the hubs are still loading): no code, nothing to copy or share, and the way to add a hub. */
function NoHub(props: { loading: boolean }) {
  const router = useRouter();
  return (
    <>
      <div class="receive-body">
        <p class="hint center" data-testid={props.loading ? "licash-loading" : "no-hub"}>
          {props.loading ? LOADING_HUBS : NO_HUB}
        </p>
      </div>
      {props.loading ? null : (
        <Actions>
          <Button label="Add a hub" onClick={() => router.push(ADD_HUB_ROUTE)} testid="add-hub" />
        </Actions>
      )}
    </>
  );
}

/** A row of the Other tab opening the file chooser: the file picked is given to `chosen`. */
function OpenFile(props: { chosen: (file: File) => void | Promise<void> }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <input
        ref={input}
        type="file"
        hidden
        data-testid="open-file-input"
        onChange={async (e) => {
          const [file] = [...(e.currentTarget.files ?? [])];
          e.currentTarget.value = "";
          if (file) await props.chosen(file);
        }}
      />
      <Entry title="Open a payment file" onClick={() => input.current?.click()} testid="open-file" />
    </>
  );
}
