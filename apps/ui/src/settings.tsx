// Settings, after Android's: a list of what can be set, each a sub-page of
// the same router (route `settings` + `sub`). What is on or off switches
// in the list or its page; what holds more opens a page of its own. The
// pages of hubs, backups, connected apps and cold storage are in their own
// files; a core shows only the pages it can serve (its capabilities).

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore, useHostState } from "./app";
import { EraseWallet } from "./browser-controls";
import { failureOf } from "./core";
import { sat, shortHost } from "./format";
import { Button, Entry, Field, Group, Host, Info, Line, Problem, Say, Sheet, Step, Toggle, TopBar } from "./parts";
import { BackgroundRows, useBackground } from "./background";
import { useNotify } from "./notify";
import { ExplorerChoice } from "./explorer";
import { LinkHandler } from "./link-handler";
import { RecoverySafety } from "./recovery-safety";
import { StorageBanner } from "./storage-banner";
import { useAdvanced } from "./prefs";
import { useRouter } from "./router";
import { BridgePage, Bridges, Cold, RecoveryDevice } from "./settings-apps";
import { Backup } from "./settings-backup";
import { DeleteWallet, DeviceRows, ResetTor, ShowLog } from "./settings-device";
import { HubPage, Hubs } from "./settings-hubs";
import { Tour } from "./tour";
import type { ColdStorage, Failure, HostState, Hub, TorStatus } from "./types";

declare const __VERSION__: string;
declare const __COMMIT__: string;
/** The version and commit this view was built from (`dev` when run unbuilt). */
export const VERSION = typeof __VERSION__ === "string" ? `${__VERSION__} (${typeof __COMMIT__ === "string" ? __COMMIT__ : "dev"})` : "dev";

const TITLES: Record<string, string> = {
  hubs: "Hubs",
  backup: "Backup",
  bridges: "Connected apps",
  recovery: "Recovery device",
  cold: "Cold storage",
  network: "Network",
  bitcoin: "Bitcoin",
  tor: "Tor",
  about: "About",
  advanced: "Advanced",
  tour: "How Licash works",
  providers: "Swap providers",
  browser: "This browser",
};

const TOR_MEANS = "Reaches hubs, relays and Bitcoin through Tor, each apart: slower, and hides where you are from them.";
const ADVANCED_MEANS = "Shows how payments are made, the notes held, providers to choose from, the Bitcoin light client's settings and the log.";

/** The title of a sub-page: a hub or a bridge by its short host. */
export function titleOf(sub: string): string {
  if (sub.startsWith("hub:") || sub.startsWith("bridge:")) return shortHost(decodeURIComponent(sub.slice(sub.indexOf(":") + 1)));
  return TITLES[sub] ?? "Settings";
}

/** How far the wallet follows Bitcoin, in a word and (advanced) the block it is at (Android's `status`). */
/** Whether the wallet reads Bitcoin yet: the web wallet does only once asked (a Bitcoin code, a restore naming a block, a reset), and then says so as a connection. */
export const readsBitcoin = (kind: string, state: Pick<HostState, "connections">): boolean =>
  kind !== "web" || state.connections.some((c) => c.kind === "bitcoin");

/** `used` is false for the web wallet before anything asked it to look at Bitcoin: nothing connects until then. */
/** What the Bitcoin connection says when it is not up: a source down, or vaults not watched ("Vaults aren't watched: no chain source"), as the core words it. */
export function bitcoinTrouble(state: Pick<HostState, "connections">): string | null {
  const row = state.connections.find((c) => c.kind === "bitcoin" && c.state !== "ok");
  return row?.detail.trim() ? row.detail : null;
}

export function bitcoinStatus(state: Pick<HostState, "scan">, advanced: boolean, used = true): { word: string; detail?: string } {
  const scan = state.scan;
  if (!scan) return { word: used ? "Connecting" : "Not used yet" };
  if (scan.next <= scan.height) return { word: "Checking", detail: advanced ? `Block ${scan.next} of ${scan.height}` : undefined };
  return { word: "Up to date", detail: advanced ? `Block ${scan.height}` : undefined };
}

/** What a Tor client says of itself, in a word: the Network row's value. */
export function torWord(tor: TorStatus | null): string {
  if (!tor) return "Starting";
  if (tor.ready) return "Connected";
  return tor.blocked ? "Stuck" : `${tor.percent}%`;
}

