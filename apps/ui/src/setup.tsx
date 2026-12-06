// The first run, a page a step (apps/DESIGN.md, principle 11): made or
// restored, the 24 words written down, a hub added.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { host } from "./format";
import { EraseWallet, NotSaved, PasswordFields, validPassword } from "./browser-controls";
import { Icon } from "./icons";
import { RestoreFromFile } from "./settings-backup";
import { Actions, Button, Field, Group, Host, More, Problem, Segmented, TestOnly, Toggle, TopBar, Wordmark } from "./parts";
import type { Failure, FoundHub, Hub, HostState, Network } from "./types";

type Page = "welcome" | "restore" | "words" | "hub";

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
        {core.caps.lock ? <Group><div class="stack"><EraseWallet /></div></Group> : null}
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

const NETWORKS: { network: Network; label: string }[] = [
  { network: "mutinynet", label: "Mutinynet" },
  { network: "signet", label: "Signet" },
  { network: "regtest", label: "Regtest" },
];

function NetworkChoices({ network, select }: { network: Network; select: (network: Network) => void }) {
  return (
    <Segmented
      name="network"
      label="Network"
      options={NETWORKS.map((n) => ({ value: n.network, label: n.label, testid: `network-${n.network}` }))}
      chosen={network}
      choose={select}
    />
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
      setPage("words");
    } catch (e) {
      props.onDone();
      setFailure(failureOf(e));
    }
  };

  switch (page) {
    case "restore":
      return <Restore back={() => setPage("welcome")} making={making} onStarted={props.onStarted} onRestored={() => setPage("hub")} onFailed={props.onDone} />;
    case "words":
      return <Words onDone={() => setPage("hub")} />;
    case "hub":
      return <AddHub onDone={props.onDone} />;
  }
  return (
    <main class="page" data-testid="welcome">
      <header class="top home-top">
        <Wordmark />
      </header>
      <div class="hero">
        <div class="hero-mark" aria-hidden="true">
          <Icon name="vault" size={72} />
        </div>
        <h1 class="hero-title">Your vault protects your tokens</h1>
        <p class="hero-line">You choose how much it protects. Your hub holds the rest.</p>
      </div>
      <NetworkChoices network={network} select={setNetwork} />
      <TestOnly network={null} />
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
        <Button label="Restore a wallet" kind="quiet" onClick={() => {
          setPassword("");
          setRepeated("");
          setPage("restore");
        }} testid="to-restore" />
      </Actions>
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
  const count = words.trim().split(/\s+/).filter(Boolean).length;
  const restore = async () => {
    setFailure(null);
    if (!props.reset) props.onStarted();
    try {
      const from = birthday.trim() ? { birthday: Number(birthday.trim()) } : {};
      await core.call("restore", {
        ...(props.reset ? { network: props.reset.network ?? network } : props.making()),
        words: words.trim().toLowerCase(),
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
      <textarea rows={6} value={words} onInput={(e) => setWords(e.currentTarget.value)} placeholder="24 words" aria-label="24 words" spellcheck={false} autoComplete="off" data-testid="words-input" />
      {core.caps.onchain ? <More label="Advanced">
        <Field label={core.kind === "web" ? "Look for onchain coins from block" : "Look for coins from block"}>
          <input inputMode="numeric" value={birthday} onInput={(e) => setBirthday(e.currentTarget.value)} placeholder={core.kind === "web" ? "now" : "its first"} data-testid="restore-from" />
        </Field>
      </More> : null}
      {core.caps.lock ? <PasswordFields {...{ password, repeated, setPassword, setRepeated }} /> : null}
      {failure ? <Problem title="Couldn't restore" failure={failure} /> : null}
      <Actions>
        <Button label={props.reset ? "Set a new password" : "Restore"} onClick={restore}
          disabled={count !== 24 || (core.caps.lock && !validPassword(password, repeated))} testid="restore-button" />
        {core.caps.backupFiles && !props.reset ? <Button label="Restore from a backup file" kind="quiet" onClick={() => setFromFile(true)} testid="to-restore-file" /> : null}
      </Actions>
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

/** Add a hub by its address, or one found announced. */
export function AddHub(props: { onDone: () => void; back?: () => void }) {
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
  return (
    <main class="page" data-testid="add-hub">
      <TopBar title="Add a hub" back={props.back} />
      <p class="hint">A hub holds your balance. Add one you trust, by its address or from those announced.</p>
      {/* The field and its button on one row, its label inside, as Hubs' (Hubs.kt `AddHub`). */}
      <div class="inline-add">
        <Field label="Hub address">
          <input value={url} onInput={(e) => setUrl(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="hub-url" />
        </Field>
        <Button label="Add" kind="quiet" onClick={() => add(url)} disabled={!url.trim()} testid="add-hub-button" />
      </div>
      <Button label="Find hubs" kind="text" onClick={find} testid="find-hubs" />
      {failure ? <Problem title="Couldn't add the hub" failure={failure} /> : null}
      {found ? (
        <Group title="Announced">
          {found.length === 0 ? <p class="empty">None found</p> : null}
          {found.map((f) => (
            <div class="line" key={f.hub.url} title={host(f.hub.url)}>
              <span class="label">{f.name ?? <Host url={f.hub.url} />}</span>
              <Button label="Add" kind="quiet" small onClick={() => add(f.hub.url)} />
            </div>
          ))}
        </Group>
      ) : null}
      {added.length ? (
        <Group title="Added">
          {added.map((h) => (
            <div class="line" key={h.url} data-testid="hub-added" title={host(h.url)}>
              <span class="label">
                <Host url={h.url} />
              </span>
            </div>
          ))}
        </Group>
      ) : null}
      <Actions>
        <Button label={added.length ? "Done" : "Later"} kind={added.length ? "primary" : "quiet"} onClick={props.onDone} testid="hubs-done" />
      </Actions>
    </main>
  );
}
