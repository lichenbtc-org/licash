// Receive: in Licash at the wallet's address, over Lightning with an
// invoice a provider makes, or onchain.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { msat, parseSats } from "./format";
import { Button, Copy, Outcome, Problem, Qr, TopBar } from "./parts";
import type { Code, Failure, LightningInvoice } from "./types";

type Way = "licash" | "lightning" | "onchain";

export function Receive(props: { back: () => void }) {
  const core = useCore();
  const [way, setWay] = useState<Way>("licash");
  const ways: { way: Way; label: string }[] = [
    { way: "licash", label: "Licash" },
    { way: "lightning", label: "Lightning" },
    ...(core.caps.onchain ? [{ way: "onchain" as Way, label: "Onchain" }] : []),
  ];
  return (
    <main data-testid="receive">
      <TopBar title="Receive" back={props.back} />
      <div class="tabs" role="tablist">
        {ways.map((w) => (
          <button
            key={w.way}
            role="tab"
            aria-selected={way === w.way}
            class={way === w.way ? "tab on" : "tab"}
            onClick={() => setWay(w.way)}
            data-testid={`way-${w.way}`}
          >
            {w.label}
          </button>
        ))}
      </div>
      {way === "licash" ? <Address method="payment_code" args={{}} /> : null}
      {way === "lightning" ? <Lightning /> : null}
      {way === "onchain" ? <Address method="bitcoin_code" args={{}} /> : null}
    </main>
  );
}

function Address(props: { method: string; args: Record<string, unknown> }) {
  const core = useCore();
  const [code, setCode] = useState<Code | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    setCode(null);
    setFailure(null);
    core.call<Code>(props.method, props.args).then(setCode, (e) => setFailure(failureOf(e)));
  }, [core, props.method]);
  if (failure) return <Problem title="Couldn't show the address" failure={failure} />;
  if (!code) return <p class="loading">Asking…</p>;
  return (
    <div class="address">
      <Qr text={code.qr} />
      <Copy text={code.text} testid="address" />
    </div>
  );
}

function Lightning() {
  const core = useCore();
  const [amount, setAmount] = useState("");
  const [memo, setMemo] = useState("");
  const [invoice, setInvoice] = useState<LightningInvoice | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const sats = parseSats(amount);
  const message = failure?.message ?? invoice?.reason ?? "";
  const providerHint = core.caps.providers && /\bno\b[^.!?\n]*\bproviders?\b/i.test(message)
    ? <p>Add a swap provider in Settings</p> : null;

  useEffect(() => {
    if (!invoice || invoice.state !== "pending") return;
    const timer = setInterval(() => {
      core.call<LightningInvoice>("follow_invoice", { hash: invoice.hash }).then(setInvoice, () => {});
    }, 2000);
    return () => clearInterval(timer);
  }, [core, invoice?.hash, invoice?.state]);

  const ask = async () => {
    setFailure(null);
    try {
      const args = { amount_msat: (sats ?? 0) * 1000, memo: memo.trim() || null };
      setInvoice(await core.call<LightningInvoice>("ask_invoice", args));
    } catch (e) {
      setFailure(failureOf(e));
    }
  };

  if (invoice?.state === "done") {
    return <Outcome mark="done" title="Received" line={msat(invoice.amount_msat)} />;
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
      </div>
    );
  }
  return (
    <div class="form">
      <label class="field">
        Amount
        <input inputMode="numeric" value={amount} onInput={(e) => setAmount(e.currentTarget.value)} placeholder="sat" data-testid="amount" />
      </label>
      <label class="field">
        What for (optional)
        <input value={memo} maxLength={140} onInput={(e) => setMemo(e.currentTarget.value)} />
      </label>
      {failure ? <Problem title="Couldn't make an invoice" failure={failure}>
        {providerHint}
      </Problem> : null}
      <div class="buttons">
        <Button label="Make invoice" onClick={ask} disabled={!sats} testid="ask-invoice" />
      </div>
    </div>
  );
}