export function Settings(props: { state: HostState }) {
  const core = useCore();
  const router = useRouter();
  const sub = router.route.sub;
  const open = (to: string) => router.push({ page: "settings", sub: to });
  const back = () => router.pop();
  if (!sub) {
    return <SettingsList state={props.state} open={open} back={back} />;
  }
  if (sub === "tour") {
    return (
      <main class="page" data-testid="settings-tour">
        <TopBar title={titleOf(sub)} back={back} />
        <Tour done={back} />
      </main>
    );
  }
  const can: Record<string, boolean> = {
    bridges: core.caps.bridges,
    recovery: core.caps.recoveryDevice,
    cold: core.caps.cold,
    tor: core.caps.tor,
    bitcoin: core.caps.onchain,
    advanced: core.caps.advanced,
    providers: core.caps.providers,
    browser: core.caps.lock,
  };
  const name = sub.split(":")[0]!;
  return (
    <main class="page" data-testid={`settings-${name}`}>
      <TopBar title={titleOf(sub)} back={back} />
      {name in can && !can[name] ? <p class="empty">Not available here</p> : null}
      {sub === "hubs" ? <Hubs open={open} /> : null}
      {name === "hub" ? <HubPage url={decodeURIComponent(sub.slice(4))} /> : null}
      {sub === "backup" ? <Backup /> : null}
      {sub === "bridges" && can.bridges ? <Bridges open={open} /> : null}
      {name === "bridge" && can.bridges ? <BridgePage url={decodeURIComponent(sub.slice(7))} gone={back} /> : null}
      {sub === "recovery" && can.recovery ? <RecoveryDevice /> : null}
      {sub === "cold" && can.cold ? <Cold /> : null}
      {sub === "network" ? <Network state={props.state} open={open} /> : null}
      {sub === "bitcoin" && can.bitcoin ? <Bitcoin state={props.state} /> : null}
      {sub === "tor" && can.tor ? <TorPage state={props.state} /> : null}
      {sub === "about" ? <About state={props.state} /> : null}
      {sub === "advanced" && can.advanced ? <Advanced /> : null}
      {sub === "providers" && core.caps.providers ? <Providers /> : null}
      {sub === "browser" && core.caps.lock ? <Browser /> : null}
    </main>
  );
}

function SettingsList(props: { state: HostState; open: (sub: string) => void; back: () => void }) {
  const core = useCore();
  const router = useRouter();
  const [advanced, setAdvanced] = useAdvanced();
  const notify = useNotify();
  const background = useBackground();
  const hubs = useAnswer<Hub[]>("hubs");
  const network = core.caps.tor || core.caps.onchain;
  return (
    <main class="page" data-testid="settings">
      <TopBar title="Settings" back={props.back} />
      <StorageBanner />
      <Group>
        <Entry title="Backup" icon="key" onClick={() => props.open("backup")} testid="to-backup" />
        <Entry title="Hubs" icon="bank" value={hubs ? `${hubs.length}` : ""} onClick={() => props.open("hubs")} testid="to-hubs" />
        {core.caps.bridges ? <Entry title="Connected apps" sub="Nostr Wallet Connect, through a bridge" icon="code" onClick={() => props.open("bridges")} testid="to-bridges" /> : null}
        {core.caps.recoveryDevice ? <Entry title="Recovery device" sub="Another wallet's vault protects this wallet's notes" icon="shield" onClick={() => props.open("recovery")} testid="to-recovery" /> : null}
        {core.caps.cold ? <ColdEntry open={props.open} advanced={advanced} /> : null}
        {/* What Android has not, after what it has (its contacts are listed on Send): in the order of its rows. */}
        {core.caps.contacts ? <Entry title="Contacts" sub="The people you pay, by name" icon="person" onClick={() => router.push({ page: "contacts" })} testid="to-contacts" /> : null}
        {core.caps.providers ? <Entry title="Swap providers" icon="swap" onClick={() => props.open("providers")} testid="to-providers" /> : null}
      </Group>
      <Group>
        <Entry title="How Licash works" sub="The tour" icon="vault" onClick={() => props.open("tour")} testid="to-tour" />
        <Entry title="About" icon="info" onClick={() => props.open("about")} testid="to-about" />
      </Group>
      {props.state.problem ? <Problem title="Something is wrong" failure={props.state.problem} /> : null}
      {network ? (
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
      ) : null}
      <LinkHandler />
      {core.caps.lock ? (
        <Group>
          <Entry title="This browser" sub="Lock, or erase the wallet" icon="lock" onClick={() => props.open("browser")} testid="to-browser" />
        </Group>
      ) : null}
      {/* The desktop app's own: Android keeps a service, with no switch. */}
      {background ? <BackgroundRows status={background} /> : null}
      {core.caps.advanced || notify ? (
        <Group>
          {/* Android has no such switch (its system's notification settings say it); beside the one switch it has. */}
          {notify ? (
            <Toggle
              title="Notify about payments"
              sub="Money received while the window is out of sight"
              icon="bolt"
              on={notify[0]}
              set={(on) => void notify[1](on)}
              means="Shows a notification with the amount, nothing more, when money arrives while this window is in the background."
              testid="notify"
            />
          ) : null}
          {core.caps.advanced ? <Toggle title="Advanced mode" icon="code" on={advanced} set={setAdvanced} means={ADVANCED_MEANS} testid="advanced-mode" /> : null}
          {core.caps.advanced && advanced ? <Entry title="Advanced" icon="build" onClick={() => props.open("advanced")} testid="to-advanced" /> : null}
        </Group>
      ) : null}
    </main>
  );
}

