// Move notes from one hub to another, after Android's Move.kt: the hub to
// move to and the amount (all, if none), then the providers' offers to
// choose from, the cheapest first. If the chosen one fails before locking
// the notes, the core tries the next costing no more. The sheet stays open
// while a move is under way.

import { useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { FeeLine } from "./fee-sheet";
import { feeOf, host, msat, shortHost } from "./format";
import { amountOf, feeRose, moveFee, tried } from "./move-logic";
import { Button, Field, Group, Problem, Say, Sheet } from "./parts";
import { explain } from "./send-logic";
import type { Activity, Failure, Holding, MoveQuote } from "./types";

/** One of a few to pick, as a row: a radio, what it is and a line under it, and its value. */
function Choice(props: { on: boolean; title: string; value: string; sub?: string; pick: () => void; name: string; testid?: string }) {
  return (
    <label class={props.on ? "choice on" : "choice"}>
      <input type="radio" name={props.name} checked={props.on} onChange={props.pick} data-testid={props.testid} />
      <span class="choice-text">
        <span class="choice-title">{props.title}</span>
        {props.sub ? <span class="choice-sub">{props.sub}</span> : null}
      </span>
      <span class="choice-value">{props.value}</span>
    </label>
  );
}

/** Move notes from `from` to another of the wallet's hubs `hubs`; `moved` once under way, with its line of the history. */
export function MoveSheet(props: { from: Holding; hubs: Holding[]; moved: (line: Activity) => void; close: () => void }) {
  const core = useCore();
  const { from } = props;
  const others = props.hubs.filter((h) => h.hub !== from.hub);
  const [to, setTo] = useState<string | null>(others[0]?.hub ?? null);
  const [text, setText] = useState("");
  const [offers, setOffers] = useState<MoveQuote[] | null>(null);
  const [chosen, setChosen] = useState(0);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure | string | null>(null);
  const fail = (f: unknown) => setFailure({ ...failureOf(f), message: explain(failureOf(f)) });
  const offered = (target: string) => core.call<MoveQuote[]>("move_offers", { from: from.hub, to: target, amount_msat: amountOf(text) });
  const quote = offers?.[chosen];

  const go = async () => {
    setBusy(true);
    setFailure(null);
    try {
      if (offers === null && to !== null) {
        setOffers(await offered(to));
        setChosen(0);
      } else if (offers !== null) {
        try {
          props.moved(await core.call<Activity>("move_notes", { offers: tried(offers, chosen) }));
        } catch (e) {
          fail(e);
          const f = failureOf(e);
          // Its fee rose: offered again at the new price, to accept or not.
          if (f.kind === "fee_rose" && quote) {
            setOffers(await offered(quote.to));
            setChosen(0);
            setFailure(feeRose(Number(f.agreed_msat), Number(f.asked_msat)));
          }
        }
      }
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet title={`Move from ${shortHost(from.hub)}`} close={props.close} busy={busy}>
      {offers === null ? (
        <>
          <Group title="To">
            {others.map((o) => (
              <Choice key={o.hub} name="move-to" on={to === o.hub} title={shortHost(o.hub)} value={msat(o.available_msat)} pick={() => setTo(o.hub)} testid="move-to" />
            ))}
          </Group>
          <Field label="Amount (sat)" hint={`All ${msat(from.available_msat)} if empty`}>
            <input inputMode="decimal" autoComplete="off" value={text} onInput={(e) => setText(e.currentTarget.value)} data-testid="move-amount" />
          </Field>
        </>
      ) : (
        <>
          <Group title="Offers">
            {offers.map((o, i) => (
              <Choice
                key={o.provider}
                name="move-offer"
                on={chosen === i}
                title={`${msat(o.amount_msat)} arrive`}
                value={`Fee ${feeOf(o.fee_msat, o.amount_msat)}`}
                sub={`Through ${o.provider_name ?? host(o.provider)}`}
                pick={() => setChosen(i)}
                testid="move-offer"
              />
            ))}
          </Group>
          {quote ? <FeeLine label="Fee" fee={quote.fee_msat} amount={quote.amount_msat} parts={moveFee(quote)} testid="move-fee" /> : null}
          <Say text="If it never arrives, your notes come back once the lock expires." />
        </>
      )}
      {failure ? <Problem title="Couldn't move them" failure={failure} /> : null}
      <Button label={offers === null ? "See offers" : "Move"} disabled={busy || (offers === null && to === null)} onClick={go} testid="move-go" />
    </Sheet>
  );
}
