// The confirmation of a dust donation, and the names of those donated to.
// Nothing is donated without it: the sheet shows to whom, how much, the fee
// and what is left there, and gives only on its button.

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { useCore } from "./app";
import { DUST_CHANGED, DUST_FINAL, DUST_UNANSWERED, doneeName, dustRows, staleDust, unansweredDust } from "./dust-logic";
import { keyOf } from "./everyday";
import { Button, Line, Problem, Say, Sheet } from "./parts";
import type { Activity, Bridge, Dust } from "./types";

/** Asks the donation of `dust` and, once it is given or the balance has changed, `done` to reload what shows it. */
export function DonateSheet(props: { dust: Dust; close: () => void; done: () => void }) {
  const core = useCore();
  const { failure, run } = useAction();
  const [working, setWorking] = useState(false);
  const [given, setGiven] = useState(false);
  const stale = failure !== null && staleDust(failure.message);
  const unanswered = failure !== null && unansweredDust(props.dust, failure);
  useEffect(() => {
    if (failure) props.done();
  }, [failure]);
  return (
    <Sheet title="Donate dust" close={props.close} busy={working}>
      <Say text={DUST_FINAL} />
      {dustRows(props.dust).map(([label, value, testid]) => (
        <Line key={label} label={label} value={value} testid={testid} />
      ))}
      {given ? <p class="hint" data-testid="dust-given">Donated. It is in Activity.</p> : null}
      {stale ? <p class="hint" data-testid="dust-changed">{DUST_CHANGED}</p> : null}
      {unanswered ? <p class="hint" data-testid="dust-unanswered">{DUST_UNANSWERED}</p> : null}
      {failure && !stale && !unanswered ? <Problem title="Couldn't donate" failure={failure} /> : null}
      {given || stale || unanswered ? (
        <Button label="Done" onClick={props.close} testid="dust-done" />
      ) : (
        <>
          <Button
            label="Donate"
            kind="danger"
            disabled={working}
            onClick={async () => {
              setWorking(true);
              const answer = await run(() => core.call("donate_dust", { place: props.dust.place, url: props.dust.url, amount_msat: props.dust.amount_msat }));
              setWorking(false);
              if (answer !== undefined) {
                setGiven(true);
                props.done();
              }
            }}
            testid="dust-donate"
          />
          <Button label="Cancel" kind="quiet" onClick={props.close} testid="dust-cancel" />
        </>
      )}
    </Sheet>
  );
}

/** Whom each donation of `lines` went to, by `kind:id`: a bridge by its name, a hub by its host. */
export function useDonees(lines: Activity[] | null): Record<string, string> {
  const core = useCore();
  const [bridges, setBridges] = useState<Pick<Bridge, "url" | "name">[]>([]);
  const donations = (lines ?? []).filter((a) => a.kind === "dust_donation");
  useEffect(() => {
    if (!donations.length || !core.caps.bridges) return;
    let current = true;
    core.call<Bridge[]>("bridges").then(
      (found) => current && setBridges(found),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, donations.length]);
  return Object.fromEntries(donations.map((a) => [keyOf(a), doneeName(a.detail, bridges)]));
}