/** Cold storage, an advanced feature: shown in advanced mode, or once set up. */
function ColdEntry(props: { open: (sub: string) => void; advanced: boolean }) {
  const core = useCore();
  const [cold, setCold] = useState<ColdStorage | null>(null);
  useEffect(() => {
    core.call<ColdStorage | null>("cold").then(setCold, () => setCold(null));
  }, [core]);
  if (!props.advanced && !cold) return null;
  return (
    <Entry
      title="Cold storage"
      value={cold ? sat(cold.balance) : "Off"}
      sub={cold ? `Withdraws past ${sat(cold.threshold)}` : undefined}
      icon="lock"
      onClick={() => props.open("cold")}
      testid="to-cold"
    />
  );
}

function Network(props: { state: HostState; open: (sub: string) => void }) {
  const core = useCore();
  const [advanced] = useAdvanced();
  const tor = useTorStatus(props.state.tor);
  const { failure, run } = useAction();
  const bitcoin = bitcoinStatus(props.state, advanced, readsBitcoin(core.kind, props.state));
  const trouble = bitcoinTrouble(props.state);
  return (
    <>
      <Group>
        {core.caps.onchain ? <Entry title="Bitcoin" value={bitcoin.word} sub={trouble ?? bitcoin.detail} wrap icon="bitcoin" onClick={() => props.open("bitcoin")} testid="to-bitcoin" /> : null}
        {core.caps.tor ? (
          <Toggle title="Tor" sub="Hides where you are, slower" icon="lock" on={props.state.tor} set={(on) => run(() => core.call("settings", { tor: on }))} means={TOR_MEANS} testid="tor" />
        ) : null}
        {core.caps.tor && props.state.tor ? <Entry title="Tor status" value={torWord(tor)} onClick={() => props.open("tor")} testid="to-tor" /> : null}
      </Group>
      {failure ? <Problem title="Couldn't change it" failure={failure} /> : null}
    </>
  );
}

