// Settings pages of what connects to the wallet or protects it, after
// Android's Bridges.kt, RecoveryDevice.kt and Cold.kt: connected apps (a
// bridge's account, its apps and rules), the recovery device (a pairing
// code, what was exported, vaults forced closed) and cold storage.

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore } from "./app";
import { DonateSheet } from "./dust";
import { bridgeLineTitle, satsText } from "./dust-logic";
import { host, msat, msatOf, parseSats, sat, shortHost } from "./format";
import { URI_COPIED } from "./secret-copy";
import { Button, Copy, Entry, Field, Group, Line, Problem, Qr, Say, Segmented, Sheet, Toggle } from "./parts";
import { useAdvanced } from "./prefs";
import { ExportSheet, UnfreezeSheet } from "./settings-hubs";
import type {
  AppTerms,
  Bridge,
  BridgeAccount,
  BridgeApp,
  BridgeTopUp,
  BudgetPeriod,
  ColdStorage,
  ConnectedApp,
  ExportedNotes,
  FrozenHub,
  Hub,
  ImportedNotes,
  ImportSource,
  Recovery,
  TopUpRules,
} from "./types";

export const bridgeSub = (url: string) => `bridge:${encodeURIComponent(url)}`;

export const BRIDGES_MEANS =
  "Use Licash in other apps. A bridge holds the money they use, and rests on its operator's word: keep little there.";

export const BRIDGE_CUSTODIAL = "Custodial: the bridge holds what the account does, and what it holds is only as safe as its operator.";

export const BRIDGE_CHOSEN =
  "The wallet picks one at a hub you use when it can, else the cheapest, and keeps it. After a restore it looks for your earlier account first.";

export const EXPORT_MEANS =
  "Freezes the bridge for good: it pays nothing out from then on, until its operator unfreezes it. Its notes come to this wallet, for a recovery of your contract with its hub to claim.";

/** A bridge by the name it gave, else by its host. */
export const bridgeName = (bridge: Pick<Bridge, "name" | "url">) => bridge.name?.trim() || shortHost(bridge.url);

/** What an app may do, in a word or three (Android's `appWords`). */
export function appWords(app: BridgeApp): string {
  if (app.revoked) return "Revoked";
  const may = app.pay && app.receive ? "Pays and is paid" : app.pay ? "Pays" : "Is paid";
  if (app.budget_msat === null) return may;
  const per = app.period ? PER[app.period] : "";
  return `${may}, ${msat(app.spent_msat)} of ${msat(app.budget_msat)}${per}`;
}

const PER: Record<BudgetPeriod, string> = { daily: " a day", weekly: " a week", monthly: " a month", yearly: " a year", never: "" };

/** What an app that pays may spend each period unless its owner says otherwise, in sat (the bridge applies the same). */
export const DEFAULT_APP_BUDGET_SAT = "10000";

/** The periods to choose for an app's budget, the week first chosen. */
const APP_PERIODS: { value: BudgetPeriod; label: string }[] = [
  { value: "daily", label: "Day" },
  { value: "weekly", label: "Week" },
  { value: "monthly", label: "Month" },
];

/** What is typed in sat, with up to three decimals, in msat if more than none. */
const positiveMsat = (typed: string): number | null => {
  const amount = msatOf(typed);
  return amount !== null && amount > 0 ? amount : null;
};

/**
 * The budget an app is connected with: none for one that only receives;
 * else the typed sat, blank meaning the default. Never unlimited. Null
 * when what is typed is no amount.
 */
export function appBudget(pay: boolean, typed: string, period: BudgetPeriod): { budget_msat: number | null; period: BudgetPeriod } | null {
  if (!pay) return { budget_msat: null, period };
  const budget = positiveMsat(typed.trim() || DEFAULT_APP_BUDGET_SAT);
  return budget === null ? null : { budget_msat: budget, period };
}

export const ZAP_KEY_MEANS =
  "Zaps to your Lightning Address are receipted on Nostr for this key, your profile's npub. Without one, it takes no zaps.";

/** A zap key, an npub, in a line (Android's `zapKeyWords`). */
export function zapKeyWords(key: string | null): string {
  if (!key) return "None";
  return key.length > 20 ? `${key.slice(0, 12)}…${key.slice(-6)}` : key;
}

