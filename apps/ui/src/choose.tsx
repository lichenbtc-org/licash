// Protection of terms chosen within what a hub allows, after Android's
// Choose.kt: a coin held onchain (the smallest that fits first) or notes
// bought into one, what it is for, how long, what it covers and costs, and
// where the coin goes, in one sheet that is the same whatever pays it. The
// numbers are in choose-logic.ts; what asks the wallet is here only for the
// protection offered for bitcoin that arrived (`OfferSheet`), the rest is
// asked by the caller (`ProtectSheet` in vaults.tsx).

import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore, useHostState } from "./app";
import {
  BOUGHT_BY,
  INTENTS,
  INTENT_KEY,
  DECLINED_KEY,
  EXIT_MEANS,
  MOCK,
  SETUP_TAKES,
  NO_COIN,
  NO_FIT,
  OPENS_ONCE_CAUGHT_UP,
  PROTECTED_AMOUNT,
  RECEIVE_INSTEAD,
  USE_LESS,
  after,
  blocksAt,
  capAt,
  contractCost,
  dayOf,
  duty,
  exitTint,
  exitWarning,
  feeCost,
  fitting,
  intentOf,
  offeredCoin,
  openingOf,
  paidWith,
  readKept,
  memoized,
  plan,
  termsOf,
  writeKept,
  type Ask,
  type Chosen,
  type Intent,
  type Plan,
  type IntentId,
  type Refused,
} from "./choose-logic";
import { failureOf } from "./core";
import { FeeLine } from "./fee-sheet";
import { INTEREST_MEANS, RESERVE_MEANS } from "./fees";
import { unwatchedSays } from "./keep-open-logic";
import { openVault, useStorageAsk } from "./storage-banner";
import { digits, percent, sat, shortHost } from "./format";
import { Button, Info, Line, More, Problem, Say, Segmented, Sheet, Toggle } from "./parts";
import { useRouter } from "./router";
import { blockSeconds, blocksSpan, hubCover, openFailure, type HubCover } from "./vault-logic";
import type { Contract, ContractQuote, ContractRange, DepositCoin, Holding } from "./types";

// ---- Kept in this browser or webview, as the other prefs are ----

const store = (): Storage | null => {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
};

const listeners = new Set<() => void>();
let declined: string | null | undefined;

/** The intent the owner last chose (Prefs.kt `intent`): Pay until she taps another. */
export const keptIntent = (): Intent => intentOf(readKept(store(), INTENT_KEY));
export const keepIntent = (intent: Intent): void => writeKept(store(), INTENT_KEY, intent.id);

/** The coin whose offer was declined, so it is not offered again unasked (Engine.kt `declineOffer`); every user of it told at once. */
export function useDeclined(): [string | null, (q: ContractQuote) => void] {
  const [, again] = useState(0);
  useEffect(() => {
    const listener = () => again((n) => n + 1);
    listeners.add(listener);
    return () => void listeners.delete(listener);
  }, []);
  declined ??= readKept(store(), DECLINED_KEY);
  return [
    declined,
    (q) => {
      const coin = offeredCoin(q);
      if (coin === null) return;
      declined = coin;
      writeKept(store(), DECLINED_KEY, coin);
      for (const listener of listeners) listener();
    },
  ];
}

// ---- Pieces ----

/** The host's pricing, its answers kept for as long as the view lives (they depend on their arguments only). */
export function useAsk(): Ask {
  const core = useCore();
  return useMemo(() => memoized((method, args) => core.call(method, args)), [core]);
}

/**
 * The coins of `q` a vault takes whole at its suggested length: none while it
 * is first worked out, or if it has no range. A quote asked again (every answer
 * is a new object) keeps the last coins found while it is worked out, so what
 * shows them stays as it is instead of shutting and opening again.
 */
export function useFitting(q: ContractQuote | null): DepositCoin[] | null {
  const ask = useAsk();
  const [found, setFound] = useState<{ q: ContractQuote; coins: DepositCoin[] } | null>(null);
  useEffect(() => {
    if (!q) return;
    let live = true;
    fitting(ask, q).then(
      (coins) => live && setFound({ q, coins }),
      () => live && setFound({ q, coins: [] }),
    );
    return () => {
      live = false;
    };
  }, [ask, q]);
  return q && found ? found.coins : null;
}