/** Tor's status, asked again every two seconds while Tor is on. */
export function useTorStatus(on: boolean): TorStatus | null {
  const core = useCore();
  const [status, setStatus] = useState<TorStatus | null>(null);
  useEffect(() => {
    if (!on) return setStatus(null);
    let live = true;
    const ask = () => core.call<TorStatus | null>("tor_status").then((s) => live && setStatus(s), () => {});
    void ask();
    const timer = setInterval(ask, 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [core, on]);
  return status;
}

/** How the wallet catches up with Bitcoin, step by step, and the block its payments are looked for from. */
function Bitcoin(props: { state: HostState }) {
  const core = useCore();
  const [advanced] = useAdvanced();
  const birthday = useAnswer<number | null>("birthday", undefined, props.state.scan?.from);
  const [chain, setChain] = useState(props.state.chain ?? "");
  const [asking, setAsking] = useState(false);
  const change = useAction();
  const scan = props.state.scan;
  const used = readsBitcoin(core.kind, props.state);
  const status = bitcoinStatus(props.state, advanced, used);
  const checking = status.word === "Checking";
  return (
    <>
      {!used ? (
        <Group>
          <div class="stack">
            <p class="hint" data-testid="bitcoin-unused">Nothing here looks at Bitcoin until you ask for a Bitcoin address in Receive, or reset the chain state below. Then it looks from the current block on.</p>
          </div>
        </Group>
      ) : (
      <Group>
        <div class="steps">
          <Step mark={scan ? "done" : "now"} title="Connecting" detail={scan ? undefined : "Reaching the Bitcoin source"} />
          <Step mark={!scan ? "next" : checking ? "now" : "done"} title="Checking blocks" detail={scan && checking ? `Block ${scan.next} of ${scan.height}` : undefined} />
          <Step mark={scan && !checking ? "done" : "next"} title="Up to date" last />
        </div>
      </Group>
      )}
      {bitcoinTrouble(props.state) ? <p class="hint error wrap" data-testid="bitcoin-trouble">{bitcoinTrouble(props.state)}</p> : null}
      {props.state.problem ? <Problem title="Something is wrong" failure={props.state.problem} /> : null}
      <Group>
        <Line label="Network" value={props.state.network ?? "None"} />
        {props.state.chain ? <Line label="Read from" value={<Host url={props.state.chain.replace(/^esplora\+/, "")} />} /> : null}
        <Line label="Wallet birthday" value={birthday ? `Block ${birthday.toLocaleString("en-US")}` : "Not known yet"} testid="birthday" />
        {scan ? <Line label="Payments looked for up to" value={`Block ${Math.max(0, scan.next - 1).toLocaleString("en-US")}`} /> : null}
      </Group>
      {advanced || core.kind === "web" ? (
        <>
          <Group title="Bitcoin source">
            <div class="stack">
              <Field label={core.kind === "web" ? "Read from (Esplora URL)" : "Read from (Esplora or node URL)"}>
                <input value={chain} onInput={(e) => setChain(e.currentTarget.value)} placeholder="the network's default" data-testid="chain" />
              </Field>
              <Button label="Save" kind="quiet" onClick={() => change.run(() => core.call("settings", { chain: chain.trim() }))} testid="save-chain" />
            </div>
          </Group>
          {core.kind === "web" || core.kind === "desktop" ? <BlockServer /> : null}
          {core.caps.advanced || core.kind === "web" ? (
            <Group>
              <Entry title="Reset chain state" onClick={() => setAsking(true)} testid="reset-chain" />
            </Group>
          ) : null}
        </>
      ) : null}
      {change.failure ? <Problem title="Couldn't change it" failure={change.failure} /> : null}
      {asking ? <ResetChain close={() => setAsking(false)} /> : null}
    </>
  );
}

/** Where compact block filters are read from, as Android's "Block server" (the web page and the desktop app): "default", a URL, or empty for none. */
function BlockServer() {
  const core = useCore();
  const kept = useAnswer<{ cdn: string }>("settings");
  const [typed, setTyped] = useState<string | null>(null);
  const change = useAction();
  const cdn = typed ?? kept?.cdn ?? "default";
  return (
    <>
      <Group title="Block server">
        <div class="stack">
          <Field label="Filters from (block-dn URL)">
            <input value={cdn} onInput={(e) => setTyped(e.currentTarget.value)} placeholder="default, a URL, or empty for none" data-testid="cdn" />
          </Field>
          <Button label="Save" kind="quiet" onClick={() => change.run(() => core.call("settings", { cdn: cdn.trim() }))} testid="save-cdn" />
        </div>
      </Group>
      {change.failure ? <Problem title="Couldn't change it" failure={change.failure} /> : null}
    </>
  );
}

function ResetChain(props: { close: () => void }) {
  const core = useCore();
  const { failure, run } = useAction();
  // The web page looks from the wallet's first block unless told another: its words may have been paid onchain before.
  const [from, setFrom] = useState("");
  const web = core.kind === "web";
  return (
    <Sheet title="Reset chain state?" close={props.close}>
      <Say text={web
        ? "Looks for your payments again from the block you name, or from where this wallet first looked (the current block, if it never did). Nothing you hold is lost; it can take a while."
        : "Downloads Bitcoin's blocks again and looks for your payments from the start. Nothing you hold is lost; it can take a while."} />
      {web ? (
        <Field label="Look from block"><input inputMode="numeric" value={from} onInput={(e) => setFrom(e.currentTarget.value)} placeholder="where it first looked" data-testid="reset-from" /></Field>
      ) : null}
      {failure ? <Problem title="Couldn't reset" failure={failure} /> : null}
      <Button
        label="Reset"
        onClick={async () => {
          const args = web && from.trim() ? { from: Number(from.trim()) } : {};
          if ((await run(() => core.call("rescan_chain", args))) !== undefined) props.close();
        }}
        testid="reset"
      />
      <Button label="Cancel" kind="quiet" onClick={props.close} />
    </Sheet>
  );
}

/** How Tor stands: how far it is in connecting, what it is doing, and why it seems stuck. */
function TorPage(props: { state: HostState }) {
  const core = useCore();
  const tor = useTorStatus(props.state.tor);
  return (
    <>
      <Group>
        {!props.state.tor ? <Line label="Status" value="Off" /> : null}
        {props.state.tor ? (
          <>
            <Line label="Status" value={tor?.ready ? "Connected" : "Connecting"} testid="tor-state" />
            <Line label="Progress" value={tor ? `${tor.percent}%` : "…"} testid="tor-percent" />
            {tor && !tor.ready ? <progress class="bar" max={100} value={tor.percent} /> : null}
            {tor ? (
              <div class="stack">
                <p class="hint" data-testid="tor-summary">{tor.summary}</p>
                {tor.blocked ? <Problem title="Stuck" failure={tor.blocked} /> : null}
              </div>
            ) : null}
          </>
        ) : null}
      </Group>
      {core.kind === "desktop" && props.state.tor ? <ResetTor /> : null}
    </>
  );
}

/** The version, what this is running on and where; in advanced mode, more. */
function About(props: { state: HostState }) {
  const core = useCore();
  const [advanced] = useAdvanced();
  return (
    <>
      <Group>
        <Line label="Version" value={VERSION} testid="version" />
        <Line label="Network" value={props.state.network ?? "None"} />
        <Line label="Runs as" value={core.kind === "desktop" ? "The desktop app" : "A web page"} />
        <Line label="Kept" value={core.caps.persistent ? "On this device" : "For this session only"} />
      </Group>
      <DeviceRows />
      {advanced ? (
        <Group title="Advanced">
          {props.state.chain ? <Line label="Bitcoin from" value={<Host url={props.state.chain.replace(/^esplora\+/, "")} />} /> : null}
          <Line label="Tor" value={core.caps.tor ? (props.state.tor ? "On" : "Off") : "Not here"} />
          <Line label="State" value={`revision ${props.state.revision}`} />
        </Group>
      ) : null}
    </>
  );
}

/** Advanced's way to where the money is, with its notes counted (Settings.kt "Balance and notes"). */
function BalanceAndNotes() {
  const core = useCore();
  const router = useRouter();
  if (!core.caps.holdings) return null;
  return (
    <Group>
      <Entry title="Balance and notes" onClick={() => router.push({ page: "money" })} testid="to-balance" />
    </Group>
  );
}

/** For those testing the wallet: the notes held, and what renewing them may cost. */
function Advanced() {
  const core = useCore();
  const notes = useAnswer<{ hub: string; denomination_msat: number; count: number }[]>("notes");
  const state = useHostState();
  return (
    <>
      <BalanceAndNotes />
      <ShowLog />
      <Group title="Notes held">
        {(notes ?? []).map((n) => (
          <Line key={`${n.hub}${n.denomination_msat}`} label={`${shortHost(n.hub)} · ${sat(n.denomination_msat / 1000)}`} value={`× ${n.count}`} />
        ))}
        {notes && !notes.length ? <p class="empty">None</p> : null}
      </Group>
      <Group title="Renewing notes">
        <RenewLimit />
      </Group>
      {core.caps.vaults ? <RecoverySafety /> : null}
      <ExplorerChoice />
      {state?.problem ? <Problem title="Something is wrong" failure={state.problem} /> : null}
      {core.kind === "desktop" ? <DeleteWallet /> : null}
    </>
  );
}

const RENEW_MEANS =
  "A hub that restarted can no longer unlink the notes it issued before. The wallet swaps them for new ones there within this share, or if its fees are at most 1 sat base, this rate and 0.1 sat per output. Vaults' agreed fees take precedence. 0 means free only.";

/** The most the wallet pays, on its own, to renew notes a hub that restarted can no longer unlink: in parts per million. */
function RenewLimit() {
  const core = useCore();
  const current = useAnswer<number>("renew_limit");
  const [ppm, setPpm] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const { failure, run } = useAction();
  const text = ppm ?? (current === null ? "" : String(current));
  const asked = /^\d+$/.test(text.trim()) ? Number(text.trim()) : null;
  // As Android's: "Most to pay" with its (i), which says what it is; the field and its button on one row, its hint under.
  return (
    <div class="stack">
      <p class="field-title">
        Most to pay <Info title="Renewing notes" text={RENEW_MEANS} />
      </p>
      <div class="inline-add field-row">
        <Field label="Parts per million">
          <input inputMode="numeric" value={text} onInput={(e) => (setPpm(e.currentTarget.value), setSaved(false))} data-testid="renew-limit" />
        </Field>
        <Button
          label={saved ? "Saved" : "Save"}
          kind="quiet"
          disabled={asked === null || saved}
          onClick={async () => {
            if ((await run(() => core.call("set_renew_limit", { ppm: asked }))) !== undefined) setSaved(true);
          }}
          testid="renew-save"
        />
      </div>
      <p class="hint">{asked === null ? "0 for free renewals only" : `${asked / 10_000}% of the notes renewed`}</p>
      {failure ? <Problem title="Couldn't save" failure={failure} /> : null}
    </div>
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
