// Home: how much the wallet holds, first; Receive and Send; what happened.
// A phone's Home is Android's (the balance, the two buttons pinned below,
// an Activity handle); a desktop's puts recent activity beside the balance.

import { useEffect, useState } from "preact/hooks";
import { VaultCards, VaultStepCard, useVaultStep } from "./vaults";
import { ProtectionShares } from "./money";
import { ConnectionDot, useAnswer, useCore, useDesktop } from "./app";
import { ActivityRow, amountsSaid } from "./activity";
import { FirstCatchUp } from "./catching-up";
import { NotSaved } from "./browser-controls";
import { KeepOpenBanner } from "./keep-open";
import { StorageBanner } from "./storage-banner";
import { HubBackupsAsk } from "./hub-backups";
import { IncomingReview } from "./receipt-activity";
import { PullToLook } from "./pull";
import { useSwipeUp } from "./swipe-up";
import { failureOf } from "./core";
import { useContactNames } from "./contacts";
import { useDonees } from "./dust";
import { keyOf, nextStep, protection, shownHistory } from "./everyday";
import { sat } from "./format";
import { Icon } from "./icons";
import { type Glance, HELD_ONCHAIN, figureSize, glance, gaugeShare, headline, held, maybeUnpaid, openingHub, protectionLabel, totalMsat } from "./home-logic";
import { Actions, Button, Entry, Group, NetworkChip, Problem, Say, Sheet, StepCard, Value, Wordmark } from "./parts";
import { useAdvanced } from "./prefs";
import { useRouter } from "./router";
import { FUND_SEND, hasVault } from "./vault-logic";
import type { Activity, Balance, Contract, Details, HostState } from "./types";

const NO_VAULTS = "Open a contract with it to use it in Licash.";

/** The `moved` lines under way whose payment on Bitcoin was never sent: Home leaves them out (Watch.kt `unpaid`). */
function useUnpaid(history: Activity[] | null): ReadonlySet<string> {
  const core = useCore();
  const [unpaid, setUnpaid] = useState<ReadonlySet<string>>(new Set());
  const asked = (history ?? []).filter(maybeUnpaid).slice(0, 8);
  const key = asked.map(keyOf).join(",");
  useEffect(() => {
    if (!core.caps.details || !asked.length) return setUnpaid(new Set());
    let current = true;
    Promise.all(asked.map((a) => core.call<Details>("details", { kind: a.kind, id: a.id }).then((d) => (d.type === "moved" && d.payment === null ? keyOf(a) : null), () => null))).then(
      (keys) => current && setUnpaid(new Set(keys.filter((k): k is string => k !== null))),
    );
    return () => {
      current = false;
    };
  }, [core, key]);
  return unpaid;
}

/** What is going on, in a pill: a payment under way, a vault being opened, or a look that fell short (Home.kt `Going`). */
function Going(props: { going: Glance }) {
  const core = useCore();
  const router = useRouter();
  const [why, setWhy] = useState<string | null>(null);
  const g = props.going;
  const open = (): (() => void) | undefined => {
    switch (g.type) {
      case "one":
        return core.caps.details ? () => router.push({ page: "details", sub: keyOf(g.activity) }) : undefined;
      case "many":
        return () => router.push({ page: "activity" });
      case "returning":
        return core.caps.holdings ? () => router.push({ page: "money", sub: "onchain" }) : undefined;
      case "protecting":
        return core.caps.holdings ? () => router.push({ page: "money", sub: `hub:${encodeURIComponent(g.hub)}` }) : undefined;
      case "behind":
        return () => setWhy(g.reason);
    }
  };
  const go = open();
  const inner = (
    <>
      {g.type === "behind" ? <Icon name="warning" size={18} /> : <span class="spinner" aria-hidden="true" />}
      <span class="pill-text" data-testid="status">{g.text}</span>
      {go ? <Icon name="chevron" size={20} class="chevron" /> : null}
    </>
  );
  return (
    <>
      {go ? (
        <button class="pill going" onClick={go} data-testid="going">{inner}</button>
      ) : (
        <span class="pill going" data-testid="going">{inner}</span>
      )}
      {why !== null ? (
        <Sheet title="Not up to date" close={() => setWhy(null)}>
          <Say text={why} />
        </Sheet>
      ) : null}
    </>
  );
}

