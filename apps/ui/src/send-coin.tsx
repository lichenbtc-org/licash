// Sending one coin onchain, whole, to an address of the person's choosing:
// the way out that needs no hub and no swap provider (CoinSend.kt). The
// coin goes alone and nothing comes back, so that nothing else shows on the
// chain. A sheet over Money's onchain page: the address, what it costs,
// then sent, or under way while Bitcoin has not taken it.

import { useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { COIN_SEND_FINAL, COIN_SEND_SAYS, COIN_SEND_TITLE, coinQuoteRows, coinSentOutcome, coinWarning } from "./coin-send-logic";
import { failureOf } from "./core";
import { Actions, Button, Field, Group, Line, Outcome, Problem, Say, Sheet } from "./parts";
import { NO_QR, readImage } from "./qr-decode";
import { ScanSheet, useImageTarget } from "./scanner";
import { explain } from "./send-logic";
import { anyNoReserve } from "./vault-logic";
import type { CoinSendQuote, CoinSent, Contract, SendableCoin } from "./types";

export function SendCoinSheet(props: { coin: SendableCoin; close: () => void }) {
  const core = useCore();
  const noReserve = anyNoReserve(useAnswer<Contract[]>("contracts"));
  const [text, setText] = useState("");
  const [quote, setQuote] = useState<CoinSendQuote | null>(null);
  const [sent, setSent] = useState<CoinSent | null>(null);
  const [sending, setSending] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const address = text.trim();
  const warning = coinWarning(props.coin, noReserve);

  /** Said in the app's words, as Send says what failed. */
  const fail = (e: unknown) => setFailure(explain(failureOf(e)));

  const review = async () => {
    setFailure(null);
    try {
      setQuote(await core.call<CoinSendQuote>("coin_send_quote", { coin: props.coin.coin, to: address }));
    } catch (e) {
      fail(e);
    }
  };

  const send = async () => {
    if (!quote) return;
    setFailure(null);
    setSending(true);
    try {
      setSent(await core.call<CoinSent>("send_coin", { coin: props.coin.coin, to: quote.to, fee_rate: quote.fee_rate }));
    } catch (e) {
      fail(e);
    } finally {
      setSending(false);
    }
  };

  // An address typed again is a new one to review: the quote shown was of the last.
  const edit = (value: string) => {
    setText(value);
    setQuote(null);
    setFailure(null);
  };

  const image = useImageTarget(async (file) => {
    const found = file ? await readImage(file) : null;
    if (found) return edit(found.trim());
    setFailure(file ? NO_QR : "Drop an image of a QR code.");
  });

  if (sent && quote) {
    const outcome = coinSentOutcome(sent, quote);
    return (
      <Sheet title={COIN_SEND_TITLE} close={props.close}>
        <div data-testid="send-coin-outcome">
          <Outcome mark={outcome.mark} title={outcome.title} line={outcome.line} cheer>
            <Button label="Done" onClick={props.close} testid="send-coin-done" />
          </Outcome>
        </div>
      </Sheet>
    );
  }

  return (
    <Sheet title={COIN_SEND_TITLE} close={props.close} busy={sending || scanning}>
      <div data-testid="send-coin">
        <Say text={COIN_SEND_SAYS} />
        {warning ? (
          <div data-testid="send-coin-fee-coin">
            <Say text={warning} />
          </div>
        ) : null}
        <Field label="Address">
          <textarea
            rows={3}
            value={text}
            onInput={(e) => edit(e.currentTarget.value)}
            placeholder="A Bitcoin or silent payment address"
            spellcheck={false}
            autoComplete="off"
            disabled={sending}
            data-testid="send-coin-address"
            class={image.dropping ? "dropping" : undefined}
            {...image.target}
          />
        </Field>
        {quote ? (
          <>
            <Group>
              {coinQuoteRows(quote).map((r) => (
                <Line key={r.tag} label={r.label} value={r.value} testid={r.tag} />
              ))}
            </Group>
            <Say text={COIN_SEND_FINAL} />
          </>
        ) : null}
        {failure ? <Problem title="Couldn't send" failure={failure} /> : null}
        <Actions>
          {quote ? (
            <Button label="Send" onClick={send} disabled={sending} testid="send-coin-confirm" />
          ) : (
            <Button label="Review" onClick={review} disabled={!address} testid="send-coin-review" />
          )}
          {quote ? null : <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="send-coin-scan" />}
          {quote || typeof navigator === "undefined" || !navigator.clipboard?.readText ? null : (
            <Button label="Paste" kind="quiet" onClick={() => void navigator.clipboard.readText().then((t) => t.trim() && edit(t.trim()), () => {})} testid="send-coin-paste" />
          )}
        </Actions>
        {scanning ? <ScanSheet close={() => setScanning(false)} onText={(found) => edit(found.trim())} what="Scan an address" /> : null}
      </div>
    </Sheet>
  );
}