/** A hub's cover as a bar: covered, then missing, then the room left, each to scale of the largest of what is held and what its vaults could cover. */
export function CoverBar(props: { cover: HubCover }) {
  const { covered, missing, room, held } = props.cover;
  const whole = Math.max(held, covered + room);
  if (whole === 0) return null;
  return (
    <div class="cover-bar" data-testid="hub-cover-bar" role="img" aria-label="What is protected">
      {covered > 0 ? <span class="cover-covered" style={{ flex: covered / whole }} /> : null}
      {missing > 0 ? <span class="cover-missing" style={{ flex: missing / whole }} /> : null}
      {room > 0 ? <span class="cover-room" style={{ flex: room / whole }} /> : null}
    </div>
  );
}

/** How long, at most, her money takes to come back should the hub go silent: tinted from quiet past a week to the error color at two, and said why past two. */
function ExitLine(props: { blocks: number; blockSecs: number }) {
  const tint = exitTint(props.blocks, props.blockSecs);
  const warning = exitWarning(props.blocks, props.blockSecs);
  return (
    <>
      <div class="line" data-testid="contract-exit">
        <span class="label">
          If the hub goes silent <Info title="If the hub goes silent" text={EXIT_MEANS} />
        </span>
        <span class="value" style={{ color: `color-mix(in srgb, var(--error) ${Math.round(tint * 100)}%, var(--on-var))` }}>
          back in {blocksSpan(props.blocks, props.blockSecs)}
        </span>
      </div>
      {warning ? (
        <p class="hint error" data-testid="contract-exit-warning">
          {warning}
        </p>
      ) : null}
    </>
  );
}

/** The ready state of the app for opening a vault: caught up with Bitcoin (Watch.kt `behind`, as far as the host says). */
export function useCaughtUp(): boolean {
  const scan = useHostState()?.scan;
  return !!scan && scan.next > scan.height;
}

export interface ChoosingProps {
  q: ContractQuote;
  range: ContractRange;
  coins: DepositCoin[];
  /** Caught up with Bitcoin, as opening a vault needs. */
  ready: boolean;
  cover: HubCover;
  /** Open the vault of the terms chosen, for at most `price`. */
  open: (chosen: Chosen, price: number) => void | Promise<void>;
  /** The hub, as named to her. */
  hub: string;
  verb?: string;
  /** The coin (`txid:vout`) paying it at first, if she came with one in mind: the smallest that fits otherwise. */
  coin?: string;
  decline?: () => void;
  /** With no coin paying it: one paid for with her balance, of so large a cover over so many blocks, a coin of so many sat at least. */
  payWithNotes?: (cap: number, blocks: number, coin: number) => void | Promise<void>;
  /** With no coin paying it: cashing out a coin of so many sat to herself first, to pay it. */
  cashOut?: (coin: number) => void | Promise<void>;
  intent?: Intent;
  chooseIntent?: (intent: Intent) => void;
  /** Paying with her balance: asked, and refused if it was. */
  asking?: boolean;
  refused?: Refused | null;
  /** What went wrong opening it, said above its button. */
  problem?: ComponentChildren;
}

/**
 * Protection of terms chosen within what its hub allows, laid out the same
 * whatever pays it: a coin held onchain, the smallest that fits first, or
 * one bought with her balance. What is protected at the hub once it opens,
 * what it is for, a line each of what it covers, how long, what it costs,
 * the reserve, her part, and what pays it; under More, the rest. One button
 * pays it.
 */
