// Settings, Hubs: the hubs used, each opening what it says and charges
// (Android's Hubs.kt: `HubsPage`, `HubFees`, `FoundHubs`), one added by
// its address or found announced, and the recovery-device sheets of a hub
// (export while frozen, unfreeze).

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { canShare, saveFile, shareFile } from "./files";
import { RAISED_MEANS } from "./fees";
import { charge, digits, feeOf, host, msat, paying, percent, sat, shortHost, span } from "./format";
import { wayRows, outLine } from "./hub-ways-logic";
import { Button, Entry, Field, Group, Line, Problem, Say, Sheet, Toggle } from "./parts";
import { useAdvanced } from "./prefs";
import { blockSeconds, blocksSpan } from "./vault-logic";
import { ScanSheet } from "./scanner";
import type { Contracts, Failure, FeesRaised, FoundHub, FrozenHub, Hub, HubExport, HubWays, HubsFound, NoteOptimization } from "./types";

export const HUB_MEANS =
  "A hub holds your balance and moves it for you. The amount your contract protects there, you can take back onchain without the hub. You can add more hubs later.";

/** What a contract at a hub does for an amount, said where a hub is picked to be added (Hubs.kt `HUB_PROTECTS`). */
export const HUB_PROTECTS = "The amount your contract protects can be taken back onchain without the hub. The rest rests on the hub's word.";

/** A hub's route: its address is the rest of the sub-page. */
export const hubSub = (url: string) => `hub:${encodeURIComponent(url)}`;

/** What a hub charges, in a line: `Fee 1 sat + 0.1% · Contracts`, as Android's `about`. */
export function aboutHub(hub: Hub): string {
  const fee = paying(hub);
  return [fee === "None" ? "No fee" : `Fee ${fee}`, hub.contracts ? "Contracts" : null].filter(Boolean).join(" · ");
}

/** A found hub in a line: what it charges, and where the money can go out when its neighbours say. */
export function foundAbout(f: FoundHub): string {
  return f.ways ? `${aboutHub(f.hub)} · ${outLine(f.ways)}` : aboutHub(f.hub);
}

/** Why a hub is no place for a new vault, if it says so (Android's `noRoom`); only where vaults are made. */
export function noRoom(hub: Hub, vaults: boolean): string | null {
  return vaults && !hub.contracts ? "It opens no contracts." : null;
}

/** The raised fees of a hub, one row each: what, now, was. */
export function raises(r: FeesRaised): { what: string; now: string; agreed: string }[] {
  const rows = [
    { what: "Paying", now: charge(r.charged.spend), agreed: charge(r.agreed.spend) },
    { what: "Holding a payment", now: charge(r.charged.lock), agreed: charge(r.agreed.lock) },
    { what: "Refunding a payment", now: charge(r.charged.refund), agreed: charge(r.agreed.refund) },
    { what: "Each note made", now: msat(r.charged.output_msat), agreed: msat(r.agreed.output_msat) },
  ];
  return rows.filter((row) => row.now !== row.agreed);
}

export function Hubs(props: { open: (sub: string) => void }) {
  const hubs = useAnswer<Hub[]>("hubs");
  const raised = useAnswer<FeesRaised[]>("fees_raised");
  return (
    <>
      {hubs?.length ? (
        <Group>
          {hubs.map((h) => (
            <Entry
              key={h.url}
              title={shortHost(h.url)}
              tooltip={host(h.url)}
              sub={raised?.some((r) => r.hub === h.url) ? "Raised its fees: approve to pay there" : h.mailbox ? `Mailbox · ${aboutHub(h)}` : aboutHub(h)}
              onClick={() => props.open(hubSub(h.url))}
              testid="hub"
            />
          ))}
        </Group>
      ) : hubs ? (
        <Group>
          <p class="empty">No hubs yet</p>
        </Group>
      ) : null}
      <Group title="Add a hub">
        <AddByAddress />
      </Group>
      <Group title="More hubs">
        <FoundHubs hubs={hubs} />
      </Group>
    </>
  );
}

