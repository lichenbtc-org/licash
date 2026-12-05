// Receive: in Licash at the wallet's address, over Lightning with an
// invoice a provider makes, or onchain.

import { useEffect, useState } from "preact/hooks";
import { PickFile } from "./files";
import { useCore } from "./app";
import { ArrivedLine } from "./cheer";
import { failureOf } from "./core";
import { msat, parseSats } from "./format";
import { NewIdentity, WhichIdentity, codeName, hasIdentities, useCodes } from "./identities";
import { MoreWayView, MoreWays, Unprotected, useMoreWays, useUnprotected } from "./receive-more";
import { NOT_LICASH, NO_LIGHTNING, lightningOpen, type MoreWay } from "./receive-logic";
import { Actions, AmountField, Button, Copy, Entry, Field, Group, Outcome, Problem, Qr, Segmented, TopBar } from "./parts";
import { useRouter } from "./router";
import type { Activity, Code, Failure, LightningInvoice, Scanned } from "./types";

type Way = "licash" | "lightning" | "onchain" | MoreWay;

export function Receive() {
  const core = useCore();
  const router = useRouter();
  const [way, setWay] = useState<Way>("licash");
  // Which identity is paid at: 0 the wallet's own, else an extra code's number.
  const [index, setIndex] = useState(0);
  const [picking, setPicking] = useState(false);
  const [naming, setNaming] = useState(false);
  const [more, setMore] = useState(false);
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
  const note = unprotected ? <Unprotected /> : null;
  const { codes, add } = useCodes();
  const identity = hasIdentities(core) ? (
    <Group>
      <Entry title="Identity" value={codeName(index, codes)} onClick={() => setPicking(true)} testid="which-code" />
    </Group>
  ) : null;
  const ways: { way: Way; label: string }[] = [
    { way: "licash", label: "Licash" },
    { way: "lightning", label: "Lightning" },
    ...(core.caps.onchain ? [{ way: "onchain" as Way, label: "Onchain" }] : []),
  ];
  return (
    <main class="page" data-testid="receive">
      <TopBar title="Receive" back={() => router.pop()} />
      <Segmented
        name="way"
        label="Way to receive"
        options={ways.map((w) => ({ value: w.way, label: w.label, testid: `way-${w.way}` }))}
        chosen={way}
        choose={(w) => {
          // Not open now: why, in place of it.
          if (w === "lightning" && !lightning) return setClosed(NO_LIGHTNING);
          setClosed(null);
          setWay(w);
        }}
      />
      {closed ? (
        <p class="hint error" data-testid="way-closed">
          {closed}
        </p>
      ) : null}
      <ArrivedLine />
      {way === "licash" ? <Address method={index ? "extra_code" : "payment_code"} args={index ? { index, amount_msat: null } : {}} label="Licash address">{identity}{note}</Address> : null}
      {way === "lightning" ? <Lightning index={index} identity={identity} note={note} /> : null}
      {way === "onchain" ? <Address method="bitcoin_code" args={{}} label="Bitcoin address" /> : null}
      {way === "silent" || way === "donations" || way === "address" ? <MoreWayView way={way} more={others} unprotected={unprotected} /> : null}
      <Actions>
        {others.served ? <Button label="More" kind="quiet" onClick={() => setMore(true)} testid="other-ways" /> : null}
        {/* A payment handed over as a file: taken as one opened from another app (Receive.kt `openFile`). */}
        <PickFile
          label="Open a payment file"
          testid="open-file"
          chosen={async ([chosen]) => {
            setFile(null);
            const text = (await chosen!.text()).trim();
            try {
              const kind = await core.call<Scanned>("scanned", { text });
              if (kind.type !== "payment") return setFile({ failure: NOT_LICASH });
              const taken = await core.call<Activity>("receive", { payment: text, trust: false });
              setFile({ said: `Received ${msat(taken.amount_msat)}` });
            } catch (e) {
              setFile({ failure: failureOf(e) });
            }
          }}
        />
      </Actions>
      {file && "said" in file ? (
        <p class="hint" data-testid="file-said">
          {file.said}
        </p>
      ) : null}
      {file && "failure" in file ? <Problem title="Couldn't open it" failure={file.failure} /> : null}
      {more ? <MoreWays more={others} close={() => setMore(false)} pick={(w) => (setWay(w), setMore(false))} /> : null}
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

function Address(props: { method: string; args: Record<string, unknown>; label: string; children?: preact.ComponentChildren }) {
  const core = useCore();
  const [code, setCode] = useState<Code | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    setCode(null);
    setFailure(null);
    core.call<Code>(props.method, props.args).then(setCode, (e) => setFailure(failureOf(e)));
  }, [core, props.method, JSON.stringify(props.args)]);
  if (failure) return <><Problem title="Couldn't show the address" failure={failure} />{props.children}</>;
  if (!code) return <><p class="loading">Asking…</p>{props.children}</>;
  return (
    <div class="address">
      <Qr text={code.qr} />
      <p class="address-label">{props.label}</p>
      <Copy text={code.text} testid="address" />
      {props.children}
    </div>
  );
}

