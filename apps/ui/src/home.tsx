// Home: how much the wallet holds, first; Receive and Send; what happened.

import { useAnswer, useCore, type Screen } from "./app";
import { failureOf } from "./core";
import { ago, msat, sat, satsOf } from "./format";
import { NotSaved } from "./browser-controls";
import { Button, Group, Problem, TestOnly, TopBar } from "./parts";
import type { Activity, Balance, HostState, Kind, Stage } from "./types";
import { useState } from "preact/hooks";

const KIND_WORDS: Record<Kind, string> = {
  sent: "Sent",
  received: "Received",
  moved: "Moved to Licash",
  onchain: "Received onchain",
  lightning: "Paid over Lightning",
  invoice: "Received over Lightning",
  payout: "Sent onchain",
  contract: "Vault",
  swap: "Swapped",
  optimized: "Tidied up",
  funded: "Vault set up",
  closed: "Vault ended",
};

const INCOMING: Kind[] = ["received", "onchain", "invoice"];
const OUTGOING: Kind[] = ["sent", "lightning", "payout"];

const STAGE_WORDS: Record<Stage, string> = { done: "", pending: "Pending", failed: "Failed" };

export function Home(props: { state: HostState; go: (screen: Screen) => void }) {
  const core = useCore();
  const balance = useAnswer<Balance>("balance");
  const history = useAnswer<Activity[]>("history");
  const [moveFailure, setMoveFailure] = useState<string | null>(null);
  const total = balance ? satsOf(balance.notes_msat) + balance.onchain : null;
  const move = async () => {
    setMoveFailure(null);
    try {
      await core.call("move_to_licash");
    } catch (e) {
      setMoveFailure(failureOf(e).message);
    }
  };
  return (
    <main data-testid="home">
      <TopBar title="Licash">
        <button class="icon" aria-label="Settings" onClick={() => props.go("settings")} data-testid="to-settings">
          ⚙
        </button>
      </TopBar>
      <TestOnly network={props.state.network} />
      <div class="figure" data-testid="balance">
        {total === null ? "…" : sat(total)}
      </div>
      {balance && balance.notes_pending_msat > 0 ? (
        <p class="quiet center">{msat(balance.notes_pending_msat)} on its way</p>
      ) : null}
      {balance && balance.onchain > 0 ? (
        <Group>
          <div class="line">
            <span class="label">Onchain</span>
            <span class="value" data-testid="onchain">{sat(balance.onchain)}</span>
          </div>
          <p class="hint">Not in Licash yet: move it to pay with it.</p>
          {core.caps.onchain ? <Button label="Move to Licash" kind="quiet" onClick={move} testid="move" /> : null}
          {moveFailure ? <Problem title="Couldn't move" failure={moveFailure} /> : null}
        </Group>
      ) : null}
      {props.state.problem ? <Problem title="Couldn't catch up" failure={props.state.problem} /> : null}
      {!core.caps.persistent ? <NotSaved /> : null}
      <div class="buttons row">
        <Button label="Receive" onClick={() => props.go("receive")} testid="to-receive" />
        <Button label="Send" kind="quiet" onClick={() => props.go("send")} testid="to-send" />
      </div>
      {props.state.incoming.length ? (
        <Group title="On their way">
          {props.state.incoming.map((a) => (
            <Row key={a.id} activity={a} />
          ))}
        </Group>
      ) : null}
      {history && history.length ? (
        <Group title="Activity">
          {history.map((a) => (
            <Row key={`${a.kind}-${a.id}`} activity={a} />
          ))}
        </Group>
      ) : null}
    </main>
  );
}

function Row(props: { activity: Activity }) {
  const a = props.activity;
  const sign = INCOMING.includes(a.kind) ? "+" : OUTGOING.includes(a.kind) ? "−" : "";
  const stage = STAGE_WORDS[a.state];
  return (
    <div class={`line activity ${a.state}`} data-testid="activity">
      <span class="label">
        {KIND_WORDS[a.kind]}
        {a.memo ? <span class="quiet"> · {a.memo}</span> : null}
        <br />
        <span class="quiet">
          {stage ? `${stage} · ` : ""}
          {a.at ? ago(a.at) : ""}
        </span>
      </span>
      <span class="value">
        {sign}
        {msat(a.amount_msat)}
      </span>
    </div>
  );
}
