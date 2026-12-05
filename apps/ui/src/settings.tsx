// Settings: a list of what can be set, each a sub-page of the same router
// (route `settings` + `sub`): the hubs trusted, where Bitcoin is read from
// and whether through Tor, the 24 words, behind a warning; on the web, the
// swap providers and this browser's lock. U2 adds the Android pages beside
// these: a page is a `sub` here and a case in `Settings`.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { EraseWallet } from "./browser-controls";
import { failureOf } from "./core";
import { host, shortHost } from "./format";
import { Button, Entry, Field, Group, Host, Problem, Toggle, TopBar } from "./parts";
import { useRouter } from "./router";
import { AddHub } from "./setup";
import type { Failure, HostState, Hub } from "./types";

const TITLES: Record<string, string> = {
  hubs: "Hubs",
  "hub-add": "Add a hub",
  backup: "Backup",
  network: "Network",
  providers: "Swap providers",
  browser: "This browser",
};

export function Settings(props: { state: HostState }) {
  const core = useCore();
  const router = useRouter();
  const sub = router.route.sub;
  const open = (to: string) => router.push({ page: "settings", sub: to });
  const back = () => router.pop();
  if (!sub) {
    return <SettingsList state={props.state} open={open} back={back} />;
  }
  if (sub === "hub-add") return <AddHub onDone={back} back={back} />;
  return (
    <main class="page" data-testid={`settings-${sub}`}>
      <TopBar title={TITLES[sub] ?? "Settings"} back={back} />
      {sub === "hubs" ? <Hubs open={open} /> : null}
      {sub === "backup" ? <Backup /> : null}
      {sub === "network" ? <Network state={props.state} /> : null}
      {sub === "providers" && core.caps.providers ? <Providers /> : null}
      {sub === "browser" && core.caps.lock ? <Browser /> : null}
    </main>
  );
}

function SettingsList(props: { state: HostState; open: (sub: string) => void; back: () => void }) {
  const core = useCore();
  const hubs = useAnswer<Hub[]>("hubs");
  return (
    <main class="page" data-testid="settings">
      <TopBar title="Settings" back={props.back} />
      <Group>
        <Entry title="Backup" icon="key" onClick={() => props.open("backup")} testid="to-backup" />
        <Entry title="Hubs" icon="bank" value={hubs ? `${hubs.length}` : ""} onClick={() => props.open("hubs")} testid="to-hubs" />
        {core.caps.providers ? <Entry title="Swap providers" icon="swap" onClick={() => props.open("providers")} testid="to-providers" /> : null}
      </Group>
      <Group>
        <Entry
          title="Network"
          sub={core.caps.onchain ? "Bitcoin and Tor" : "Tor"}
          icon="globe"
          value={core.caps.tor ? (props.state.tor ? "Tor on" : "Tor off") : undefined}
          onClick={() => props.open("network")}
          testid="to-network"
        />
      </Group>
      {core.caps.lock ? (
        <Group>
          <Entry title="This browser" sub="Lock, or erase the wallet" icon="lock" onClick={() => props.open("browser")} testid="to-browser" />
        </Group>
      ) : null}
    </main>
  );
}

function Hubs(props: { open: (sub: string) => void }) {
  const hubs = useAnswer<Hub[]>("hubs");
  return (
    <>
      <Group>
        {(hubs ?? []).map((h) => (
          <Entry key={h.url} title={shortHost(h.url)} tooltip={host(h.url)} sub={h.mailbox ? "Mailbox" : undefined} icon="bank" testid="hub" />
        ))}
        {hubs && !hubs.length ? <p class="empty">No hubs yet</p> : null}
      </Group>
      <Group title="Add a hub">
        <Entry title="Add a hub" icon="bank" onClick={() => props.open("hub-add")} testid="to-add-hub" />
      </Group>
    </>
  );
}

