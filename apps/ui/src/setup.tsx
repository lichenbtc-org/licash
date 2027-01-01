// The first run, a page a step (apps/DESIGN.md, principle 11): made or
// restored, the recovery words written down, a hub added.

import { useEffect, useState } from "preact/hooks";
import { pokeAnswers, useCore, useHostState } from "./app";
import { addRecommended, noHubsOn, recommendedHubs } from "./first-hub-logic";
import { failureOf } from "./core";
import { host, shortHost } from "./format";
import { called, pageStore, writeHubName } from "./prefs";
import { EraseWallet, NotSaved, PasswordFields, validPassword } from "./browser-controls";
import { AutoBackupSheet, autoBackupState } from "./auto-backup";
import { BACKUP_FIRST, FOLDER_FIRST } from "./backup-says";
import { Cheer } from "./cheer";
import { FindHubBackups, useHubBackupsSwitch } from "./hub-backups";
import { NetworkChoices } from "./network-choices";
import { Restore } from "./restore";
import { Phrase } from "./settings-backup";
import { Actions, Button, Entry, Field, Group, Info, More, NetworkChip, Problem, Toggle, TopBar, Wordmark } from "./parts";
import { HUB_MEANS, aboutHub } from "./settings-hubs";
import { Tour } from "./tour";
import { UpgradeWallet } from "./upgrade";
import type { Failure, FoundHub, Hub, HostState, HubsFound, Network } from "./types";

type Page = "welcome" | "restore" | "find" | "backup" | "words" | "hub";

export function setupPage(state: Pick<HostState, "open" | "stored" | "upgrade">) {
  if (state.open) return "home";
  if (state.upgrade) return "partial";
  if (state.stored === "locked") return "unlock";
  if (state.stored === "partial") return "partial";
  return "welcome";
}