/** What top-up rules say, in a line (Android's `rulesWords`). */
export function rulesWords(rules: TopUpRules | null): string {
  return rules ? `Below ${msat(rules.below_msat)}, up to ${msat(rules.up_to_msat)}, ${msat(rules.daily_msat)} a day at most` : "Topped up by hand";
}

/** Top-up rules from what is typed, in sats; null if not all there. */
export function rulesOf(below: string, upTo: string, daily: string, maxFee: string): TopUpRules | null {
  const b = positiveMsat(below);
  const u = positiveMsat(upTo);
  const d = positiveMsat(daily);
  const f = maxFee.trim() ? positiveMsat(maxFee) : null;
  if (b === null || u === null || d === null || (maxFee.trim() && f === null) || u <= b) return null;
  return { below_msat: b, up_to_msat: u, daily_msat: d, max_fee_msat: f };
}

// ---- Connected apps ----

export function Bridges(props: { open: (sub: string) => void }) {
  const bridges = useAnswer<Bridge[]>("bridges");
  return (
    <>
      <p class="intro">{BRIDGES_MEANS}</p>
      <Group>
        {(bridges ?? []).map((b) => (
          <Entry key={b.url} title={bridgeName(b)} tooltip={host(b.url)} sub={`At ${shortHost(b.hub)}`} onClick={() => props.open(bridgeSub(b.url))} testid="bridge" />
        ))}
        {bridges && !bridges.length ? <p class="empty">No bridges yet</p> : null}
      </Group>
      {bridges && !bridges.length ? (
        <Group title="Lightning account">
          <GetAccount open={props.open} />
        </Group>
      ) : null}
      <Group title="Use a specific bridge">
        <AddBridge open={props.open} />
      </Group>
      <Group title="Imported from a bridge">
        <ImportedPage />
      </Group>
    </>
  );
}

/** Notes imported, in words (Bridges.kt `importedWords`). */
export function importedWords(imported: ImportedNotes): string {
  const said = `${imported.added} notes worth ${msat(imported.amount_msat)} imported`;
  const locks = imported.locks > 0 ? `, and ${imported.locks} stuck payments worth ${msat(imported.locked_msat)}, claimable once expired` : "";
  const known = imported.known > 0 ? `, ${imported.known} imported before` : "";
  const unknown = imported.unknown > 0 ? `, ${imported.unknown} of a hub you don't use left out` : "";
  return said + locks + known + unknown;
}

/** What one source of imported notes holds, in a line (Bridges.kt `ImportedPage`). */
export function importedSays(s: ImportSource): string {
  const stuck = s.locks > 0 ? `, ${s.locks} stuck payments, ${msat(s.locked_msat)}` : "";
  return `${s.notes} notes, ${msat(s.amount_msat)}${stuck}${s.claimed > 0 ? `, ${s.claimed} claimed` : ""}`;
}

/**
 * The notes imported of a bridge's operator, whose hub was frozen to a bridge
 * (an export to import): each source, tapped to discard; one more pasted to
 * import, and what came of it.
 */
