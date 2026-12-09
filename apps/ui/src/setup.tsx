// The first run, a page a step (apps/DESIGN.md, principle 11): made or
// restored, the 24 words written down, a hub added.

import { useEffect, useState } from "preact/hooks";
import { useCore, useHostState } from "./app";
import { HUB_SAYS, noRoomWhy, pick, recommendedHubs, type Known, type Room } from "./first-hub-logic";
import { failureOf } from "./core";
import { host, shortHost } from "./format";
import { EraseWallet, NotSaved, PasswordFields, validPassword } from "./browser-controls";
import { AutoBackupSheet, autoBackupState } from "./auto-backup";
import { BACKUP_BOTH, BACKUP_SYNC, birthdayHint, birthdayOk, parsePhrase } from "./backup-says";
import { Cheer } from "./cheer";
import { Phrase, RestoreFromFile } from "./settings-backup";
import { Actions, Button, Entry, Field, Group, Info, More, NetworkChip, Problem, Toggle, TopBar, Wordmark } from "./parts";
import { HUB_MEANS, aboutHub } from "./settings-hubs";
import { Tour } from "./tour";
import type { Failure, FoundHub, Hub, HostState, Network } from "./types";

type Page = "welcome" | "restore" | "backup" | "words" | "hub";

export function setupPage(state: Pick<HostState, "open" | "stored">) {
  if (state.open) return "home";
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
    return (
      <main class="page" data-testid="partial-wallet">
        <TopBar title="Restore your wallet" />
        <Problem title="Couldn't open the wallet" failure={props.state.problem ?? "Part of the saved wallet is missing."} />
        <Actions>
          <Button label="Restore with the 24 words" onClick={restore} />
        </Actions>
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
        <Button label="Forgot the password? Restore with the 24 words" kind="quiet" onClick={restore} />
      </Actions>
    </main>
  );
}

/** The test networks, in Android's order (Onboarding.kt `TEST_NETWORK_CHIPS`). Mainnet is no chip, and is not called Bitcoin here: a wallet is made on a test network only (the host and the web page both refuse mainnet), which "Use mainnet" says too. */
const NETWORKS: { network: Network; label: string }[] = [
  { network: "signet", label: "Signet" },
  { network: "mutinynet", label: "Mutinynet" },
  { network: "regtest", label: "Regtest" },
];

/** What a test network is, said beside them (Onboarding.kt `TEST_NETWORKS`). */
const TEST_NETWORKS = "Test networks use coins of no value: Mutinynet's are free from its faucet. A wallet keeps the network it is made on.";

