// Home: how much the wallet holds, first; Receive and Send; what happened.
// A phone's Home is Android's (the balance, the two buttons pinned below,
// an Activity handle); a desktop's puts recent activity beside the balance.

import { useState } from "preact/hooks";
import { ConnectionDot, useAnswer, useCore, useDesktop } from "./app";
import { ActivityRow } from "./activity";
import { NotSaved } from "./browser-controls";
import { failureOf } from "./core";
import { msat, sat, satsOf } from "./format";
import { Icon } from "./icons";
import { Actions, Button, Figures, Group, NetworkChip, Problem, StepCard, TestOnly, Wordmark } from "./parts";
import { useRouter } from "./router";
import type { Activity, Balance, HostState } from "./types";

export function Home(props: { state: HostState }) {
  const core = useCore();
  const router = useRouter();
  const desktop = useDesktop();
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
  const recent = [...props.state.incoming, ...(history ?? [])];
  const balanceArea = (
    <div class="balance-area">
      <Figures sats={total} testid="balance" />
      {balance && balance.notes_pending_msat > 0 ? <p class="quiet center">{msat(balance.notes_pending_msat)} on its way</p> : null}
      <TestOnly network={props.state.network} />
      {balance && balance.onchain > 0 ? (
        <StepCard icon="bitcoin" title="Onchain" sub="Not in Licash yet: move it to pay with it.">
          <p class="card-figure" data-testid="onchain">
            {sat(balance.onchain)}
          </p>
          {core.caps.onchain ? <Button label="Move to Licash" kind="quiet" onClick={move} testid="move" /> : null}
          {moveFailure ? <Problem title="Couldn't move" failure={moveFailure} /> : null}
        </StepCard>
      ) : null}
      {props.state.problem ? <Problem title="Couldn't catch up" failure={props.state.problem} /> : null}
      {!core.caps.persistent ? <NotSaved /> : null}
    </div>
  );
  const buttons = (
    <Actions row>
      <Button label="Receive" onClick={() => router.push({ page: "receive" })} testid="to-receive" />
      <Button label="Send" kind="quiet" onClick={() => router.push({ page: "send" })} testid="to-send" />
    </Actions>
  );

  if (desktop) {
    return (
      <main class="page wide" data-testid="home">
        <div class="home-grid">
          <div class="home-main">
            <h1 class="page-title">Home</h1>
            {balanceArea}
            {buttons}
          </div>
          <div class="home-recent">
            <h2 class="section-title">Recent activity</h2>
            {recent.length ? (
              <Group>
                {recent.slice(0, 8).map((a) => (
                  <ActivityRow key={`${a.kind}-${a.id}`} activity={a} />
                ))}
              </Group>
            ) : (
              <p class="empty">Nothing yet</p>
            )}
            {recent.length ? (
              <Button label="See all activity" kind="quiet" onClick={() => router.push({ page: "activity" })} testid="to-activity" />
            ) : null}
          </div>
        </div>
      </main>
    );
  }
  return (
    <main class="page home" data-testid="home">
      <header class="top home-top">
        <Wordmark />
        <NetworkChip network={props.state.network} />
        <ConnectionDot state={props.state} />
        <span class="spacer" />
        <button class="icon-button" aria-label="Settings" onClick={() => router.push({ page: "settings" })} data-testid="to-settings">
          <Icon name="settings" />
        </button>
      </header>
      {balanceArea}
      {buttons}
      <button class="handle" onClick={() => router.push({ page: "activity" })} data-testid="to-activity">
        <Icon name="chevron" size={24} class="up" />
        Activity
      </button>
    </main>
  );
}