function ImportedPage() {
  const core = useCore();
  const [again, setAgain] = useState(0);
  const sources = useAnswer<ImportSource[]>("imported_notes", undefined, again) ?? [];
  const [discarding, setDiscarding] = useState<ImportSource | null>(null);
  const [typed, setTyped] = useState("");
  const [said, setSaid] = useState<string | null>(null);
  const { failure, run } = useAction();
  return (
    <>
      {sources.map((s) => (
        <Entry key={s.source} title={`${s.source.slice(0, 16)}…`} sub={importedSays(s)} onClick={() => setDiscarding(s)} testid="imported" />
      ))}
      <div class="stack">
        <Field label="Paste an export from a bridge">
          <input value={typed} onInput={(e) => setTyped(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="import-text" />
        </Field>
        <Button
          label="Import"
          kind="quiet"
          small
          disabled={!typed.trim()}
          onClick={async () => {
            setSaid(null);
            const done = await run(() => core.call<ImportedNotes>("import_notes", { export: typed.trim() }));
            if (!done) return;
            setSaid(importedWords(done));
            setTyped("");
            setAgain((n) => n + 1);
          }}
          testid="import-notes"
        />
        {said ? <p class="hint" data-testid="imported-said">{said}</p> : null}
        {failure ? <Problem title="Couldn't import" failure={failure} /> : null}
      </div>
      {discarding ? (
        <Confirm
          title="Discard notes imported"
          text="Forgets them here, for the bridge to be unfrozen: a note claimed in two contracts is void in both."
          action="Discard"
          close={() => {
            setDiscarding(null);
            setAgain((n) => n + 1);
          }}
          run={async () => `${await core.call<number>("discard_imported", { source: discarding.source })} notes forgotten`}
        />
      ) : null}
    </>
  );
}

/**
 * The wallet's own choice of a bridge, kept: the one it has already, else the
 * one it holds an account at (after a restore), else a cheap one at a hub you
 * use. Offered while it has none; the sheet says what a bridge is first.
 */
function GetAccount(props: { open: (sub: string) => void }) {
  const core = useCore();
  const [asking, setAsking] = useState(false);
  const { failure, run } = useAction();
  return (
    <>
      <div class="stack">
        <Button label="Get a Lightning account" kind="text" onClick={() => setAsking(true)} testid="adopt-bridge" />
      </div>
      {asking ? (
        <Sheet title="Get a Lightning account" close={() => setAsking(false)}>
          <p class="hint">{BRIDGES_MEANS}</p>
          <p class="hint">{BRIDGE_CUSTODIAL}</p>
          <p class="hint">{BRIDGE_CHOSEN}</p>
          {failure ? <Problem title="Couldn't get an account" failure={failure} /> : null}
          <Button
            label="Choose a bridge for me"
            onClick={async () => {
              const bridge = await run(() => core.call<Bridge>("adopt_bridge", { relays: [] }));
              if (bridge) {
                setAsking(false);
                props.open(bridgeSub(bridge.url));
              }
            }}
            testid="adopt-bridge-confirm"
          />
        </Sheet>
      ) : null}
    </>
  );
}

function AddBridge(props: { open: (sub: string) => void }) {
  const core = useCore();
  const [url, setURL] = useState("");
  const [pairing, setPairing] = useState("");
  const [http, setHTTP] = useState(false);
  const { failure, run } = useAction();
  return (
    <div class="stack">
      <Field label="Bridge address">
        <input value={url} onInput={(e) => setURL(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="bridge-url" />
      </Field>
      <Field label="Pairing code, if it asks one">
        <input value={pairing} onInput={(e) => setPairing(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="bridge-pairing" />
      </Field>
      <Toggle title="Allow plain HTTP" sub="Anyone on the way could answer for it: for tests, never real money" on={http} set={setHTTP} />
      {failure ? <Problem title="Couldn't add the bridge" failure={failure} /> : null}
      <Button
        label="Add"
        kind="quiet"
        small
        disabled={!url.trim()}
        onClick={async () => {
          const bridge = await run(() => core.call<Bridge>("add_bridge", { url: url.trim(), pairing: pairing.trim() || null, allow_http: http }));
          if (bridge) props.open(bridgeSub(bridge.url));
        }}
        testid="add-bridge"
      />
    </div>
  );
}

/** One bridge: its account, moving sats in and out, its rules and its apps. */
export function BridgePage(props: { url: string; gone: () => void }) {
  const core = useCore();
  const [advanced] = useAdvanced();
  const [again, setAgain] = useState(0);
  const refresh = () => setAgain((n) => n + 1);
  const bridge = useAnswer<Bridge[]>("bridges", undefined, again)?.find((b) => b.url === props.url) ?? null;
  const account = useAnswer<BridgeAccount>("bridge_account", { url: props.url }, again);
  const [sheet, setSheet] = useState<"connect" | "remove" | "export" | "zap" | "donate" | { revoke: BridgeApp } | null>(null);
  const dust = account?.dust_msat ?? 0;
  return (
    <>
      <Group>
        <div class="stack">
          <Copy text={props.url} full testid="bridge-url-full" />
        </div>
      </Group>
      <Group title="Account">
        <Line label="Balance" value={account ? msat(account.balance_msat) : "…"} testid="bridge-balance" />
        {account && account.reserved_msat > 0 ? <Line label="Held for payments" value={msat(account.reserved_msat)} /> : null}
        {account ? <Line label="Lightning Address" value={account.lightning_address ?? "None"} /> : null}
        {account && bridge?.addresses ? (
          <Entry title="Zap key" value={zapKeyWords(account.zap_key)} tooltip={account.zap_key ?? undefined} onClick={() => setSheet("zap")} testid="bridge-zap-key" valueTestid="bridge-zap-key-value" />
        ) : null}
      </Group>
      <Group title="Move">
        <AmountAction
          action="Top up"
          testid="bridge-top-up"
          run={async (amount) => `Topped up: ${msat((await core.call<BridgeTopUp>("top_up_bridge", { url: props.url, amount_msat: amount, max_fee_msat: null })).credits_msat)}`}
          done={refresh}
        />
        <AmountAction
          action="Withdraw"
          testid="bridge-withdraw"
          all={account?.withdrawable_msat ?? null}
          run={async (amount) => {
            const state = await core.call<string>("withdraw_bridge", { url: props.url, amount_msat: amount });
            return state === "done" ? "Withdrawn" : state === "pending" ? "Withdrawing" : "The bridge could not pay it";
          }}
          done={refresh}
        />
        {dust > 0 ? (
          <Entry title="Donate what is too small to withdraw" sub="To the bridge's operator" value={msat(dust)} onClick={() => setSheet("donate")} testid="bridge-dust" />
        ) : null}
      </Group>
      {account?.activity.length ? (
        <Group title="Account activity">
          {account.activity.map((l, i) => (
            <Line
              key={`${l.created_at}-${i}`}
              label={bridgeLineTitle(l)}
              value={`${l.incoming ? "+" : "\u2212"}${msat(l.amount_msat)}`}
              quiet={l.state === "pending" ? "Pending" : l.state === "failed" ? "Failed" : undefined}
              testid="bridge-line"
            />
          ))}
        </Group>
      ) : null}
      <Group title="Automatic top-ups">
        <RulesEditor url={props.url} rules={bridge?.rules ?? null} done={refresh} />
      </Group>
      <Group title="Apps">
        {account?.apps.map((app) => (
          <Entry key={app.key} title={app.name} sub={appWords(app)} icon="code" onClick={app.revoked ? undefined : () => setSheet({ revoke: app })} testid="bridge-app" />
        ))}
        {account && !account.apps.length ? <p class="empty">None connected</p> : null}
        <div class="stack">
          <Button label="Connect an app" kind="quiet" onClick={() => setSheet("connect")} testid="connect-app" />
        </div>
      </Group>
      <Group>
        {advanced ? <Entry title="Freeze and export its notes" danger onClick={() => setSheet("export")} testid="export-bridge" /> : null}
        <Entry title="Remove bridge" danger onClick={() => setSheet("remove")} testid="remove-bridge" />
      </Group>
      {sheet === "donate" && dust > 0 ? (
        <DonateSheet
          dust={{ place: "bridge", url: props.url, name: bridge?.name ?? shortHost(props.url), amount_msat: dust }}
          close={() => setSheet(null)}
          done={refresh}
        />
      ) : null}
      {sheet === "connect" ? <ConnectApp url={props.url} close={() => { setSheet(null); refresh(); }} /> : null}
      {sheet === "zap" ? <ZapKeySheet url={props.url} zapKey={account?.zap_key ?? null} close={() => { setSheet(null); refresh(); }} /> : null}
      {sheet === "remove" ? (
        <Confirm
          title="Remove bridge"
          text="Forgets the bridge here. Its account stays there, found again by adding it."
          action="Remove"
          close={() => setSheet(null)}
          run={async () => {
            await core.call("remove_bridge", { url: props.url });
            props.gone();
            return "Removed";
          }}
        />
      ) : null}
      {sheet === "export" ? (
        <Confirm
          title="Freeze and export"
          text={EXPORT_MEANS}
          action="Freeze and export"
          close={() => { setSheet(null); refresh(); }}
          run={async () => {
            const made = await core.call<ExportedNotes>("export_bridge", { url: props.url });
            return `Frozen. Give the export to the bridge's operator: ${made.export}`;
          }}
        />
      ) : null}
      {sheet && typeof sheet === "object" ? (
        <Confirm
          title={sheet.revoke.name}
          text={appWords(sheet.revoke)}
          action="Revoke"
          close={() => { setSheet(null); refresh(); }}
          run={async () => {
            await core.call("revoke_app", { url: props.url, key: (sheet as { revoke: BridgeApp }).revoke.key });
            return "Revoked";
          }}
        />
      ) : null}
    </>
  );
}

/** A sheet asking a yes, then saying what came of it. */
function Confirm(props: { title: string; text: string; action: string; close: () => void; run: () => Promise<string> }) {
  const [said, setSaid] = useState<string | null>(null);
  const { failure, run } = useAction();
  return (
    <Sheet title={props.title} close={props.close}>
      <Say text={props.text} />
      {said ? <p class="hint" data-testid="confirmed">{said}</p> : null}
      {failure ? <Problem title="Couldn't do it" failure={failure} /> : null}
      {said ? (
        <Button label="Done" onClick={props.close} testid="confirm-done" />
      ) : (
        <>
          <Button label={props.action} kind="danger" onClick={async () => setSaid((await run(props.run)) ?? null)} testid="confirm" />
          <Button label="Cancel" kind="quiet" onClick={props.close} />
        </>
      )}
    </Sheet>
  );
}

function AmountAction(props: { action: string; testid: string; run: (amountMsat: number) => Promise<string>; done: () => void; all?: number | null }) {
  const [text, setText] = useState("");
  const [said, setSaid] = useState<string | null>(null);
  const { failure, run } = useAction();
  const amount = positiveMsat(text);
  return (
    <div class="stack">
      <Field label={`${props.action}: amount, sat`}>
        <input inputMode="decimal" value={text} onInput={(e) => (setText(e.currentTarget.value), setSaid(null))} data-testid={`${props.testid}-amount`} />
      </Field>
      {props.all != null && props.all > 0 ? (
        <Button label={`${props.action} all`} kind="text" onClick={() => (setText(satsText(props.all!)), setSaid(null))} testid={`${props.testid}-all`} />
      ) : null}
      {said ? <p class="hint">{said}</p> : null}
      {failure ? <Problem title={`Couldn't ${props.action.toLowerCase()}`} failure={failure} /> : null}
      <Button
        label={props.action}
        kind="quiet"
        disabled={amount === null}
        onClick={async () => {
          const answer = await run(() => props.run(amount!));
          if (answer !== undefined) {
            setSaid(answer);
            props.done();
          }
        }}
        testid={props.testid}
      />
    </div>
  );
}

function RulesEditor(props: { url: string; rules: TopUpRules | null; done: () => void }) {
  const core = useCore();
  const sats = (msats: number | null | undefined) => (msats == null ? "" : String(msats / 1000));
  const [below, setBelow] = useState(sats(props.rules?.below_msat));
  const [upTo, setUpTo] = useState(sats(props.rules?.up_to_msat));
  const [daily, setDaily] = useState(sats(props.rules?.daily_msat));
  const [maxFee, setMaxFee] = useState(sats(props.rules?.max_fee_msat));
  const { failure, run } = useAction();
  const rules = rulesOf(below, upTo, daily, maxFee);
  const save = async (to: TopUpRules | null) => {
    if ((await run(() => core.call("set_bridge_rules", { url: props.url, rules: to }))) !== undefined) props.done();
  };
  return (
    <div class="stack">
      <p class="hint" data-testid="rules-words">{rulesWords(props.rules)}</p>
      <Field label="Below, sat"><input inputMode="decimal" value={below} onInput={(e) => setBelow(e.currentTarget.value)} data-testid="rules-below" /></Field>
      <Field label="Up to, sat"><input inputMode="decimal" value={upTo} onInput={(e) => setUpTo(e.currentTarget.value)} data-testid="rules-up-to" /></Field>
      <Field label="A day at most, sat"><input inputMode="decimal" value={daily} onInput={(e) => setDaily(e.currentTarget.value)} data-testid="rules-daily" /></Field>
      <Field label="Fee at most, sat (optional)"><input inputMode="decimal" value={maxFee} onInput={(e) => setMaxFee(e.currentTarget.value)} data-testid="rules-max-fee" /></Field>
      {failure ? <Problem title="Couldn't save the rules" failure={failure} /> : null}
      <Button label="Save" kind="quiet" disabled={!rules} onClick={() => save(rules)} testid="rules-save" />
      {props.rules ? <Button label="Turn off" kind="quiet" onClick={() => save(null)} testid="rules-off" /> : null}
    </div>
  );
}

/** The Nostr key the account's zaps are for, set or cleared (Bridges.kt `ZapKey`); a key refused leaves the one set as it was. */
function ZapKeySheet(props: { url: string; zapKey: string | null; close: () => void }) {
  const core = useCore();
  const [typed, setTyped] = useState(props.zapKey ?? "");
  const [busy, setBusy] = useState(false);
  const { failure, run } = useAction();
  const set = async (key: string | null) => {
    setBusy(true);
    const done = await run(() => core.call<BridgeAccount>("bridge_zap_key", { url: props.url, key }));
    setBusy(false);
    if (done) props.close();
  };
  return (
    <Sheet title="Zap key" close={props.close} busy={busy}>
      <Say text={ZAP_KEY_MEANS} />
      <Field label="Nostr public key (npub)">
        <input value={typed} onInput={(e) => setTyped(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="zap-key" />
      </Field>
      {failure ? <Problem title="Couldn't set the zap key" failure={failure} /> : null}
      <Button label="Save" disabled={!typed.trim() || busy} onClick={() => set(typed.trim())} testid="save-zap-key" />
      {props.zapKey ? <Button label="Clear" kind="quiet" disabled={busy} onClick={() => set(null)} testid="clear-zap-key" /> : null}
    </Sheet>
  );
}

function ConnectApp(props: { url: string; close: () => void }) {
  const core = useCore();
  const [name, setName] = useState("");
  const [pay, setPay] = useState(true);
  const [receive, setReceive] = useState(false);
  const [budget, setBudget] = useState(DEFAULT_APP_BUDGET_SAT);
  const [period, setPeriod] = useState<BudgetPeriod>("weekly");
  const [made, setMade] = useState<ConnectedApp | null>(null);
  const [uriCopied, setUriCopied] = useState(false);
  const { failure, run } = useAction();
  const limit = appBudget(pay, budget, period);
  const ready = name.trim() && (pay || receive) && limit !== null;
  return (
    <Sheet title="Connect an app" close={props.close}>
      {made ? (
        <>
          <Say text={`Scan or paste this into ${made.app.name}. It is shown only now: whoever has it pays from this account.`} />
          <Qr text={made.uri} />
          <Copy text={made.uri} testid="connection-uri" secret copied={() => setUriCopied(true)} />
          {uriCopied ? <Say text={URI_COPIED} /> : null}
          <Button label="Done" kind="quiet" onClick={props.close} testid="connected-done" />
        </>
      ) : (
        <>
          <Field label="App name"><input value={name} onInput={(e) => setName(e.currentTarget.value)} data-testid="app-name" /></Field>
          <Toggle title="Pays" on={pay} set={setPay} />
          <Toggle title="Is paid" on={receive} set={setReceive} />
          {pay ? (
            <>
              <Field label={`Budget, sat (blank: ${DEFAULT_APP_BUDGET_SAT})`}><input inputMode="decimal" value={budget} onInput={(e) => setBudget(e.currentTarget.value)} data-testid="app-budget" /></Field>
              <Segmented name="app-period" label="Budget period" chosen={period} choose={setPeriod} options={APP_PERIODS.map((p) => ({ ...p, testid: `app-period-${p.value}` }))} />
            </>
          ) : null}
          {failure ? <Problem title="Couldn't connect the app" failure={failure} /> : null}
          <Button
            label="Connect"
            disabled={!ready}
            onClick={async () => {
              if (!limit) return;
              const terms: AppTerms = { name: name.trim(), pay, receive, max_payment_msat: null, ...limit, expires_at: null };
              const connected = await run(() => core.call<ConnectedApp>("connect_app", { url: props.url, terms }));
              if (connected) setMade(connected);
            }}
            testid="connect"
          />
        </>
      )}
    </Sheet>
  );
}

// ---- Recovery device ----

export const RECOVERY_MEANS =
  "A second wallet of yours, on a computer or server, can claim this wallet's money onchain if a hub stops working. Show it this pairing code, then export a hub to it.";

export function RecoveryDevice() {
  const core = useCore();
  const [again, setAgain] = useState(0);
  // A new code each time it is asked: asked on opening and on request, not as the wallet changes.
  const [code, setCode] = useState<string | null>(null);
  useEffect(() => {
    core.call<string>("pairing_code").then(setCode, () => setCode(null));
  }, [core, again]);
  const frozen = useAnswer<FrozenHub[]>("exported_hubs", undefined, again) ?? [];
  const hubs = useAnswer<Hub[]>("hubs") ?? [];
  const [pairing, setPairing] = useState("");
  const [sheet, setSheet] = useState<{ unfreeze: string } | { export: string } | null>(null);
  const open = hubs.filter((h) => !frozen.some((f) => f.hub === h.url));
  return (
    <>
      <p class="intro">{RECOVERY_MEANS}</p>
      <Group title="Pairing code">
        <div class="stack">
          {code ? (
            <>
              <Qr text={code} />
              <Copy text={code} testid="pairing-code" />
              <button class="button quiet small" onClick={() => setAgain((n) => n + 1)} data-testid="new-pairing">
                <span class="button-label">A new code</span>
              </button>
            </>
          ) : (
            <p class="hint">…</p>
          )}
        </div>
      </Group>
      {frozen.length ? (
        <Group title="Frozen">
          {frozen.map((f) => (
            <div key={f.hub}>
              <Entry title={host(f.hub)} sub={`Exported to ${f.pairing.slice(-8)}`} icon="shield" testid="frozen-hub" />
              <div class="stack">
                <Button label="Unfreeze" kind="quiet" onClick={() => setSheet({ unfreeze: f.hub })} testid="unfreeze" />
              </div>
            </div>
          ))}
        </Group>
      ) : null}
      {open.length ? (
        <Group title="Export to a recovery device">
          {open.map((h) => (
            <Entry key={h.url} title={shortHost(h.url)} tooltip={host(h.url)} onClick={() => setSheet({ export: h.url })} testid="export-hub-entry" />
          ))}
        </Group>
      ) : null}
      {core.caps.vaults ? <Recoveries again={again} done={() => setAgain((n) => n + 1)} /> : null}
      {sheet && "unfreeze" in sheet ? <UnfreezeSheet hub={sheet.unfreeze} close={() => { setSheet(null); setAgain((n) => n + 1); }} /> : null}
      {sheet && "export" in sheet ? <ExportSheet hub={sheet.export} code={pairing} close={() => { setSheet(null); setPairing(""); setAgain((n) => n + 1); }} /> : null}
    </>
  );
}

/** The vaults of this wallet being closed from the recovery device, where there are vaults: asked of no wallet without them. */
function Recoveries(props: { again: number; done: () => void }) {
  const core = useCore();
  const recoveries = useAnswer<Recovery[]>("recoveries", undefined, props.again);
  const give = useAction();
  return (
    <>
      {recoveries?.length ? (
        <Group title="Contracts being closed">
          {recoveries.map((r) => (
            <div key={r.id}>
              <Entry title={`${r.id.slice(0, 8)}…`} sub={r.stage.replace(/_/g, " ")} value={sat(r.claimed)} testid="recovery" />
              {r.stage === "claimed" ? (
                <div class="stack">
                  <Button label="Give up" kind="quiet" onClick={async () => { if ((await give.run(() => core.call("give_up_recovery", { id: r.id }))) !== undefined) props.done(); }} testid="give-up" />
                </div>
              ) : null}
            </div>
          ))}
        </Group>
      ) : null}
      {give.failure ? <Problem title="Couldn't give up" failure={give.failure} /> : null}
    </>
  );
}

// ---- Cold storage ----

export const COLD_SCRIPTS = [
  { value: "wpkh", label: "Native segwit (bc1q)" },
  { value: "tr", label: "Taproot (bc1p)" },
] as const;

export const COLD_MEANS =
  "Automatically send extra bitcoin to a fresh cold storage address. Licash can see that account's balance but can't spend it. Never enter private keys.";
export const BRING_BACK =
  "To bring funds back, send them from your cold storage to an onchain address shown in Receive. Licash finds the coin and offers to protect it or move it into notes.";

/** Whether `key` is an extended key whose kind of address must be said. */
export const needsScript = (key: string) => /^[xt]pub/.test(key.trim());

export function Cold() {
  const core = useCore();
  const [again, setAgain] = useState(0);
  // Undefined until answered: null is "not set up", which asks for the setup.
  const [cold, setCold] = useState<ColdStorage | null | undefined>(undefined);
  useEffect(() => {
    core.call<ColdStorage | null>("cold").then(setCold, () => setCold(null));
  }, [core, again]);
  const [editing, setEditing] = useState(false);
  const act = useAction();
  if (cold === undefined) return null;
  if (editing || cold === null) {
    return <ColdSetup before={cold} done={() => { setEditing(false); setAgain((n) => n + 1); }} />;
  }
  return (
    <>
      <Group>
        <Line label="Balance" value={sat(cold.balance)} testid="cold-balance" />
        <Line label="Coins" value={String(cold.coins)} testid="cold-coins" />
        <Line label="Checked" value={cold.scanned ? `from block ${cold.birthday} to ${cold.scanned}` : "Not yet, on the next sync"} />
        {cold.pending ? <Line label="Withdrawal" value="Under way" testid="cold-pending" /> : null}
      </Group>
      <Group title="Rules">
        <Line label="Withdraw past" value={sat(cold.threshold)} />
        <Line label="Keep" value={sat(cold.keep)} />
        <Line label="Most in fees" value={`${cold.max_fee_percent}%`} />
        <div class="stack">
          <p class="hint">Next address</p>
          <Copy text={cold.next} full testid="cold-next" />
          <p class="hint">Key</p>
          <Copy text={cold.key} full />
        </div>
      </Group>
      <Group title="Bringing funds back">
        <div class="stack"><Say text={BRING_BACK} /></div>
      </Group>
      {act.failure ? <Problem title="Couldn't do it" failure={act.failure} /> : null}
      <div class="stack">
        <Button label="Withdraw now" kind="quiet" onClick={async () => { await act.run(() => core.call("run_cold")); setAgain((n) => n + 1); }} testid="cold-run" />
        <Button label="Change rules" kind="quiet" onClick={() => setEditing(true)} testid="cold-edit" />
        <Button label="Stop withdrawing" kind="danger" onClick={async () => { await act.run(() => core.call("clear_cold")); setAgain((n) => n + 1); }} testid="cold-clear" />
      </div>
    </>
  );
}

function ColdSetup(props: { before: ColdStorage | null; done: () => void }) {
  const core = useCore();
  const b = props.before;
  const [key, setKey] = useState(b?.key ?? "");
  const [script, setScript] = useState<string>(b?.script ?? "wpkh");
  const [threshold, setThreshold] = useState(b ? String(b.threshold) : "");
  const [keep, setKeep] = useState(b ? String(b.keep) : "");
  const [percent, setPercent] = useState(b ? String(b.max_fee_percent) : "1");
  const [birthday, setBirthday] = useState("");
  const { failure, run } = useAction();
  const t = parseSats(threshold);
  const k = keep.trim() === "0" ? 0 : parseSats(keep);
  const p = Number(percent);
  const ready = key.trim() && t !== null && k !== null && k <= t && p > 0 && p <= 100;
  return (
    <>
      <Group title="Cold storage">
        <div class="stack">
          <Say text={COLD_MEANS} />
          <Field label="Extended public key" hint="zpub, or xpub with its kind of address"><input value={key} onInput={(e) => setKey(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="cold-key" /></Field>
          {needsScript(key) ? (
            <Field label="Kind of address">
              <select value={script} onChange={(e) => setScript(e.currentTarget.value)} data-testid="cold-script">
                {COLD_SCRIPTS.map((s) => <option key={s.value} value={s.value}>{s.label}</option>)}
              </select>
            </Field>
          ) : null}
          <Field label="Withdraw past (sat)" hint="When your notes exceed this"><input inputMode="numeric" value={threshold} onInput={(e) => setThreshold(e.currentTarget.value)} data-testid="cold-threshold" /></Field>
          <Field label="Keep (sat)" hint="Left in notes after a withdrawal, at most the threshold"><input inputMode="numeric" value={keep} onInput={(e) => setKeep(e.currentTarget.value)} data-testid="cold-keep" /></Field>
          <Field label="Most in fees (%)" hint="Of each withdrawal; skipped while it costs more"><input inputMode="decimal" value={percent} onInput={(e) => setPercent(e.currentTarget.value)} data-testid="cold-fee" /></Field>
          <Field label="Wallet birthday (block, optional)" hint="Where to start counting its coins; empty for now"><input inputMode="numeric" value={birthday} onInput={(e) => setBirthday(e.currentTarget.value)} data-testid="cold-birthday" /></Field>
          {failure ? <Problem title="Couldn't save" failure={failure} /> : null}
          <Button
            label="Save"
            disabled={!ready}
            onClick={async () => {
              const saved = await run(() =>
                core.call("set_cold", {
                  key: key.trim(),
                  script: needsScript(key) ? script : null,
                  threshold: t,
                  keep: k,
                  max_fee_percent: p,
                  birthday: birthday.trim() ? Number(birthday) : null,
                }),
              );
              if (saved !== undefined) props.done();
            }}
            testid="cold-save"
          />
          {b ? <Button label="Cancel" kind="quiet" onClick={props.done} /> : null}
        </div>
      </Group>
    </>
  );
}