export function Choosing(props: ChoosingProps) {
  const { q, range, coins, cover, hub } = props;
  const verb = props.verb ?? "Protect";
  const host = useHostState();
  const blockSecs = blockSeconds(host?.network ?? null);
  const height = host?.scan?.height ?? 0;
  const core = useCore();
  const [blocks, setBlocks] = useState(() => Math.min(Math.max(q.suggested_blocks, range.min_blocks), range.max_blocks));
  const [chosenCoin, setChosenCoin] = useState<string | null>(props.coin ?? null);
  const [chosenCap, setChosenCap] = useState<number | null>(null);
  const [picked, setPicked] = useState<Intent>(props.intent ?? INTENTS[0]!);
  const [less, setLess] = useState(false);
  const ask = useAsk();
  // What it is, worked out by the core's arithmetic (asked of the host, a moment after the last change: a slider drags).
  const [planned, setPlanned] = useState<Plan | null>(null);
  const [broke, setBroke] = useState<string | null>(null);
  const buys = !!props.payWithNotes;
  const asked = props.refused != null;
  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      plan(termsOf(ask, q, range, blocks), { range, coins, coin: chosenCoin, cap: chosenCap, missing: cover.missing, buys, intent: picked, less, refused: asked }).then(
        (p) => {
          if (!live) return;
          setPlanned(p);
          setBroke(null);
        },
        (e) => live && setBroke(failureOf(e).message),
      );
    }, 40);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [ask, q, range, coins, blocks, chosenCoin, chosenCap, cover.missing, buys, picked, less, asked]);
  // It stops protecting a little before it ends.
  const protectsFor = blocks > q.after_assert ? blocks - q.after_assert : 0;
  const warned = exitWarning(q.exit_blocks, blockSecs) !== null;
  const lasting = range.max_blocks > range.min_blocks;
  const Lasting = (
    <label class="slider">
      <span class="slider-label">How long</span>
      <input
        type="range"
        min={range.min_blocks}
        max={range.max_blocks}
        step={1}
        value={blocks}
        onInput={(e) => setBlocks(blocksAt(Number(e.currentTarget.value), range.min_blocks, range.max_blocks))}
        data-testid="contract-blocks"
      />
    </label>
  );
  if (!planned) {
    return (
      <div class="choose">
        <p class={broke ? "hint error" : "hint"} data-testid={broke ? "contract-problem" : "choose-working"}>
          {broke ?? "Working out the terms…"}
        </p>
        {props.decline ? <Button label="Not now" kind="quiet" onClick={props.decline} testid="decline-offer" /> : null}
      </div>
    );
  }
  const { payers, coin, s, price, fee, smaller } = planned;
  const declineButton = props.decline ? <Button label="Not now" kind="quiet" onClick={props.decline} testid="decline-offer" /> : null;
  if (!s) {
    return (
      <div class="choose">
        <p class="hint error" data-testid="contract-problem">
          {coins.length === 0 ? NO_COIN : NO_FIT}
        </p>
        <Line label="Lasts" value={blocksSpan(protectsFor, blockSecs)} testid="quote-for" />
        {warned ? <ExitLine blocks={q.exit_blocks} blockSecs={blockSecs} /> : null}
        <div class="choose-more" data-testid="contract-more">
          <More>
            {lasting ? Lasting : null}
            {warned ? null : <ExitLine blocks={q.exit_blocks} blockSecs={blockSecs} />}
          </More>
        </div>
        {q.mock ? (
          <p class="hint error" data-testid="worth">
            {MOCK}
          </p>
        ) : null}
        {declineButton}
      </div>
    );
  }
  // What the hub is paid: its fee and interest, then the reserve, hers.
  const cost = feeCost(fee!);
  const then = after(s, cover);
  const now = Math.floor(Date.now() / 1000);
  const room = s.high > s.low;
  const refused = props.refused && s.bought && props.refused.coin === s.value ? props.refused : null;
  return (
    <div class="choose">
      <div class="choose-cover">
        <CoverBar cover={then} />
        {then.says ? (
          <p class="hint" data-testid="contract-after">
            At {hub} then: {then.says.charAt(0).toLowerCase()}
            {then.says.slice(1)}
          </p>
        ) : null}
      </div>
      {room ? (
        <div class="choose-intent">
          <p class="choose-ask">What is it for?</p>
          <div data-testid="contract-intent">
            <Segmented<IntentId>
              name="intent"
              label="What is it for?"
              options={INTENTS.map((i) => ({ value: i.id, label: i.label, testid: `intent-${i.id.toLowerCase()}` }))}
              chosen={picked.id}
              choose={(id) => {
                const next = INTENTS.find((i) => i.id === id)!;
                setPicked(next);
                setChosenCap(null);
                props.chooseIntent?.(next);
              }}
            />
          </div>
          <p class="hint" data-testid="intent-says">
            {chosenCap === null ? picked.says : `${PROTECTED_AMOUNT} chosen under More.`}
          </p>
        </div>
      ) : null}
      <div class="choose-lines">
        <Line label="Covers up to" value={sat(s.cap)} testid="quote-cap" />
        <Line label="Lasts" value={blocksSpan(protectsFor, blockSecs)} testid="quote-for" />
        <div class="line-with-info">
          <FeeLine label="Cost" fee={cost * 1000} amount={s.cap * 1000} value={sat(cost)} parts={contractCost(range, s.cap, fee!, s.funded)} testid="quote-price" />
          <Info title="Interest" text={INTEREST_MEANS} />
        </div>
        <div class="line-with-info">
          <Line label="Reserve, stays yours" value={sat(range.reserve)} testid="contract-reserve" />
          <Info title="Reserve" text={RESERVE_MEANS} />
        </div>
        <Line label="Into your balance" value={sat(s.funded)} testid="contract-funded" />
        <div class="line-with-info">
          <Line label={s.bought ? "From your balance" : "Paid with"} value={s.bought ? sat(s.value) : `${sat(s.value)} onchain`} testid="contract-paid-with" />
          <Info title="What pays for it" text={paidWith(s, hub, cost, range.reserve)} />
        </div>
        {warned ? <ExitLine blocks={q.exit_blocks} blockSecs={blockSecs} /> : null}
      </div>
      <div class="choose-more" data-testid="contract-more">
        <More>
          {lasting ? Lasting : null}
          <Line label="The hub's part" value={sat(s.cap - s.funded)} testid="contract-hub-part" />
          <Line label="Opening fee" value={sat(fee!.opening)} testid="contract-opening-fee" />
          <Line label="Interest" value={`${sat(fee!.interest)} · ${percent(range.ppm_year)} a year of ${digits(s.cap - s.funded)}`} testid="contract-interest" />
          {s.funded > 0 && (range.ppm_year_funded > 0 || fee!.interest_funded > 0) ? (
            <Line label="Interest on yours" value={`${sat(fee!.interest_funded)} · ${percent(range.ppm_year_funded)} a year`} testid="contract-interest-funded" />
          ) : null}
          {room ? (
            <label class="slider">
              <span class="slider-label">{PROTECTED_AMOUNT}</span>
              <input
                type="range"
                min={s.low}
                max={s.high}
                step={1}
                value={Math.min(Math.max(chosenCap ?? s.cap, s.low), s.high)}
                onInput={(e) => setChosenCap(capAt(Number(e.currentTarget.value), s.low, s.high))}
                data-testid="contract-cap"
              />
            </label>
          ) : null}
          {s.bought ? (
            <>
              <Toggle title="Use less of your balance" on={less} sub={USE_LESS} set={setLess} testid="contract-use-less" />
              {props.cashOut ? <Button label={`Cash out ${sat(s.value)} to yourself instead`} kind="quiet" onClick={() => props.cashOut!(s.value)} testid="cash-out-first" /> : null}
            </>
          ) : null}
          {payers.length > 1 ? (
            <div class="coins">
              <span class="slider-label">Paid with</span>
              <div class="chips">
                {payers.map((c) => (
                  <button key={c.outpoint} class={c.outpoint === coin?.outpoint ? "coin-chip on" : "coin-chip"} aria-pressed={c.outpoint === coin?.outpoint} onClick={() => setChosenCoin(c.outpoint)} data-testid="contract-coin">
                    {sat(c.value)}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
          {warned ? null : <ExitLine blocks={q.exit_blocks} blockSecs={blockSecs} />}
          <Line label="Takes" value={`${SETUP_TAKES} · ${(q.download / 1_000_000).toFixed(1)} MB`} />
        </More>
      </div>
      {core.caps.watchesClosed ? (
        <p class="hint" data-testid="contract-duty">
          {duty(dayOf(now + protectsFor * blockSecs, now))}
        </p>
      ) : (
        // Nothing here watches a closed app: the vault ends on its own if it is not opened before its end.
        <p class="notice warn unwatched" data-testid="contract-unwatched">
          {unwatchedSays(protectsFor, height, blockSecs, now, core.kind === "web")}
        </p>
      )}
      {q.mock ? (
        <p class="hint error" data-testid="worth">
          {MOCK}
        </p>
      ) : null}
      {refused ? (
        <>
          <p class="hint error" data-testid="contract-problem">
            {BOUGHT_BY} {refused.why}
          </p>
          {smaller && smaller.value < s.value ? (
            <Button label={`Move out only ${sat(smaller.value)} instead`} kind="quiet" onClick={() => setLess(true)} testid="contract-less" />
          ) : (
            <Say text={RECEIVE_INSTEAD} />
          )}
        </>
      ) : null}
      {props.problem}
      <div class="choose-actions">
        {s.bought ? (
          props.payWithNotes ? (
            <Button label={props.asking ? "Asking…" : `${verb} for ${sat(cost)}`} disabled={props.asking} onClick={() => props.payWithNotes!(s.cap, blocks, s.value)} testid="pay-with-notes" />
          ) : null
        ) : (
          <>
            <Button label={`${verb} for ${sat(cost)}`} onClick={() => (s.coin ? props.open({ cap: s.cap, blocks, coin: s.coin.outpoint }, price) : undefined)} testid="protect" />
            {props.ready ? null : (
              <p class="hint" data-testid="protect-waits">
                {OPENS_ONCE_CAUGHT_UP}
              </p>
            )}
          </>
        )}
        {declineButton}
      </div>
    </div>
  );
}

/** Protection of terms chosen, in a sheet (Choose.kt `ChooseSheet`). */
export function ChooseSheet(props: ChoosingProps & { title: string; dismiss: () => void; busy?: boolean }) {
  const { title, dismiss, busy, ...rest } = props;
  return (
    <Sheet title={title} close={dismiss} busy={busy}>
      <Choosing {...rest} />
    </Sheet>
  );
}

/**
 * The protection offered for what was paid on Bitcoin (Choose.kt `Offered`,
 * `OfferSheet`): a coin onchain added to the balance, protected, once
 * accepted, or declined so it is not offered unasked again. None if no coin
 * is taken whole by a vault within its hub's range. Opened for one `coin`
 * (from its sheet) it is not unasked, so it is only closed, never declined.
 */
export function OfferSheet(props: { q: ContractQuote; verb?: string; coin?: string; close: () => void; failed?: (why: string | null) => void }) {
  const { q } = props;
  const core = useCore();
  const router = useRouter();
  const caught = useCaughtUp();
  const holdings = useAnswer<Holding[]>("holdings");
  const contracts = useAnswer<Contract[]>("contracts");
  const [, decline] = useDeclined();
  const act = useAction();
  const [askStorage, storageSheet] = useStorageAsk();
  const range = q.range;
  const fits = useFitting(q);
  const said = act.failure ? openFailure(act.failure.message) : null;
  if (!range || !fits || fits.length === 0) return null;
  const name = shortHost(q.hub);
  const cover = hubCover(q.hub, holdings?.find((h) => h.hub.replace(/\/+$/, "") === q.hub.replace(/\/+$/, "")), contracts ?? [], []);
  return (
    <>
    <ChooseSheet
      title="Open a contract with it"
      dismiss={props.close}
      q={q}
      range={range}
      coins={q.coins}
      ready={caught}
      cover={cover}
      hub={name}
      verb={props.verb ?? "Add"}
      coin={props.coin}
      intent={keptIntent()}
      chooseIntent={keepIntent}
      open={async (chosen, price) => {
        const opening = openingOf(q, price, chosen);
        // A refusal is told to the page behind as it comes, which keeps it (Android's `openFailed`) with what to do about it.
        const refusing = (e: unknown): never => {
          props.failed?.(openFailure(failureOf(e).message));
          throw e;
        };
        props.failed?.(null);
        if ((await act.run(() => openVault(core, askStorage, opening.call, opening.args).catch(refusing))) !== undefined) {
          props.close();
          router.push({ page: "vaults" });
        }
      }}
      problem={act.failure ? <Problem title="Couldn't open it" failure={{ ...act.failure, message: said ?? act.failure.message }} /> : null}
      decline={
        props.coin
          ? undefined
          : () => {
              decline(q);
              props.close();
            }
      }
    />
    {storageSheet}
    </>
  );
}