function Backup() {
  const core = useCore();
  const [words, setWords] = useState<string | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  return (
    <Group>
      {words ? (
        <ol class="words" data-testid="words">
          {words.split(/\s+/).map((word, i) => (
            <li key={i}>{word}</li>
          ))}
        </ol>
      ) : (
        <div class="stack">
          <p class="hint">Anyone who sees the 24 words takes the coins onchain. Balances at hubs are not in them.</p>
          {failure ? <Problem title="Couldn't show the words" failure={failure} /> : null}
          <Button
            label="Show the 24 words"
            kind="danger"
            onClick={async () => {
              try {
                setWords(await core.call<string>("words"));
              } catch (e) {
                setFailure(failureOf(e));
              }
            }}
            testid="show-words"
          />
        </div>
      )}
    </Group>
  );
}

function Network(props: { state: HostState }) {
  const core = useCore();
  const [chain, setChain] = useState(props.state.chain ?? "");
  const [failure, setFailure] = useState<Failure | null>(null);
  const change = async (args: Record<string, unknown>) => {
    setFailure(null);
    try {
      await core.call("settings", args);
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  return (
    <>
      {core.caps.tor ? (
        <Group>
          <Toggle
            title="Through Tor"
            icon="shield"
            on={props.state.tor}
            set={(on) => change({ tor: on })}
            means="Hubs, relays and Bitcoin are reached through Tor: slower, and no one sees where you connect from."
            testid="tor"
          />
        </Group>
      ) : null}
      {core.caps.onchain ? (
        <Group title="Bitcoin">
          <div class="stack">
            <Field label="Read from (Esplora or node URL)">
              <input value={chain} onInput={(e) => setChain(e.currentTarget.value)} placeholder="the network's default" data-testid="chain" />
            </Field>
            <Button label="Save" kind="quiet" onClick={() => change({ chain: chain.trim() })} testid="save-chain" />
          </div>
        </Group>
      ) : null}
      {failure ? <Problem title="Couldn't change it" failure={failure} /> : null}
    </>
  );
}

function Browser() {
  const core = useCore();
  const [failure, setFailure] = useState<Failure | null>(null);
  return (
    <>
      <Group>
        <div class="stack">
          <p class="hint">Locking asks for the password again. The wallet stays in this browser.</p>
          <Button
            label="Lock"
            kind="quiet"
            onClick={async () => {
              setFailure(null);
              try {
                await core.call("lock");
              } catch (e) {
                setFailure(failureOf(e));
              }
            }}
            testid="lock"
          />
        </div>
      </Group>
      {failure ? <Problem title="Couldn't lock" failure={failure} /> : null}
      <Group title="Erase">
        <div class="stack">
          <EraseWallet />
        </div>
      </Group>
    </>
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
    <>
      <Group>
        {providers?.map((provider) => (
          <div class="line" key={provider}>
            <span class="label">
              <Host url={provider} />
            </span>
            <Button label="Remove" kind="quiet" small disabled={saving} onClick={() => replace(providers.filter((p) => p !== provider))} />
          </div>
        ))}
        {providers && !providers.length ? <p class="empty">None yet</p> : null}
      </Group>
      <Group title="Add a provider">
        <div class="stack">
          <Field label="Provider URL">
            <input type="url" value={url} onInput={(e) => setURL(e.currentTarget.value)} placeholder="https://swap.example" />
          </Field>
          {url.trim() && !endpoint ? <p class="hint">Use an HTTPS URL or an HTTP .onion URL, without credentials, a query, or a fragment.</p> : null}
          <Button label="Add provider" kind="quiet" disabled={!providers || !endpoint || duplicate || saving}
            onClick={() => providers && endpoint ? replace([...providers, endpoint]) : undefined} />
        </div>
      </Group>
      {failure ? <Problem title="Couldn't update swap providers" failure={failure}>
        {!providers ? <Button label="Try again" kind="quiet" onClick={async () => {
          setFailure(null);
          await load();
        }} /> : null}
      </Problem> : null}
    </>
  );
}
