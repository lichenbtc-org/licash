// A contract being prepared that has stopped making progress: the browser's
// preparation (garbling the contract's parts, which the hub then checks) runs
// in the page and can stall, as a reload would cure. Said when the parts done
// stand still for two minutes, as this view watched them: the core says no
// time, and there is no time limit on the whole. "Start again" is the reload,
// without losing the page (`restart_preparing`). Only where the host has the
// call (`caps.restartPreparing`): the native wallets cannot hang there.

import { useEffect, useState } from "preact/hooks";
import { pokeAnswers, useCore } from "./app";
import { failureOf } from "./core";
import { Button, Problem, Say } from "./parts";
import { PREPARING_RESTART, PREPARING_STALLED, preparingStalled, watchPreparing, type PreparingWatch } from "./vault-logic";
import type { OpeningStep } from "./types";

/** What was seen of each contract's parts done, by its id: kept across the pages that show it, so that moving between them does not start the wait afresh. */
const seen = new Map<string, PreparingWatch>();

/** How often the view looks again at the clock while it watches: its own timer, nothing is asked of the wallet. */
const LOOK_MS = 5_000;

/** Whether the preparation of contract `id`, at `step`, is stalled; `again` starts the wait afresh. */
export function usePreparingWatch(id: string, step: OpeningStep | null | undefined): { stalled: boolean; again: () => void } {
  const [, tick] = useState(0);
  const now = Date.now();
  const watch = watchPreparing(seen.get(id) ?? null, step, now);
  if (watch) seen.set(id, watch);
  else seen.delete(id);
  const watching = watch !== null;
  useEffect(() => {
    if (!watching) return;
    const timer = setInterval(() => tick((n) => n + 1), LOOK_MS);
    return () => clearInterval(timer);
  }, [watching]);
  return {
    stalled: preparingStalled(watch, now),
    again: () => {
      const current = seen.get(id);
      if (current) seen.set(id, { ...current, since: Date.now() });
      tick((n) => n + 1);
    },
  };
}

/** The line, button and reassurance of a stalled preparation: nothing otherwise. */
export function PreparingHelp(props: { id: string; step: OpeningStep | null | undefined }) {
  const core = useCore();
  const { stalled, again } = usePreparingWatch(props.id, props.step);
  const [failure, setFailure] = useState<string | null>(null);
  if (!core.caps.restartPreparing || !stalled) return null;
  const restart = async () => {
    setFailure(null);
    try {
      await core.call("restart_preparing");
    } catch (e) {
      // Refused: it moved on by itself, nothing is being prepared now; the answers say where it stands.
      const f = failureOf(e);
      if (f.kind !== "invalid") setFailure(f.message);
    }
    again();
    pokeAnswers();
  };
  return (
    <div class="stack" data-testid="preparing-stalled">
      <p class="hint error">{PREPARING_STALLED}</p>
      <Button label="Start again" kind="quiet" onClick={restart} testid="restart-preparing" />
      <Say text={PREPARING_RESTART} />
      {failure ? <Problem title="Couldn't start again" failure={failure} /> : null}
    </div>
  );
}
