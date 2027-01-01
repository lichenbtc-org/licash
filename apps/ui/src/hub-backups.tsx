// Backups at the hubs (Backup.kt `AutoBackupSheet`'s "Hub backups"): the
// wallet keeps a sealed copy of its notes at each hub that keeps them, once on
// (a browser wallet's owner is asked first), and reads it back to check. Here,
// the switch, the ask on Home and where the backups stand at each hub; and the
// look for those of this wallet, which a wallet restored from its words makes
// first, and Settings again.

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { pokeAnswers, useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { HUB_BACKUPS_DUE, HUB_BACKUPS_SAYS, HUB_BACKUPS_UNSAVED, hubBackupLine, hubRestoreContractLines, hubRestoreSays } from "./backup-says";
import { hubBackupsAsk, hubBackupsShown, lookForHubBackups, setHubBackups } from "./hub-backups-logic";
import { Actions, Button, Line, Notice, Problem, Say, Sheet, Toggle, TopBar, Waited } from "./parts";
import type { Failure, HubBackupStatus, HubRestore, Network } from "./types";

/** A moment, in the person's own language and zone. */
const when = (seconds: number) => new Date(seconds * 1000).toLocaleString();

/** How the backups at the hubs stand, in a line for the Backup page: `on` is what the wallet answered (null until it does), `due` that its owner has yet to choose, `status` each hub's standing (null until told). */
export function hubBackupsState(on: boolean | null, due: boolean, status: HubBackupStatus[] | null): string {
  if (due) return "Not on yet";
  if (on === null || (on && status === null)) return "Sealed copy of your notes, at your hubs";
  if (!on) return "Off";
  return status!.some((s) => s.last_written_at !== null) ? "On, at your hubs" : "On, not saved yet";
}

/** On Home, while the wallet's owner has yet to say whether it backs up to its hubs: what is not on, what it would do, and the two answers. Either is recorded; ignoring it records nothing. */
export function HubBackupsAsk() {
  const core = useCore();
  const asking = useAction();
  const [busy, setBusy] = useState(false);
  if (!hubBackupsAsk(useHostState())) return null;
  const answer = async (on: boolean) => {
    setBusy(true);
    await asking.run(() => setHubBackups(core, on));
    pokeAnswers();
    setBusy(false);
  };
  return (
    <Notice title={HUB_BACKUPS_DUE} text={HUB_BACKUPS_SAYS} status testid="hub-backups-ask">
      <Actions row inline>
        <Button label="Turn on" small disabled={busy} onClick={() => answer(true)} testid="hub-backups-on" />
        <Button label="Keep off" kind="quiet" small disabled={busy} onClick={() => answer(false)} testid="hub-backups-off" />
      </Actions>
      {asking.failure ? <Problem title="Couldn't change it" failure={asking.failure} /> : null}
    </Notice>
  );
}

/** The switch of the backups at the hubs, with what they cost: also on the page a new wallet is backed up on. `shown` is what it shows. */
export function useHubBackupsSwitch(): { shown: boolean; view: preact.JSX.Element } {
  const core = useCore();
  const on = useAnswer<boolean>("hub_backups");
  const [wanted, setWanted] = useState<boolean | null>(null);
  const turning = useAction();
  const turn = async (to: boolean) => {
    setWanted(to);
    await turning.run(() => setHubBackups(core, to));
    pokeAnswers();
    setWanted(null);
  };
  const shown = hubBackupsShown(wanted, on);
  return {
    shown,
    view: (
      <>
        <Toggle title="Hub backups" sub={HUB_BACKUPS_SAYS} on={shown} disabled={on === null || wanted !== null} set={(to) => void turn(to)} testid="hub-backups" />
        {turning.failure ? <Problem title="Couldn't change it" failure={turning.failure} /> : null}
      </>
    ),
  };
}

/** The backups at the hubs: the switch, each hub's standing, and the look for this wallet's backup again. */
export function HubBackupsSheet(props: { close: () => void }) {
  const core = useCore();
  const host = useHostState();
  const network = host?.network ?? null;
  const due = host?.hub_backups_due === true;
  const { shown, view } = useHubBackupsSwitch();
  const status = useAnswer<HubBackupStatus[]>("hub_backup_status");
  const [stage, setStage] = useState<string | null>(null);
  const [found, setFound] = useState<HubRestore | null>(null);
  const looking = useAction();
  const look = async () => {
    setFound(null);
    const answer = await looking.run(() => lookForHubBackups(core, network, setStage));
    setStage(null);
    if (answer) setFound(answer);
    pokeAnswers();
  };
  return (
    <Sheet title="Hub backups" close={props.close} busy={stage !== null}>
      {view}
      {due ? <Say text={HUB_BACKUPS_UNSAVED} /> : null}
      {shown ? (
        (status ?? []).length ? (
          (status ?? []).map((s) => <Line key={s.hub} label={s.hub.replace(/^https?:\/\//, "")} value={hubBackupLine(s, when)} testid="hub-backup" />)
        ) : (
          <Say text="None of your hubs keeps backups yet." />
        )
      ) : null}
      {stage ? <Waited stage={stage} /> : null}
      {found ? <Say text={hubRestoreSays(found, when)} /> : null}
      {found ? hubRestoreContractLines(found).map((line) => <Say key={line} text={line} />) : null}
      {looking.failure ? <Problem title="Couldn't look for backups" failure={looking.failure} /> : null}
      <Button label="Look for hub backups again" kind="quiet" disabled={stage !== null} onClick={look} testid="hub-backups-look" />
    </Sheet>
  );
}

/**
 * The step after a wallet is restored from its words alone: the hubs asked
 * for the backup they keep of it, with what was found said, and skipped at any
 * time. `done` is told whether a hub of the wallet was found.
 */
export function FindHubBackups(props: { network: Network | null; done: (found: boolean) => void }) {
  const core = useCore();
  const [stage, setStage] = useState<string | null>(null);
  const [found, setFound] = useState<HubRestore | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const run = async () => {
    setFound(null);
    setFailure(null);
    setStage("Finding hubs");
    try {
      setFound(await lookForHubBackups(core, props.network, setStage));
    } catch (e) {
      setFailure(failureOf(e));
    }
    setStage(null);
  };
  useEffect(() => {
    void run();
  }, []);
  return (
    <main class="page" data-testid="find-hub-backups">
      <TopBar title="Hub backups" />
      <Say text="Your hubs may keep a sealed copy of your notes, readable only with your recovery words. Looking for it brings back the notes and the hubs you had." />
      {stage ? <Waited stage={stage} /> : null}
      {found ? <Say text={hubRestoreSays(found, when)} /> : null}
      {found ? hubRestoreContractLines(found).map((line) => <Say key={line} text={line} />) : null}
      {failure ? <Problem title="Couldn't look for backups" failure={failure} /> : null}
      <Actions>
        {found && found.made_at !== null ? (
          <Button label="Continue" onClick={() => props.done(found.hubs > 0)} testid="find-hub-backups-done" />
        ) : (
          <Button label={stage ? "Skip" : "Continue"} onClick={() => props.done(false)} testid="find-hub-backups-skip" />
        )}
        {stage === null ? <Button label="Look for hub backups again" kind="quiet" onClick={run} testid="find-hub-backups-again" /> : null}
      </Actions>
    </main>
  );
}