/** What the wallet holds, and how much of it is protected: both open where the money is (Home.kt `Total`). */
function Total(props: { balance: Balance | null; opening: boolean }) {
  const core = useCore();
  const router = useRouter();
  const lead = props.balance ? headline(props.balance) : null;
  const figure = lead ? lead.figure : null;
  const heldNow = props.balance ? held(props.balance) : null;
  // Said beside the balance only where vaults are: with none, all of it is on a hub's word. Not while one is being set up.
  const label = heldNow && core.caps.vaults && !props.opening ? protectionLabel(heldNow) : null;
  const where = lead ? lead.label : null;
  const to = core.caps.holdings ? () => router.push({ page: "money" }) : undefined;
  const toOnchain = core.caps.holdings ? () => router.push({ page: "money", sub: "onchain" }) : undefined;
  const onchainRow = props.balance && !heldNow?.onchainOnly && props.balance.onchain > 0 ? sat(props.balance.onchain) : null;
  const figures = (
    <div class="figures" data-testid="balance">
      <span class={`figure-number ${figure ? figureSize(figure) : "large"}`}>
        <Value value={figure ?? "…"} />
      </span>
      {figure ? <span class="figure-unit"> sat</span> : null}
    </div>
  );
  return (
    <>
      {to ? (
        <button class="balance-button" onClick={to} aria-label="Where the money is" data-testid="to-money">
          {figures}
        </button>
      ) : (
        figures
      )}
      {where ? <span class="balance-label" data-testid="balance-label">{where}</span> : null}
      {label && heldNow ? (
        <button class="gauge-button" onClick={to} disabled={!to} data-testid="gauge">
          {/* Bitcoin held onchain is neither protected nor on credit: no gauge to fill, its own sign, none of the green. */}
          {label === HELD_ONCHAIN ? null : (
            <span class="home-gauge" role="img" aria-label={label}>
              <span class="home-gauge-fill" style={{ width: `${gaugeShare(heldNow) * 100}%` }} />
            </span>
          )}
          <span class={label === "Protected" ? "gauge-label on" : "gauge-label"}>
            <Icon name={label === HELD_ONCHAIN ? "bitcoin" : label === "Not protected" ? "warning" : "shield"} size={16} />
            <span data-testid="protection">{label}</span>
          </span>
        </button>
      ) : null}
      {onchainRow ? (
        <button class="onchain-row" onClick={toOnchain} disabled={!toOnchain} data-testid="onchain-balance">
          <Icon name="bitcoin" size={16} />
          <span>{onchainRow} onchain</span>
        </button>
      ) : null}
    </>
  );
}