function Lightning(props: { index: number; identity: preact.JSX.Element | null; note: preact.JSX.Element | null }) {
  const core = useCore();
  const [amount, setAmount] = useState("");
  const [memo, setMemo] = useState("");
  const [invoice, setInvoice] = useState<LightningInvoice | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const sats = parseSats(amount);
  const message = failure?.message ?? invoice?.reason ?? "";
  const providerHint = core.caps.providers && /\bno\b[^.!?\n]*\bproviders?\b/i.test(message)
    ? <p class="line-text">Add a swap provider in Settings</p> : null;

  useEffect(() => {
    if (!invoice || invoice.state !== "pending") return;
    const timer = setInterval(() => {
      const follow = props.index ? core.call<LightningInvoice>("follow_code_invoice", { index: props.index, hash: invoice.hash }) : core.call<LightningInvoice>("follow_invoice", { hash: invoice.hash });
      follow.then(setInvoice, () => {});
    }, 2000);
    return () => clearInterval(timer);
  }, [core, invoice?.hash, invoice?.state]);

  const ask = async () => {
    setFailure(null);
    try {
      const msats = (sats ?? 0) * 1000;
      const memoText = memo.trim() || null;
      setInvoice(
        props.index
          ? await core.call<LightningInvoice>("ask_code_invoice_for", { index: props.index, invoiced_msat: msats, memo: memoText })
          : await core.call<LightningInvoice>("ask_invoice", { amount_msat: msats, memo: memoText }),
      );
    } catch (e) {
      setFailure(failureOf(e));
    }
  };

  if (invoice?.state === "done") {
    return <Outcome mark="done" title="Received" line={msat(invoice.amount_msat)} cheer />;
  }
  if (invoice?.state === "failed") {
    return <Outcome mark="failed" title="Couldn't receive" line={invoice.reason ?? undefined}>
      {providerHint}
    </Outcome>;
  }
  if (invoice) {
    return (
      <div class="address" data-testid="invoice">
        {invoice.request ? (
          <>
            <Qr text={invoice.request.toUpperCase()} />
            <p class="address-label">Lightning invoice</p>
            <Copy text={invoice.request} testid="invoice-text" />
            <p class="quiet center">
              You get {msat(invoice.amount_msat)}
              {invoice.asks_msat ? `, they pay ${msat(invoice.asks_msat)}` : ""}
            </p>
          </>
        ) : (
          <p class="loading">Making the invoice…</p>
        )}
        <p class="quiet center">Waiting for the payment…</p>
        {props.note}
      </div>
    );
  }
  return (
    <div class="form">
      <AmountField label="Amount" value={amount} set={setAmount} testid="amount" />
      <Field label="What for (optional)">
        <input value={memo} maxLength={140} onInput={(e) => setMemo(e.currentTarget.value)} />
      </Field>
      {props.identity}
      {props.note}
      {failure ? <Problem title="Couldn't make an invoice" failure={failure}>
        {providerHint}
      </Problem> : null}
      <Actions>
        <Button label="Make invoice" onClick={ask} disabled={!sats} testid="ask-invoice" />
      </Actions>
    </div>
  );
}