/** The test networks as chips, as Android's, the one chosen filled. */
function NetworkChoices({ network, select }: { network: Network; select: (network: Network) => void }) {
  return (
    <>
      <div class="net-chips" role="radiogroup" aria-label="Network">
        {NETWORKS.map((n) => (
          <label key={n.network} class={`net-chip${n.network === network ? " on" : ""}`}>
            <input type="radio" name="network" checked={n.network === network} onChange={() => select(n.network)} data-testid={`network-${n.network}`} />
            <span>{n.label}</span>
          </label>
        ))}
      </div>
      <p class="net-says">{TEST_NETWORKS}</p>
    </>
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
      return <Restore back={() => setPage("welcome")} making={making} onStarted={props.onStarted} onRestored={() => setPage("hub")} onFailed={props.onDone} />;
    case "backup":
      return <BackupFirst next={() => setPage("hub")} />;
    case "words":
      return <Words onDone={() => setPage("hub")} />;
    case "hub":
      return <FirstHub onDone={props.onDone} />;
  }
  return (
    <main class="page" data-testid="welcome">
      <Tour
        onboarding={{
          finale: (
            <>
      <NetworkChoices network={network} select={setNetwork} />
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

function Restore(props: {
  back: () => void;
} & ({
  reset: { network: Network | null };
} | {
  reset?: never;
  making: () => Record<string, unknown>;
  onStarted: () => void;
  onRestored: () => void;
  onFailed: () => void;
})) {
  const core = useCore();
  const [words, setWords] = useState("");
  const [birthday, setBirthday] = useState("");
  const [network, setNetwork] = useState<Network>("mutinynet");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [failure, setFailure] = useState<Failure | null>(null);
  const [fromFile, setFromFile] = useState(false);
  // What was pasted may carry the `birthday BLOCK` line copying the words adds: not a word.
  const phrase = parsePhrase(words).words;
  const count = phrase.split(/\s+/).filter(Boolean).length;
  const badBirthday = birthday !== "" && !birthdayOk(birthday);
  const restore = async () => {
    setFailure(null);
    if (!props.reset) props.onStarted();
    try {
      const from = birthday.trim() ? { birthday: Number(birthday.trim()) } : {};
      await core.call("restore", {
        ...(props.reset ? { network: props.reset.network ?? network } : props.making()),
        words: phrase,
        ...from,
        ...(core.caps.lock ? { password } : {}),
      });
      if (!props.reset) props.onRestored();
    } catch (e) {
      if (!props.reset) props.onFailed();
      setFailure(failureOf(e));
    }
  };
  if (fromFile && !props.reset) {
    return <RestoreFromFile back={() => setFromFile(false)} making={props.making} onStarted={props.onStarted} onRestored={props.onRestored} onFailed={props.onFailed} />;
  }
  return (
    <main class="page" data-testid="restore">
      <TopBar title="Restore" back={props.back} />
      <p class="hint">{props.reset
        ? "Use this wallet's 24 words to set a new password."
        : core.kind === "web"
          ? "The 24 words bring back the wallet's keys. Onchain coins received before come back only if you name a block to look from; with none, it looks from now. Balances at hubs come back from a backup only."
          : "The 24 words bring back the wallet's coins onchain. Balances at hubs come back from a backup only."}</p>
      {props.reset && !props.reset.network ? <NetworkChoices network={network} select={setNetwork} /> : null}
      <textarea rows={6} value={words} onInput={(e) => {
        const pasted = parsePhrase(e.currentTarget.value);
        if (pasted.birthday === null) return setWords(e.currentTarget.value);
        setBirthday(pasted.birthday);
        setWords(pasted.words);
      }} placeholder="24 words" aria-label="24 words" spellcheck={false} autoComplete="off" data-testid="words-input" />
      {core.caps.onchain ? <More label="Advanced">
        <Field label="Wallet birthday (optional)" hint={birthdayHint(core.kind, badBirthday)} error={badBirthday}>
          <input inputMode="numeric" value={birthday} onInput={(e) => setBirthday(e.currentTarget.value.replace(/\D/g, ""))} placeholder={core.kind === "web" ? "now" : "its first"} aria-invalid={badBirthday} data-testid="restore-from" />
        </Field>
      </More> : null}
      {core.caps.lock ? <PasswordFields {...{ password, repeated, setPassword, setRepeated }} /> : null}
      {failure ? <Problem title="Couldn't restore" failure={failure} /> : null}
      <Actions>
        <Button label={props.reset ? "Set a new password" : "Restore"} onClick={restore}
          disabled={count !== 24 || badBirthday || (core.caps.lock && !validPassword(password, repeated))} testid="restore-button" />
        {core.caps.backupFiles && !props.reset ? <Button label="Restore from a backup file" kind="quiet" onClick={() => setFromFile(true)} testid="to-restore-file" /> : null}
      </Actions>
    </main>
  );
}

/**
 * A wallet made where it stays, backed up before anything is in it, as Android's
 * (Setup.kt `BackupFirst`): its words, and the automatic backup where there is
 * one, which what hubs hold needs. Put off with Later, which says Continue once
 * either is done.
 */
function BackupFirst(props: { next: () => void }) {
  const core = useCore();
  const state = useHostState();
  const [words, setWords] = useState(false);
  const [auto, setAuto] = useState(false);
  const [saved, setSaved] = useState(false);
  const folder = core.caps.backupFolder;
  const backup = state?.backup ?? null;
  const done = saved && (backup !== null || !folder);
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
        <p class="say">{BACKUP_SYNC(folder, core.kind === "web" ? "device" : "computer")}</p>
        <p class="say">{BACKUP_BOTH(folder)}</p>
        <Group>
          <Entry title="Recovery words" sub={saved ? "Shown" : "24 words, on paper"} icon="key" onClick={() => setWords(true)} testid="setup-words" />
          {folder ? <Entry title="Automatic backup" sub={autoBackupState(backup)} icon="shield" onClick={() => setAuto(true)} testid="setup-auto" /> : null}
        </Group>
      </div>
      <Actions>
        <Button label={saved || backup !== null ? "Continue" : "Later"} kind={done ? "primary" : "quiet"} onClick={props.next} testid="backup-later" />
      </Actions>
      {words ? (
        <Phrase
          close={() => {
            setWords(false);
            setSaved(true);
          }}
        />
      ) : null}
      {auto ? <AutoBackupSheet first close={() => setAuto(false)} /> : null}
    </main>
  );
}

function Words(props: { onDone: () => void }) {
  const core = useCore();
  const [words, setWords] = useState<string[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    core.call<string>("words").then(
      (phrase) => setWords(phrase.split(/\s+/)),
      (e) => setFailure(failureOf(e)),
    );
  }, [core]);
  return (
    <main class="page" data-testid="words">
      <TopBar title="Your 24 words" />
      <p class="hint">Write them down, in order, and keep them offline. Anyone with them takes the coins onchain.</p>
      {failure ? <Problem title="Couldn't show the words" failure={failure} /> : null}
      <Group>
        <ol class="words" data-testid="words-list">
          {(words ?? []).map((word, i) => (
            <li key={i}>{word}</li>
          ))}
        </ol>
      </Group>
      <Actions>
        <Button label="I wrote them down" onClick={props.onDone} disabled={!words} testid="wrote-them" />
      </Actions>
    </main>
  );
}

/**
 * Choosing a first hub, as Android's (Hubs.kt `FirstHub`): where the app
 * recommends one for the network, a card each with its name and one button to
 * use it, and Choose another for those announced or one by its address; each
 * recommended is asked what it says of itself first, so a deposit is not sent
 * to one with no room.
 */
function FirstHub(props: { onDone: () => void }) {
  const core = useCore();
  const network = useHostState()?.network ?? null;
  const recommended = recommendedHubs(network);
  const [others, setOthers] = useState(false);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Those that said they have no room, by URL: why.
  const [full, setFull] = useState<Record<string, string>>({});
  const ask = async (known: Known): Promise<string | null> => {
    let why: string | null = null;
    try {
      const says = await core.call<Hub>("hub_says", { url: known.url });
      const room = says.contracts && core.caps.vaults ? await core.call<Room>("contract_room", { terms: says.contracts }).catch(() => null) : null;
      why = core.caps.vaults ? noRoomWhy(!!says.contracts, room) : null;
    } catch {
      // It did not say: no word against it.
    }
    setFull((all) => {
      const { [known.url]: _gone, ...rest } = all;
      return why === null ? rest : { ...rest, [known.url]: why };
    });
    return why;
  };
  const key = recommended.map((k) => k.url).join();
  useEffect(() => {
    for (const known of recommended) void ask(known);
  }, [key]);
  // Start at `from`, then the next recommended with room: the first that answers. `anyway`, though it has none.
  const use = async (from: Known, anyway = false) => {
    setAdding(true);
    setError(null);
    let last: unknown = null;
    for (const known of [from, ...recommended.filter((k) => k !== from)]) {
      // Asked now, not as it said a while ago.
      if (!(anyway && known === from) && (await ask(known)) !== null) continue;
      try {
        await core.call("add_hub", { url: known.url });
        setAdding(false);
        return props.onDone();
      } catch (e) {
        last = e;
      }
    }
    // Not reached: the others to choose from instead. Else all are full, and say so.
    if (last) {
      setError(`${from.name} did not answer: ${failureOf(last).message}`);
      setOthers(true);
    }
    setAdding(false);
  };
  // The network is not told yet (the wallet was made a moment ago): which hubs are recommended is not known, and the manual page is not to flash before the card.
  if (network === null) {
    return (
      <main class="page first-hub" data-testid="first-hub-wait">
        <header class="top home-top">
          <Wordmark />
        </header>
      </main>
    );
  }
  if (!recommended.length || others) {
    return <AddHub onDone={props.onDone} back={recommended.length && !adding ? () => setOthers(false) : undefined} problem={error} />;
  }
  const picked = pick(recommended, full);
  return (
    <main class="page first-hub" data-testid="first-hub">
      <header class="top home-top">
        <Wordmark />
        <NetworkChip network={network} />
      </header>
      <div class="first-hub-body">
        <div class="first-hub-title">
          <h1 data-testid="choose-hub">Choose a hub</h1>
          <Info title="Hubs" text={HUB_MEANS} />
        </div>
        {recommended.map((known) => {
          const why = full[known.url];
          return (
            <section key={known.url} class={why ? "hub-card faint" : "hub-card"}>
              {known === picked ? <p class="hub-card-label">Recommended</p> : null}
              <h2 data-testid={known === picked ? "recommended-hub" : "other-hub"}>{known.name}</h2>
              <p class="hub-card-says" data-testid={why ? "hub-full" : "hub-says"}>
                {why ?? HUB_SAYS}
              </p>
              {known === picked ? (
                <Button label={adding ? "Connecting…" : "Use this hub"} disabled={adding} onClick={() => use(known)} testid="use-recommended" />
              ) : (
                <Button label={why ? "Use it anyway" : "Use this one"} kind="text" disabled={adding} onClick={() => use(known, !!why)} testid={why ? "use-anyway" : "use-other"} />
              )}
            </section>
          );
        })}
        <Button label="Choose another" kind="text" disabled={adding} onClick={() => setOthers(true)} testid="choose-another" />
      </div>
    </main>
  );
}

/** Add a hub by its address, or one found announced. */
export function AddHub(props: { onDone: () => void; back?: () => void; problem?: string | null; title?: string }) {
  const core = useCore();
  const [url, setUrl] = useState("");
  const [added, setAdded] = useState<Hub[]>([]);
  const [found, setFound] = useState<FoundHub[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const add = async (to: string) => {
    setFailure(null);
    try {
      const hub = await core.call<Hub>("add_hub", { url: to.trim() });
      setAdded((hubs) => [...hubs.filter((h) => h.url !== hub.url), hub]);
      setUrl("");
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  const find = async () => {
    setFailure(null);
    try {
      setFound(await core.call<FoundHub[]>("discover_hubs"));
    } catch (e) {
      setFailure(failureOf(e));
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
          <Entry key={f.hub.url} title={f.name ?? shortHost(f.hub.url)} tooltip={host(f.hub.url)} sub={aboutHub(f.hub)} onClick={() => add(f.hub.url)} testid="add-found" />
        ))}
        {shown && shown.length === 0 ? <Entry title={added.length ? "None more" : "No hubs available"} testid="none-found" /> : null}
        <div class="stack">
          <Button label={found ? "Look again" : "Find hubs"} kind="text" onClick={find} testid="find-hubs" />
        </div>
      </Group>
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
            <Entry key={h.url} title={shortHost(h.url)} tooltip={host(h.url)} testid="hub-added" />
          ))}
        </Group>
      ) : null}
      <Actions>
        <Button label={added.length ? "Done" : "Later"} kind={added.length ? "primary" : "quiet"} onClick={props.onDone} testid="hubs-done" />
      </Actions>
    </main>
  );
}