export function Home(props: { state: HostState }) {
  const core = useCore();
  const router = useRouter();
  const swipe = useSwipeUp(() => router.push({ page: "activity" }), core.kind === "desktop");
  const desktop = useDesktop();
  const balance = useAnswer<Balance>("balance");
  const history = useAnswer<Activity[]>("history");
  const next = nextStep(balance);
  const vaultNext = useVaultStep();
  const [moveFailure, setMoveFailure] = useState<string | null>(null);
  const contracts = useAnswer<Contract[]>("contracts") ?? [];
  const unpaid = useUnpaid(history);
  const [advanced] = useAdvanced();
  const going = glance({ incoming: props.state.incoming, history: history ?? [], contracts, unpaid, problem: props.state.problem, returning: balance?.returning, advanced, now: Date.now() / 1000 });
  const move = async () => {
    setMoveFailure(null);
    try {
      await core.call("move_to_licash");
    } catch (e) {
      setMoveFailure(failureOf(e).message);
    }
  };
  // Grayed with nothing to send, but still taking a tap: it says what is missing (Funding.kt `canSend`).
  const canSend = !balance || totalMsat(balance) > 0 || hasVault(contracts);
  const recent = [...props.state.incoming, ...shownHistory(history ?? [], advanced)];
  const recentSaid = amountsSaid(recent.slice(0, 8));
  const names = { ...useContactNames(history), ...useDonees(history) };
  const balanceArea = (
    <div class="balance-area">
      <Total balance={balance} opening={openingHub(contracts) !== null} />
      <KeepOpenBanner />
      <StorageBanner />
      <HubBackupsAsk />
      {going ? <Going going={going} /> : null}
      <IncomingReview />
      {core.caps.vaults && vaultNext ? <VaultStepCard next={vaultNext} /> : null}
      {!core.caps.vaults && next ? (
        <StepCard icon="bitcoin" title={`${sat(next.coin)} onchain`} sub={NO_VAULTS} testid="next-step">
          {core.caps.holdings ? <Button label="See it" kind="quiet" onClick={() => router.push({ page: "money", sub: "onchain" })} testid="next-step-go" /> : null}
          {!core.caps.holdings && core.caps.onchain ? <Button label="Move to Licash" kind="quiet" onClick={move} testid="move" /> : null}
          {moveFailure ? <Problem title="Couldn't move" failure={moveFailure} /> : null}
        </StepCard>
      ) : null}
      {core.caps.holdings ? <FirstCatchUp state={props.state} /> : null}
      {!core.caps.persistent ? <NotSaved /> : null}
    </div>
  );
  const buttons = (
    <Actions row>
      <Button label="Receive" onClick={() => router.push({ page: "receive" })} testid="to-receive" />
      {/* Grayed with nothing to send, but still taking a tap: where contracts are, to the funding guide, which says what is missing and where it is got (Home.kt `setup(NOTHING_TO_SEND)`). */}
      <Button label="Send" grayed={!canSend} onClick={() => router.push(canSend || !core.caps.vaults ? { page: "send" } : { page: "vaults", sub: FUND_SEND })} testid="to-send" />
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
            {/* The room a wide window has, filled with what the balance's page and the contracts' hold (Android keeps both a tap away). */}
            {balance && core.caps.vaults && protection(balance).total > 0 ? (
              <Group title="Where your money is">
                <ProtectionShares balance={balance} contracts={contracts} />
                {core.caps.holdings ? <Entry title="Balance" sub="Where it is, hub by hub" onClick={() => router.push({ page: "money" })} testid="home-to-balance" /> : null}
              </Group>
            ) : null}
          </div>
          <div class="home-recent">
            <h2 class="section-title">Recent activity</h2>
            {recent.length ? (
              <Group>
                {recent.slice(0, 8).map((a, i) => (
                  <ActivityRow
                    key={`${a.kind}-${a.id}`}
                    activity={a}
                    said={recentSaid[i]}
                    coming={props.state.incoming.includes(a)}
                    contact={names[keyOf(a)]}
                    open={core.caps.details ? () => router.push({ page: "details", sub: keyOf(a) }) : undefined}
                  />
                ))}
              </Group>
            ) : (
              <p class="empty">Nothing yet</p>
            )}
            {recent.length ? (
              <Button label="See all activity" kind="quiet" onClick={() => router.push({ page: "activity" })} testid="to-activity" />
            ) : null}
            {core.caps.vaults ? (
              <>
                <VaultCards />
                <Button label="See contracts" kind="quiet" onClick={() => router.push({ page: "vaults" })} testid="home-to-vaults" />
              </>
            ) : null}
          </div>
        </div>
      </main>
    );
  }
  return (
    <main class="page home" data-testid="home" {...swipe}>
      <header class="top home-top">
        <Wordmark />
        <NetworkChip network={props.state.network} />
        <ConnectionDot state={props.state} />
        <span class="spacer" />
        <button class="icon-button" aria-label="Settings" onClick={() => router.push({ page: "settings" })} data-testid="to-settings">
          <Icon name="settings" />
        </button>
      </header>
      <PullToLook>
        {balanceArea}
        {buttons}
      </PullToLook>
      <button class="handle" onClick={() => router.push({ page: "activity" })} data-testid="to-activity">
        <Icon name="chevron" size={24} class="up" />
        Activity
      </button>
    </main>
  );
}