function AddByAddress() {
  const core = useCore();
  const [url, setURL] = useState("");
  const { failure, run } = useAction();
  // The field and its button on one row, its label inside (Hubs.kt `AddHub`).
  return (
    <>
      <div class="inline-add">
        <Field label="Hub address">
          <input value={url} onInput={(e) => setURL(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="hub-address" />
        </Field>
        <Button
          label="Add"
          kind="quiet"
          disabled={!url.trim()}
          onClick={async () => {
            if ((await run(() => core.call("add_hub", { url: url.trim() }))) !== undefined) setURL("");
          }}
          testid="add-address"
        />
      </div>
      {failure ? <Problem title="Couldn't add the hub" failure={failure} /> : null}
    </>
  );
}

/** Those announced, to look for and add: the sheet of one says what it charges. */
function FoundHubs(props: { hubs: Hub[] | null }) {
  const core = useCore();
  const [found, setFound] = useState<HubsFound | null>(null);
  const [picked, setPicked] = useState<FoundHub | null>(null);
  const [joined, setJoined] = useState<string | null>(null);
  const look = useAction();
  const join = useAction();
  const shown = found?.hubs.filter((f) => !props.hubs?.some((h) => h.url === f.hub.url));
  const find = async () => {
    const answer = await look.run(async () => {
      try {
        return await core.call<HubsFound>("find_hubs", { relays: [] });
      } catch (e) {
        // A host without relays of its own to ask: the announced ones.
        const hubs = await core.call<FoundHub[]>("discover_hubs").catch(() => Promise.reject(e));
        return { hubs, silent: 0, silent_onion: 0 };
      }
    });
    if (answer) setFound(answer);
  };
  const silent = found?.silent ? `${found.silent === 1 ? "1 more did not answer" : `${found.silent} more did not answer`}${!core.caps.tor || found.silent_onion === 0 ? "" : ": try with Tor on"}` : null;
  return (
    <>
      {shown?.map((f) => (
        <Entry
          key={f.hub.url}
          title={f.name ?? shortHost(f.hub.url)}
          tooltip={host(f.hub.url)}
          sub={noRoom(f.hub, core.caps.vaults) ?? foundAbout(f)}
          onClick={() => {
            join.clear();
            setPicked(f);
          }}
          testid="add-found"
          subTestid={f.ways ? "found-out" : undefined}
        />
      ))}
      {shown && !shown.length ? <Entry title="None found" testid="none-found" /> : null}
      <div class="stack">
        {silent ? <p class="hint">{silent}</p> : null}
        {look.failure ? <Problem title="Couldn't look for hubs" failure={look.failure} /> : null}
        <Button label={found ? "Look again" : "Find hubs"} kind="text" onClick={find} testid="find-hubs" />
        {joined ? (
          <p class="hint" data-testid="joined">
            Added {joined}
          </p>
        ) : null}
      </div>
      {picked ? (
        <Sheet title={picked.name ?? shortHost(picked.hub.url)} close={() => setPicked(null)} busy={false}>
          <p class="mono" data-testid="found-url">
            {picked.hub.url}
          </p>
          <Line label="Paying" value={paying(picked.hub)} />
          {picked.ways ? <MovingMoney ways={picked.ways} /> : null}
          {noRoom(picked.hub, core.caps.vaults) ? <p class="hint error">{noRoom(picked.hub, core.caps.vaults)}</p> : null}
          <Say text={HUB_PROTECTS} />
          <Button
            label="Add hub"
            onClick={async () => {
              if ((await join.run(() => core.call("add_hub", { url: picked.hub.url }))) !== undefined) {
                setJoined(picked.name ?? shortHost(picked.hub.url));
                setPicked(null);
              }
            }}
            testid="add-hub"
          />
          {join.failure ? <Problem title="Couldn't add the hub" failure={join.failure} /> : null}
        </Sheet>
      ) : null}
    </>
  );
}

/** How money moves into and out of a hub, from the swap providers advertised around it. */
function MovingMoney(props: { ways: HubWays }) {
  const [advanced] = useAdvanced();
  return (
    <Group title="Moving money">
      {wayRows(props.ways, advanced).map((r) => (
        <Entry key={r.title} title={r.title} sub={r.sub ?? undefined} value={r.value} testid={r.title === "In" ? "ways-in" : r.title === "Out" ? "ways-out" : "ways-rail"} />
      ))}
    </Group>
  );
}

/** A hub's interest by the year, on its own part of the cover, then on hers if it charges any (Hubs.kt `interestOf`). */
export const interestOf = (range: { ppm_year: number; ppm_year_funded: number }): string =>
  `${percent(range.ppm_year)} a year${range.ppm_year_funded === 0 ? "" : `, ${percent(range.ppm_year_funded)} on yours`}`;

/** What its vaults cost and cover within the range it lets be chosen, a row each, short enough not to be cut (Hubs.kt `HubFees`): the (i) on the protect sheet says what interest and the reserve are. */
function VaultTerms(props: { contracts: Contracts; secs: number }) {
  const { range, exit_blocks: exit } = props.contracts;
  return (
    <Group title="Contracts">
      {range ? (
        <>
          <Entry title="Opening fee" sub="Flat, the same for any size" value={sat(range.fee)} testid="protection-price" />
          <Entry title="Interest" value={interestOf(range)} testid="protection-interest" />
          <Entry title={range.reserve > 0 ? "Reserve, stays yours" : "Reserve"} value={sat(range.reserve)} testid="protection-reserve" />
          <Entry title="Protected amount" value={`${digits(range.min_cap)} to ${sat(range.max_cap)}`} testid="protection-cap" />
          <Entry title="For" value={`${blocksSpan(range.min_blocks, props.secs)} to ${blocksSpan(range.max_blocks, props.secs)}`} testid="protection-for" />
        </>
      ) : (
        <>
          <Entry title="Price" value={feeOf(props.contracts.price * 1000, props.contracts.cap * 1000)} testid="protection-price" />
          <Entry title="Protected amount" value={`Up to ${sat(props.contracts.cap)}`} testid="protection-cap" />
          <Entry title="For" value={blocksSpan(props.contracts.blocks, props.secs)} testid="protection-for" />
        </>
      )}
      {exit ? <Entry title="If it goes silent" value={`Onchain within ${blocksSpan(exit, props.secs)}`} testid="protection-exit" /> : null}
    </Group>
  );
}

/** One hub: where it is, what it says and charges now, and what can be done with it. */
export function HubPage(props: { url: string }) {
  const core = useCore();
  const [advanced] = useAdvanced();
  const [again, setAgain] = useState(0);
  const listed = useAnswer<Hub[]>("hubs")?.find((h) => h.url === props.url) ?? null;
  const says = useAnswer<Hub>("hub_says", { url: props.url }, again);
  const resting = useAnswer<number | null>("hub_resting_ms", { url: props.url }, again);
  const answers = useAnswer<number | null>("hub_answers_ms", { url: props.url }, again);
  const raised = useAnswer<FeesRaised[]>("fees_raised")?.find((r) => r.hub === props.url) ?? null;
  const ways = useAnswer<HubWays | null>("hub_ways", { url: props.url }, again);
  const frozen = useAnswer<FrozenHub[]>("exported_hubs")?.find((f) => f.hub === props.url) ?? null;
  const hub = says ?? listed;
  const secs = blockSeconds(useHostState()?.network ?? null);
  const action = useAction();
  const [sheet, setSheet] = useState<"unfreeze" | "export" | "optimize" | null>(null);
  return (
    <>
      {/* Plain, as Android's (Hubs.kt `HubFees`): small and monospace under the name, to be selected, no button of its own. */}
      <p class="hub-url" data-testid="hub-url-full">
        {props.url}
      </p>
      {raised ? (
        <Group title="Raised fees">
          {raises(raised).map((r) => (
            <Entry key={r.what} title={r.what} value={r.now} sub={`Was ${r.agreed}`} testid="raised" />
          ))}
          <div class="stack">
            <p class="hint">{RAISED_MEANS}</p>
            <Button label="Approve fees" onClick={() => action.run(() => core.call("approve_fees", { hub: props.url, charged: raised.charged }))} testid="approve-fees" />
          </div>
        </Group>
      ) : null}
      {frozen ? (
        <Group title="Frozen">
          <Entry title="Exported to a recovery device" sub={`Pays nothing here until unfrozen · ${frozen.pairing.slice(-8)}`} icon="shield" />
          <Say text="Exported, the hub is frozen here: this wallet pays nothing there, and still receives. Export again to hand over what arrived since. A backup made before the export does not know of it." />
          <div class="stack">
            <Button label="Unfreeze" kind="quiet" onClick={() => setSheet("unfreeze")} testid="unfreeze" />
          </div>
        </Group>
      ) : null}
      {hub ? (
        <>
          <Group title="Paying">
            <Entry title="In Licash" value={paying(hub)} testid="fee-pay" />
          </Group>
          {ways ? <MovingMoney ways={ways} /> : null}
          {core.caps.vaults && hub.contracts ? <VaultTerms contracts={hub.contracts} secs={secs} /> : null}
          <Group title="Held payments">
            <Entry title="Holding one" value={charge(hub.lock_fee)} />
            <Entry title="Refunding one" value={charge(hub.refund_fee)} />
          </Group>
          <Group title="This hub">
            <Line label="Mailbox" value={hub.mailbox ? "Yes" : "No"} testid="hub-mailbox" />
            {core.caps.vaults ? <Line label="Contracts" value={hub.contracts ? "It opens them" : "It opens none"} /> : null}
            {typeof resting === "number" ? <Line label="Rests notes" value={span(resting)} testid="hub-resting" /> : null}
            {typeof answers === "number" ? <Line label="Answers in" value={span(answers)} testid="hub-answers" /> : null}
          </Group>
        </>
      ) : null}
      {action.failure ? <Problem title="Couldn't do it" failure={action.failure} /> : null}
      <Group>
        <Entry title="Ask the hub again" sub="Learn its fees afresh" icon="history" onClick={() => action.run(async () => { await core.call("relearn_hub", { url: props.url }); setAgain((n) => n + 1); })} testid="relearn-hub" />
        {advanced && core.caps.recoveryDevice && !frozen ? <Entry title="Export to a recovery device" icon="shield" onClick={() => setSheet("export")} testid="export-hub" /> : null}
        {advanced && core.caps.advanced ? <Entry title="Optimize notes" icon="swap" onClick={() => setSheet("optimize")} testid="optimize-notes" /> : null}
      </Group>
      {sheet === "unfreeze" && frozen ? <UnfreezeSheet hub={props.url} close={() => setSheet(null)} /> : null}
      {sheet === "export" ? <ExportSheet hub={props.url} code="" close={() => setSheet(null)} /> : null}
      {sheet === "optimize" ? <OptimizeNotes hub={props.url} close={() => setSheet(null)} /> : null}
    </>
  );
}

export function UnfreezeSheet(props: { hub: string; close: () => void }) {
  const core = useCore();
  const [sure, setSure] = useState(false);
  const { failure, run } = useAction();
  return (
    <Sheet title={`Unfreeze ${shortHost(props.hub)}`} close={props.close}>
      <Say text="Only once the recovery device discarded these notes (licash-wallet device discard): the same notes at two contracts are void in both." />
      <Toggle title="The recovery device discarded them" on={sure} set={setSure} testid="unfreeze-sure" />
      {failure ? <Problem title="Couldn't unfreeze" failure={failure} /> : null}
      <Button
        label="Unfreeze"
        disabled={!sure}
        onClick={async () => {
          if ((await run(() => core.call("unfreeze_hub", { hub: props.hub }))) !== undefined) props.close();
        }}
        testid="unfreeze-confirm"
      />
    </Sheet>
  );
}

/** Freeze a hub's notes into a file for a recovery device: asked its pairing code, then the file to save. */
export function ExportSheet(props: { hub: string; code: string; close: () => void }) {
  const core = useCore();
  const [code, setCode] = useState(props.code);
  const [exported, setExported] = useState<HubExport | null>(null);
  const [scanning, setScanning] = useState(false);
  const { failure, run } = useAction();
  return (
    <Sheet title="Export to your recovery device" close={props.close}>
      {exported ? (
        <>
          <Say text="Send this file to the recovery device and import it there (licash-wallet device import FILE)." />
          <Button label="Save file" onClick={() => saveFile(`${host(exported.hub)}.licash-export`, btoa(exported.export), "text/plain")} testid="save-export" />
          {canShare() ? <Button label="Share file" kind="quiet" onClick={() => void shareFile(`${host(exported.hub)}.licash-export`, btoa(exported.export), "text/plain")} testid="share-export" /> : null}
          <Button label="Done" kind="quiet" onClick={props.close} testid="export-done" />
        </>
      ) : (
        <>
          <Say text={`Freezes ${host(props.hub)} here until unfrozen: this wallet pays nothing there meanwhile, and still receives.`} />
          <Field label="The recovery device's pairing code">
            <input value={code} onInput={(e) => setCode(e.currentTarget.value)} autoComplete="off" spellcheck={false} data-testid="export-code" />
          </Field>
          <Button label="Scan a QR code" kind="quiet" onClick={() => setScanning(true)} testid="scan-pairing" />
          {scanning ? <ScanSheet close={() => setScanning(false)} onText={(text) => setCode(text.trim())} what="Scan the pairing code" /> : null}
          {failure ? <Problem title="Couldn't export" failure={failure} /> : null}
          <Button
            label="Freeze and export"
            disabled={!code.trim()}
            onClick={async () => {
              const made = await run(() => core.call<HubExport>("export_hub", { hub: props.hub, code: code.trim() }));
              if (made) setExported(made);
            }}
            testid="export-confirm"
          />
        </>
      )}
    </Sheet>
  );
}

/** An explicit optimization of a hub's notes, with the fee shown as the most it pays (Hubs.kt `OptimizeNotes`). */
function OptimizeNotes(props: { hub: string; close: () => void }) {
  const core = useCore();
  const [quote, setQuote] = useState<NoteOptimization | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  useEffect(() => {
    let current = true;
    core.call<NoteOptimization | null>("optimization_quote", { hub: props.hub }).then(
      (q) => current && setQuote(q),
      (e) => current && setFailure(failureOf(e)),
    ).finally(() => current && setLoading(false));
    return () => {
      current = false;
    };
  }, [core, props.hub]);
  return (
    <Sheet title="Optimize notes" close={props.close} busy={busy}>
      <Say text="Smaller notes leave receiving room and help recovery fit its note limit. Automatic shaping normally handles this." />
      <Say text="Doing it manually bypasses privacy rest and the daily fee budget, but not the fees you agreed to." />
      {loading ? <Say text="Checking the notes…" /> : null}
      {!loading && quote === null && !failure ? <Say text="No optimization is available, or one is still pending." /> : null}
      {quote ? (
        <>
          <Line label="Notes" value={`${quote.notes_before} to ${quote.notes_after}`} />
          <Line label="Reminting" value={msat(quote.value_msat)} />
          <Line label="Fee" value={feeOf(quote.fee_msat, quote.value_msat)} />
          {quote.id ? (
            <Say text="Optimized. Its fee is recorded in History." />
          ) : (
            <Button
              label={`Optimize for ${msat(quote.fee_msat)}`}
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                setFailure(null);
                try {
                  setQuote(await core.call<NoteOptimization | null>("optimize_notes", { hub: props.hub, max_fee_msat: quote.fee_msat }));
                } catch (e) {
                  setFailure(failureOf(e));
                } finally {
                  setBusy(false);
                }
              }}
              testid="confirm-optimize"
            />
          )}
        </>
      ) : null}
      {failure ? <Problem title="Couldn't optimize" failure={failure} /> : null}
      <Button label="Done" kind="quiet" disabled={busy} onClick={props.close} />
    </Sheet>
  );
}
