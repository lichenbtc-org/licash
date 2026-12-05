// Settings: the hubs trusted, where Bitcoin is read from and whether
// through Tor, and the 24 words, behind a warning.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { EraseWallet } from "./browser-controls";
import { failureOf } from "./core";
import { host } from "./format";
import { Button, Group, Line, Problem, TestOnly, TopBar } from "./parts";
import { AddHub } from "./setup";
import type { Failure, HostState, Hub } from "./types";

export function Settings(props: { back: () => void; state: HostState }) {
  const core = useCore();
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState(0);
  const hubs = useAnswer<Hub[]>("hubs", undefined, added);
  const [chain, setChain] = useState(props.state.chain ?? "");
  const [words, setWords] = useState<string | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);

  if (adding) {
    const done = () => {
      setAdding(false);
      setAdded((n) => n + 1);
    };
    return <AddHub onDone={done} back={done} />;
  }

  const change = async (args: Record<string, unknown>) => {
    setFailure(null);
    try {
      await core.call("settings", args);
    } catch (e) {
      setFailure(failureOf(e));
    }
  };

  return (
    <main data-testid="settings">
      <TopBar title="Settings" back={props.back} />
      <TestOnly network={props.state.network} />
      <Group title="Hubs">
        {(hubs ?? []).map((h) => (
          <Line key={h.url} label={host(h.url)} value={h.mailbox ? "Mailbox" : ""} testid="hub" />
        ))}
        <Button label="Add a hub" kind="quiet" onClick={() => setAdding(true)} testid="to-add-hub" />
      </Group>
      {core.caps.onchain ? (
        <Group title="Bitcoin">
          <label class="field">
            Read from (Esplora or node URL)
            <input value={chain} onInput={(e) => setChain(e.currentTarget.value)} placeholder="the network's default" data-testid="chain" />
          </label>
          <Button label="Save" kind="quiet" onClick={() => change({ chain: chain.trim() })} testid="save-chain" />
        </Group>
      ) : null}
      {core.caps.tor ? (
        <Group title="Privacy">
          <label class="toggle">
            <input type="checkbox" checked={props.state.tor} onChange={(e) => change({ tor: e.currentTarget.checked })} data-testid="tor" />
            Through Tor
          </label>
        </Group>
      ) : null}
      {core.caps.providers ? <Providers /> : null}
      {core.caps.lock ? (
        <Group title="This browser">
          <Button label="Lock" kind="quiet" onClick={async () => {
            setFailure(null);
            try {
              await core.call("lock");
            } catch (e) {
              setFailure(failureOf(e));
            }
          }} testid="lock" />
          <EraseWallet />
        </Group>
      ) : null}
      {failure ? <Problem title="Couldn't change it" failure={failure} /> : null}
      <Group title="Backup">
        {words ? (
          <ol class="words" data-testid="words">
            {words.split(/\s+/).map((word, i) => (
              <li key={i}>{word}</li>
            ))}
          </ol>
        ) : (
          <>
            <p class="hint">Anyone who sees the 24 words takes the coins onchain. Balances at hubs are not in them.</p>
            <Button label="Show the 24 words" kind="danger" onClick={async () => setWords(await core.call<string>("words"))} testid="show-words" />
          </>
        )}
      </Group>
    </main>
  );
}

export function providerURL(input: string): string | null {
  const text = input.trim();
  if (!/^https?:\/\/[^/]/i.test(text) || /[\s\\\x00-\x1f\x7f?#]/.test(text)) return null;
  try {
    const url = new URL(text);
    if (url.username || url.password) return null;
    const onion = url.hostname.endsWith(".onion") && url.hostname.length > ".onion".length;
    return url.protocol === "https:" || (url.protocol === "http:" && onion) ? url.href : null;
  } catch {
    return null;
  }
}

function Providers() {
  const core = useCore();
  const [providers, setProviders] = useState<string[] | null>(null);
  const [url, setURL] = useState("");
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const endpoint = providerURL(url);

  const load = async () => {
    try {
      setProviders(await core.call<string[]>("providers"));
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  useEffect(() => { void load(); }, [core]);

  const replace = async (list: string[]) => {
    if (saving) return;
    setSaving(true);
    setFailure(null);
    try {
      await core.call("settings", { providers: list });
    } catch (e) {
      setFailure(failureOf(e));
      setSaving(false);
      return;
    }
    // Refresh the effective list. Providers supplied by the site may reappear.
    setProviders(null);
    setURL("");
    await load();
    setSaving(false);
  };
  const duplicate = providers?.some((provider) => providerURL(provider) === endpoint);

  return (
    <Group title="Swap providers">
      {providers?.map((provider) => (
        <div class="line" key={provider}>
          <span class="label provider-address">{provider}</span>
          <Button label="Remove" kind="quiet" disabled={saving} onClick={() => replace(providers.filter((p) => p !== provider))} />
        </div>
      ))}
      <label class="field">
        Provider URL
        <input type="url" value={url} onInput={(e) => setURL(e.currentTarget.value)} placeholder="https://swap.example" />
      </label>
      {url.trim() && !endpoint ? <p class="hint">Use an HTTPS URL or an HTTP .onion URL, without credentials, a query, or a fragment.</p> : null}
      <Button label="Add provider" kind="quiet" disabled={!providers || !endpoint || duplicate || saving}
        onClick={() => providers && endpoint ? replace([...providers, endpoint]) : undefined} />
      {failure ? <Problem title="Couldn't update swap providers" failure={failure}>
        {!providers ? <Button label="Try again" kind="quiet" onClick={async () => {
          setFailure(null);
          await load();
        }} /> : null}
      </Problem> : null}
    </Group>
  );
}