export function StoredWallet(props: { state: HostState; page: "unlock" | "partial" }) {
  const core = useCore();
  const [reset, setReset] = useState(false);
  const [password, setPassword] = useState("");
  const [failure, setFailure] = useState<Failure | null>(null);
  const restore = () => {
    setPassword("");
    setFailure(null);
    setReset(true);
  };
  const unlock = async () => {
    setFailure(null);
    try {
      await core.call("unlock", { password });
      setPassword("");
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  if (reset) {
    return <Restore back={() => setReset(false)} reset={{ network: props.state.network }} />;
  }
  if (props.page === "partial") {
    const upgrade = props.state.upgrade;
    return (
      <main class="page" data-testid="partial-wallet">
        <TopBar title={upgrade ? "Your wallet" : "Restore your wallet"} />
        {upgrade ? <UpgradeWallet summary={upgrade} /> : <Problem title="Couldn't open the wallet" failure={props.state.problem ?? "Part of the saved wallet is missing."} />}
        {upgrade && !core.caps.lock ? null : (
          <Actions>
            <Button label="Restore with your recovery words" kind={upgrade ? "quiet" : "primary"} onClick={restore} />
          </Actions>
        )}
        {core.caps.lock ? <EraseWallet /> : null}
      </main>
    );
  }
  return (
    <main class="page" data-testid="unlock">
      <TopBar title="Unlock your wallet" />
      <Field label="Password">
        <input type="password" autoComplete="current-password" value={password} onInput={(e) => setPassword(e.currentTarget.value)} data-testid="password" />
      </Field>
      {failure ? <Problem title="Couldn't unlock the wallet" failure={failure} /> : null}
      <Actions>
        <Button label="Unlock" onClick={unlock} disabled={!password} testid="unlock-button" />
        <Button label="Forgot the password? Restore with your recovery words" kind="quiet" onClick={restore} />
      </Actions>
    </main>
  );
}

export function Setup(props: { state: HostState; onStarted: () => void; onDone: () => void }) {
  const core = useCore();
  // A wallet open already (a first run left on its words or hub): there.
  const [page, setPage] = useState<Page>(props.state.open ? "hub" : "welcome");
  const [network, setNetwork] = useState<Network>("mutinynet");
  const [chain, setChain] = useState("");
  const [tor, setTor] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const recommendations = recommendedHubs(network);
  const [defaults, setDefaults] = useState<"none" | "connecting" | string[]>("none");
  const connected = Array.isArray(defaults) && !defaults.length;
  useEffect(() => {
    if (page === "hub" && connected) props.onDone();
  }, [page, connected]);

  const making = () => ({
    network,
    ...(core.caps.onchain && chain.trim() ? { chain: chain.trim() } : {}),
    ...(core.caps.tor ? { tor } : {}),
  });

  const create = async () => {
    setFailure(null);
    props.onStarted();
    try {
      await core.call("create", { ...making(), ...(core.caps.lock ? { password } : {}) });
      if (recommendations.length) {
        setDefaults("connecting");
        void addRecommended(core, recommendations).then(setDefaults);
      }
      setPassword("");
      setRepeated("");
      // Stored where it stays: Android's page (the words, the backup, or later); in a tab's memory, nothing survives it, so the words come first and are required.
      setPage(core.caps.persistent ? "backup" : "words");
    } catch (e) {
      props.onDone();
      setFailure(failureOf(e));
    }
  };

  switch (page) {
    case "restore":
      return <Restore back={() => setPage("welcome")} making={making} onStarted={props.onStarted} onRestored={(keysOnly) => setPage(keysOnly ? "find" : "hub")} onFailed={props.onDone} />;
    case "find":
      // A wallet of its words alone: the hubs asked for the backup they keep of it, and the hubs it had come back with it.
      return <FindHubBackups network={network} done={(found) => (found ? props.onDone() : setPage("hub"))} />;
    case "backup":
      return <BackupFirst next={() => setPage("hub")} />;
    case "words":
      return <WordsFirst onDone={() => setPage("hub")} />;
    case "hub":
      if (connected || defaults === "connecting") return <main class="page loading"><span role="status">Connecting to hubs…</span></main>;
      return <AddHub onDone={props.onDone} problem={defaults === "none" ? null : defaults.join(" ")} />;
  }
  return (
    <main class="page" data-testid="welcome">
      <Tour
        onboarding={{
          finale: (
            <>
      <NetworkChoices network={network} select={setNetwork} />
      {recommendations.length ? <p class="hint">Hubs for new wallets: {recommendations.map((h) => h.name).join(", ")}</p> : null}
      {!core.caps.persistent ? <NotSaved /> : null}
      {core.caps.onchain || core.caps.tor ? (
        <More label="Advanced">
          <div class="stack">
            {core.caps.onchain ? (
              <Field label="Bitcoin from (Esplora or node URL)">
                <input
                  value={chain}
                  onInput={(e) => setChain(e.currentTarget.value)}
                  placeholder={network === "mutinynet" ? "Mutinynet's own" : "esplora+https://host/api"}
                  data-testid="chain"
                />
              </Field>
            ) : null}
            {core.caps.tor ? <Toggle title="Through Tor" on={tor} set={setTor} testid="tor" /> : null}
          </div>
        </More>
      ) : null}
      {core.caps.lock ? <PasswordFields {...{ password, repeated, setPassword, setRepeated }} /> : null}
      {failure ? <Problem title="Couldn't make the wallet" failure={failure} /> : null}
      <Actions>
        <Button label="Create wallet" onClick={create} disabled={core.caps.lock && !validPassword(password, repeated)} testid="create" />
        {/* Two text buttons, as Android's: Use mainnet is there and not to be used, a wallet being made on a test network only. */}
        <div class="net-links">
          <Button label="Restore a wallet" kind="text" onClick={() => {
            setPassword("");
            setRepeated("");
            setPage("restore");
          }} testid="to-restore" />
          <Button label="Use mainnet" kind="text" disabled onClick={() => {}} testid="use-mainnet" />
        </div>
      </Actions>
            </>
          ),
        }}
      />
    </main>
  );
}

/**
 * A wallet made where it stays, backed up before anything is in it, as Android's
 * (Setup.kt `BackupFirst`): its words first, then the backup at its hubs, which
 * what they hold needs, already on, with its price; and a folder where there can
 * be one, for who wants it. Put off with Later, which says Continue once the
 * words were shown or a folder chosen.
 */
function BackupFirst(props: { next: () => void }) {
  const core = useCore();
  const state = useHostState();
  const [words, setWords] = useState(false);
  const [auto, setAuto] = useState(false);
  const [saved, setSaved] = useState(false);
  const folder = core.caps.backupFolder;
  const backup = state?.backup ?? null;
  const hubBackups = useHubBackupsSwitch();
  return (
    <main class="page backup-first" data-testid="backup-first">
      <header class="top home-top">
        <Wordmark />
        <NetworkChip network={state?.network ?? null} />
      </header>
      <div class="backup-first-body">
        <div class="wallet-made">
          <Cheer size={28} sparks={false} />
          <span>Wallet created</span>
        </div>
        <h1 data-testid="setup-backup">Back up your wallet</h1>
        <p class="say">{BACKUP_FIRST}</p>
        <Group>
          <Entry title="Recovery words" sub={saved ? "Shown" : "On paper"} icon="key" onClick={() => setWords(true)} testid="setup-words" />
        </Group>
        <Group>
          {hubBackups.view}
          {folder ? <Entry title="Backup folder" sub={backup ? autoBackupState(backup) : FOLDER_FIRST} onClick={() => setAuto(true)} testid="setup-auto" /> : null}
        </Group>
      </div>
      <Actions>
        <Button label={saved || backup !== null ? "Continue" : "Later"} kind={saved ? "primary" : "quiet"} onClick={props.next} testid="backup-later" />
      </Actions>
      {words ? (
        <Phrase
          close={(shown) => {
            setWords(false);
            if (shown) setSaved(true);
          }}
        />
      ) : null}
      {auto ? <AutoBackupSheet first close={() => setAuto(false)} /> : null}
    </main>
  );
}

/**
 * A wallet in a tab's memory, where nothing survives the tab: the words are
 * shown before anything else, and gone past only once shown. The backup at its
 * hubs is all that keeps what they hold.
 */
function WordsFirst(props: { onDone: () => void }) {
  const hubBackups = useHubBackupsSwitch();
  const [sheet, setSheet] = useState(false);
  const [shown, setShown] = useState(false);
  return (
    <main class="page" data-testid="words-first">
      <TopBar title="Your recovery words" />
      <p class="hint">Write them down, in order, and keep them offline. Anyone with them takes the coins onchain.</p>
      <Group>
        <Entry title="Recovery words" sub={shown ? "Shown" : "On paper"} icon="key" onClick={() => setSheet(true)} testid="setup-words" />
      </Group>
      <Group>{hubBackups.view}</Group>
      <Actions>
        <Button label="Continue" disabled={!shown} onClick={props.onDone} testid="words-continue" />
      </Actions>
      {sheet ? (
        <Phrase
          close={(seen) => {
            setSheet(false);
            if (seen) setShown(true);
          }}
        />
      ) : null}
    </main>
  );
}

/** Add a hub by its address, or one found announced. */
export function AddHub(props: { onDone: () => void; back?: () => void; problem?: string | null; title?: string }) {
  const core = useCore();
  const [url, setUrl] = useState("");
  const [added, setAdded] = useState<Hub[]>([]);
  const [found, setFound] = useState<FoundHub[] | null>(null);
  const [looking, setLooking] = useState(false);
  const [searchFailure, setSearchFailure] = useState<Failure | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const add = async (to: string, announced?: string | null) => {
    setFailure(null);
    try {
      const hub = await core.call<Hub>("add_hub", { url: to.trim() });
      writeHubName(pageStore(), hub.url, announced);
      pokeAnswers();
      setAdded((hubs) => [...hubs.filter((h) => h.url !== hub.url), hub]);
      setUrl("");
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  const find = async () => {
    setLooking(true);
    setSearchFailure(null);
    try {
      setFound((await core.call<HubsFound>("find_hubs", { relays: [] })).hubs);
    } catch (e) {
      setSearchFailure(failureOf(e));
    } finally {
      setLooking(false);
    }
  };
  // Those announced are looked for at once (Android's `FoundHubs(auto = true)`).
  useEffect(() => {
    void find();
  }, []);
  const network = useHostState()?.network ?? null;
  const shown = found?.filter((f) => !added.some((h) => h.url === f.hub.url));
  return (
    <main class="page" data-testid="add-hub">
      {props.back ? (
        <TopBar title={props.title ?? "Choose a hub"} back={props.back}>
          <Info title="Hubs" text={HUB_MEANS} />
        </TopBar>
      ) : (
        <>
          <header class="top home-top">
            <Wordmark />
            <NetworkChip network={network} />
          </header>
          <div class="first-hub-title add-title">
            <h1>Choose a hub</h1>
            <Info title="Hubs" text={HUB_MEANS} />
          </div>
        </>
      )}
      {props.problem ? <Problem title="Couldn't use that hub" failure={props.problem} /> : null}
      <Group>
        {shown?.map((f) => (
          <Entry key={f.hub.url} title={f.name ?? shortHost(f.hub.url)} tooltip={host(f.hub.url)} sub={aboutHub(f.hub)} onClick={() => add(f.hub.url, f.name)} testid="add-found" />
        ))}
        {shown && shown.length === 0 ? <Entry title={added.length ? "None more" : noHubsOn(network)} testid="none-found" /> : null}
        <div class="stack">
          <Button label={looking ? "Looking for hubs…" : found ? "Look again" : "Find hubs"} disabled={looking} kind="text" onClick={find} testid="find-hubs" />
        </div>
      </Group>
      {searchFailure ? <Problem title="Couldn't find hubs" failure={searchFailure} /> : null}
      {/* A first hub with none found to start with: said plainly, and the way left (Hubs.kt `noneFound`). */}
      {shown && shown.length === 0 && !added.length ? <p class="hint none-available" data-testid="none-available">Ask a hub's operator for its address and enter it below.</p> : null}
      <Group title="Or its address">
        {/* The field and its button on one row, its label inside, as Hubs' (Hubs.kt `AddHub`). */}
        <div class="inline-add">
          <Field label="Hub address">
            <input value={url} onInput={(e) => setUrl(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="hub-url" />
          </Field>
          <Button label="Connect" kind="quiet" onClick={() => add(url)} disabled={!url.trim()} testid="add-hub-button" />
        </div>
      </Group>
      {failure ? <Problem title="Couldn't add the hub" failure={failure} /> : null}
      {added.length ? (
        <Group title="Added">
          {added.map((h) => (
            <Entry key={h.url} title={called(h.url)} tooltip={host(h.url)} testid="hub-added" />
          ))}
        </Group>
      ) : null}
      <Actions>
        <Button label={added.length ? "Done" : "Later"} kind={added.length ? "primary" : "quiet"} onClick={props.onDone} testid="hubs-done" />
      </Actions>
    </main>
  );
}
