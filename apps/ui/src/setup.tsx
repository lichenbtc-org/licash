// The first run, a page a step (apps/DESIGN.md, principle 11): made or
// restored, the 24 words written down, a hub added.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { host } from "./format";
import { Button, Group, Problem, TestOnly, TopBar } from "./parts";
import type { Failure, FoundHub, Hub, HostState, Network } from "./types";

type Page = "welcome" | "restore" | "words" | "hub";

const NETWORKS: { network: Network; label: string }[] = [
  { network: "mutinynet", label: "Mutinynet" },
  { network: "signet", label: "Signet" },
  { network: "regtest", label: "Regtest" },
];

export function Setup(props: { state: HostState; onStarted: () => void; onDone: () => void }) {
  const core = useCore();
  // A wallet open already (a first run left on its words or hub): there.
  const [page, setPage] = useState<Page>(props.state.open ? "hub" : "welcome");
  const [network, setNetwork] = useState<Network>("mutinynet");
  const [chain, setChain] = useState("");
  const [tor, setTor] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);

  const making = () => ({
    network,
    ...(core.caps.onchain && chain.trim() ? { chain: chain.trim() } : {}),
    ...(core.caps.tor ? { tor } : {}),
  });

  const create = async () => {
    setFailure(null);
    props.onStarted();
    try {
      await core.call("create", making());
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
    <main class="setup" data-testid="welcome">
      <TopBar title="Licash" />
      <TestOnly network={null} />
      <Group title="Network">
        <div class="choices" role="radiogroup">
          {NETWORKS.map((n) => (
            <label key={n.network} class="choice">
              <input type="radio" name="network" checked={network === n.network} onChange={() => setNetwork(n.network)} data-testid={`network-${n.network}`} />
              {n.label}
            </label>
          ))}
        </div>
      </Group>
      {core.caps.onchain || core.caps.tor ? (
        <details class="more">
          <summary>Advanced</summary>
          {core.caps.onchain ? (
            <label class="field">
              Bitcoin from (Esplora or node URL)
              <input
                value={chain}
                onInput={(e) => setChain(e.currentTarget.value)}
                placeholder={network === "mutinynet" ? "Mutinynet's own" : "esplora+https://host/api"}
                data-testid="chain"
              />
            </label>
          ) : null}
          {core.caps.tor ? (
            <label class="toggle">
              <input type="checkbox" checked={tor} onChange={(e) => setTor(e.currentTarget.checked)} data-testid="tor" />
              Through Tor
            </label>
          ) : null}
        </details>
      ) : null}
      {failure ? <Problem title="Couldn't make the wallet" failure={failure} /> : null}
      <div class="buttons">
        <Button label="Create a wallet" onClick={create} testid="create" />
        <Button label="Restore with 24 words" kind="quiet" onClick={() => setPage("restore")} testid="to-restore" />
      </div>
    </main>
  );
}

function Restore(props: {
  back: () => void;
  making: () => Record<string, unknown>;
  onStarted: () => void;
  onRestored: () => void;
  onFailed: () => void;
}) {
  const core = useCore();
  const [words, setWords] = useState("");
  const [birthday, setBirthday] = useState("");
  const [failure, setFailure] = useState<Failure | null>(null);
  const count = words.trim().split(/\s+/).filter(Boolean).length;
  const restore = async () => {
    setFailure(null);
    props.onStarted();
    try {
      const from = birthday.trim() ? { birthday: Number(birthday.trim()) } : {};
      await core.call("restore", { ...props.making(), words: words.trim().toLowerCase(), ...from });
      props.onRestored();
    } catch (e) {
      props.onFailed();
      setFailure(failureOf(e));
    }
  };
  return (
    <main class="setup" data-testid="restore">
      <TopBar title="Restore" back={props.back} />
      <p class="hint">The 24 words bring back the wallet's coins onchain. Balances at hubs come back from a backup only.</p>
      <textarea rows={6} value={words} onInput={(e) => setWords(e.currentTarget.value)} placeholder="24 words" data-testid="words-input" />
      <details class="more">
        <summary>Advanced</summary>
        <label class="field">
          Look for coins from block
          <input inputMode="numeric" value={birthday} onInput={(e) => setBirthday(e.currentTarget.value)} placeholder="its first" />
        </label>
      </details>
      {failure ? <Problem title="Couldn't restore" failure={failure} /> : null}
      <div class="buttons">
        <Button label="Restore" onClick={restore} disabled={count !== 24} testid="restore-button" />
      </div>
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
    <main class="setup" data-testid="words">
      <TopBar title="Your 24 words" />
      <p class="hint">Write them down, in order, and keep them offline. Anyone with them takes the coins onchain.</p>
      {failure ? <Problem title="Couldn't show the words" failure={failure} /> : null}
      <ol class="words">
        {(words ?? []).map((word, i) => (
          <li key={i}>{word}</li>
        ))}
      </ol>
      <div class="buttons">
        <Button label="I wrote them down" onClick={props.onDone} disabled={!words} testid="wrote-them" />
      </div>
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
    <main class="setup" data-testid="add-hub">
      <TopBar title="Add a hub" back={props.back} />
      <p class="hint">A hub holds your balance. Add one you trust, by its address or from those announced.</p>
      <label class="field">
        Hub address
        <input value={url} onInput={(e) => setUrl(e.currentTarget.value)} placeholder="https://hub.example" data-testid="hub-url" />
      </label>
      <div class="buttons row">
        <Button label="Add" kind="quiet" onClick={() => add(url)} disabled={!url.trim()} testid="add-hub-button" />
        <Button label="Find hubs" kind="quiet" onClick={find} testid="find-hubs" />
      </div>
      {failure ? <Problem title="Couldn't add the hub" failure={failure} /> : null}
      {found ? (
        <Group title="Announced">
          {found.length === 0 ? <p class="hint">None found.</p> : null}
          {found.map((f) => (
            <div class="line" key={f.hub.url}>
              <span class="label">{f.name ?? host(f.hub.url)}</span>
              <Button label="Add" kind="quiet" onClick={() => add(f.hub.url)} />
            </div>
          ))}
        </Group>
      ) : null}
      {added.length ? (
        <Group title="Added">
          {added.map((h) => (
            <div class="line" key={h.url} data-testid="hub-added">
              {host(h.url)}
            </div>
          ))}
        </Group>
      ) : null}
      <div class="buttons">
        <Button label={added.length ? "Done" : "Later"} kind={added.length ? "primary" : "quiet"} onClick={props.onDone} testid="hubs-done" />
      </div>
    </main>
  );
}
