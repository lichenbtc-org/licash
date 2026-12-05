// A new wallet's first catching up, on Home (Home.kt `FirstCatchUp`, Sync.kt
// `CatchingUp`): the step under way in plain words and how far, or in
// advanced mode every step; until the wallet looked for its payments up to
// the chain's tip once. Later catching up is told by the connections dot.

import { useEffect, useState } from "preact/hooks";
import { useAnswer } from "./app";
import { catchSaid, catchStages, firstCatchingUp, type CatchStage } from "./home-logic";
import { useAdvanced } from "./prefs";
import { useTorStatus } from "./settings";
import type { Activity, HostState, Hub } from "./types";

/** Kept in this browser or webview: the wallet caught up with Bitcoin once (Prefs.kt `caughtUp`). Absent, not yet: shown only while it catches up and has nothing in its history. */
export const CAUGHT_UP_KEY = "licash.caught-up";

const store = (): Storage | null => {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
};

const readCaught = (): boolean => {
  try {
    return store()?.getItem(CAUGHT_UP_KEY) === "1";
  } catch {
    return false;
  }
};

function Bar(props: { fraction: number | null }) {
  return props.fraction === null ? <progress class="bar" aria-label="Catching up" /> : <progress class="bar" value={props.fraction} max={1} aria-label="Catching up" />;
}

function Row(props: { stage: CatchStage }) {
  const { stage } = props;
  return (
    <div class={`catch-row ${stage.state}`} data-testid={`stage ${stage.name}`}>
      <span class="catch-name">{stage.name}</span>
      <span class="catch-detail">{stage.detail}</span>
      {stage.state === "doing" ? <Bar fraction={stage.fraction} /> : null}
    </div>
  );
}

/** The card on Home while the wallet's first catching up lasts. */
export function FirstCatchUp(props: { state: HostState }) {
  const [advanced] = useAdvanced();
  const hubs = useAnswer<Hub[]>("hubs");
  const history = useAnswer<Activity[]>("history");
  const torStatus = useTorStatus(props.state.tor);
  const [caught, setCaught] = useState(readCaught);
  const stages = hubs && history ? catchStages({ tor: props.state.tor, torStatus, connections: props.state.connections, hubs: hubs.length, scan: props.state.scan }) : null;
  const catching = stages ? stages.some((s) => s.state !== "done") : true;
  // Caught up once the wallet looked in every block: remembered, so a later behind is the dot's to say.
  useEffect(() => {
    if (!stages || catching || !props.state.scan || caught) return;
    setCaught(true);
    try {
      store()?.setItem(CAUGHT_UP_KEY, "1");
    } catch {
      // No storage: it holds until the page is closed.
    }
  }, [catching, caught, !!stages]);
  if (!stages || !history || !firstCatchingUp(stages, caught, history.length === 0)) return null;
  const step = stages.find((s) => s.state !== "done")!;
  return (
    <div class="catching" data-testid="catching-up">
      {advanced ? (
        <div data-testid="sync-stages">
          {stages.map((s) => (
            <Row key={s.name} stage={s} />
          ))}
        </div>
      ) : (
        <>
          <p class="catch-said">{catchSaid(step, false)}</p>
          <Bar fraction={step.fraction} />
        </>
      )}
      <p class="hint">You can leave the app open in the background: it keeps catching up.</p>
    </div>
  );
}
