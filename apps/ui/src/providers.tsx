// Every provider's offer for a payment, once asked, to choose another than
// the one picked: advanced mode only, as in Android's Send.kt (Providers).

import { useState } from "preact/hooks";
import { failureOf } from "./core";
import { Button, Value, Waited } from "./parts";
import type { Offer } from "./send-logic";

/** `load` the offers (each with `choose`) when asked: "All providers", then the list, "Chosen" on the current. */
export function Providers(props: { load: () => Promise<(Offer & { choose: () => void })[]> }) {
  const [offers, setOffers] = useState<(Offer & { choose: () => void })[] | null>(null);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ask = async () => {
    setAsking(true);
    setError(null);
    try {
      setOffers(await props.load());
    } catch (e) {
      setError(failureOf(e).message);
    }
    setAsking(false);
  };
  return (
    <div class="providers" data-testid="providers-box">
      {offers === null ? (
        <Button label={asking ? "Asking the providers…" : "All providers"} kind="quiet" onClick={ask} disabled={asking} testid="providers" />
      ) : (
        <>
          <h3 class="providers-title">{offers.length === 1 ? "The only provider" : `${offers.length} providers`}</h3>
          {offers.map((o) => (
            <div class="provider" key={o.name + o.cost + (o.detail ?? "")} data-testid="provider">
              <span class="entry-text">
                <span class="entry-title" data-testid="offer-cost">
                  <Value value={o.cost} />
                </span>
                <span class="entry-sub">{o.detail ? `${o.name}, ${o.detail}` : o.name}</span>
              </span>
              {o.current ? (
                <span class="chosen">Chosen</span>
              ) : (
                <Button label="Use" kind="quiet" small onClick={o.choose} testid={`use-${o.name}`} />
              )}
            </div>
          ))}
        </>
      )}
      {asking ? <Waited /> : null}
      {error ? <p class="hint error">{error}</p> : null}
    </div>
  );
}
