// Vaults (desktop): setting one up, funding it, how it protects, closing it
// and forcing it closed, the exits and the consent they need, and the
// recoveries that claim for them. After Android's Protect.kt, Funding.kt,
// Coverage.kt and Setup.kt; the words are Android's.

import { useEffect, useRef, useState } from "preact/hooks";
import { useAction } from "./action";
import { feelConfirm } from "./feel";
import { pokeAnswers, useAnswer, useCore, useHostState } from "./app";
import { MOCK, NO_RANGE, SETUP_TAKES, offerDeclined, openingOf, type Refused } from "./choose-logic";
import { ChooseSheet, OfferSheet, keepIntent, keptIntent, useDeclined, useFitting } from "./choose";
import { failureOf } from "./core";
import { ExplorerLink } from "./explorer";
import type { IconName } from "./icons";
import { digits, host, msat, msatGroup, sat, share, shortHost } from "./format";
import { MoveCoinSheet } from "./move-in";
import { keyOf } from "./everyday";
import { Button, Copy, Entry, Field, Group, Info, Line, More, Notice, Problem, Qr, Say, Sheet, Step, StepCard, StepRow, Toggle, TopBar, Waited } from "./parts";
import { Trail, useTrail } from "./trail";
import { behindBitcoin, openingHub, totalMsat } from "./home-logic";
import { FirstCatchUp } from "./catching-up";
import { KeepOpenBanner } from "./keep-open";
import { openVault, useStorageAsk } from "./storage-banner";
import { AddHub } from "./setup";
import { openBefore, settingUpSays, unwatchedDetail } from "./keep-open-logic";
import { NO_WORDS, WORDS_NOT_VAULT } from "./backup-says";
import { pageStore, readUnprotectedDismissed, useAdvanced } from "./prefs";
import { useRouter } from "./router";
import { Phrase } from "./settings-backup";
import { PreparingHelp } from "./preparing-help";
import { ONCHAIN_SUB } from "./receive-logic";
import { bitcoinLink, explorerAddressLink, explorerLink, sendSub } from "./send-logic";
import {
  FIRST_DEPOSIT,
  FUND_SEND,
  HUB_NO_ROOM,
  NOTES_UNRECEIVED,
  NOTHING_TO_SEND,
  SETUP_STEPS,
  atBlock,
  balanceHub,
  blockSeconds,
  carriedOn,
  blocksSpan,
  CASH_OUT_WHEN,
  checkInHours,
  CLOSE_WHEN,
  RESTORED_CLOSE_SAYS,
  closeFailure,
  endedSays,
  CLOSE_CHANGED_SAYS,
  CLOSE_PREVIEWING,
  CLOSE_SIGNED_SAYS,
  closeCombines,
  closeGets,
  closeKeeps,
  closeMeans,
  cover,
  renewal,
  costOf,
  OUTPUT_MEANS,
  depositSplit,
  exitNeedsYou,
  exitSays,
  forceFeeWarnings,
  forcing,
  publishWindow,
  publishWindowSays,
  fundingStage,
  hasVault,
  heldSub,
  coinWaiting,
  hubCover,
  liveRoom,
  ROOMY,
  isLive,
  notesPending,
  markOf,
  notOffered,
  safetyStatus,
  sameHub,
  shownContract,
  splitFraction,
  setupSays,
  openingBar,
  stepNumber,
  contractTimeLeft,
  stepDetail,
  stepTitle,
  suggestProtecting,
  transferred,
  quietStep,
  vaultStep,
  ALREADY_SENT,
  CHECKING,
  asRow,
  fundSays,
  fundTitle,
  type FundingStage,
  type Next,
} from "./vault-logic";
import { ContractFlowPicture, depositFlow } from "./contract-flow";
import type {
  Balance,
  ClosePreview,
  Code,
  Contract,
  ContractInspection,
  ContractOffer,
  ContractQuote,
  ContractSafety,
  DisputeTrial,
  ExitConsent,
  Failure,
  ForceCloseFees,
  Holding,
  Hub,
  Notes,
  PaidContractQuote,
  Recovery,
  SendableCoin,
} from "./types";

const VAULT_MEANS = "A contract locks bitcoin onchain beside yours at a hub. If the hub ever stops, the app claims what you hold there from it, up to what the contract covers.";
const USE_BALANCE_SAYS = "Pay for your contract from your balance: no deposit needed. A swap provider turns part of it into the contract's coin, and the contract opens on it by itself.";
/** What the claim limit is, beside the pool (Protect.kt `CLAIM_MEANS`). */
const CLAIM_MEANS = "The most a recovery claims, inside the pool, not extra bitcoin. The recovery outcome decides how the pool and reserves are paid.";
const lockMeans = (reserve: number): string =>
  `The bitcoin your contract locks onchain, mostly the hub's. The payout pool is what a recovery can pay your notes from, up to the contract's cap. ${reserve > 0 ? "Your reserve pays a recovery's Bitcoin fees and otherwise comes back to you." : "You have no reserve in it: a recovery's Bitcoin fees are paid from your own onchain coins."} The hub's reserve is yours too if the hub answers a recovery and fails to back its answer.`;

/** Said under the lock of a contract that holds no reserve of hers: what pays a forced close instead. */
const NO_RESERVE_SAYS = "You have no reserve in this contract: a forced close is paid from your own onchain coins, and Licash won't start one without them.";

/** The chain's height as far as the wallet says (0 while unknown). */
export function useHeight(): number {
  return useHostState()?.scan?.height ?? 0;
}

/** Home's next step about vaults, from what the wallet answers; null when none or not asked yet. */
export function useVaultStep(): Next | null {
  const core = useCore();
  const height = useHeight();
  const balance = useAnswer<Balance>("balance");
  const contracts = useAnswer<Contract[]>("contracts");
  const hubs = useAnswer<Hub[]>("hubs");
  const holdings = useAnswer<Holding[]>("holdings");
  const notes = useAnswer<Notes[]>("notes");
  const offer = useAnswer<ContractOffer | null>("contract_offer");
  // The coin the offer last answered for: until it is the balance's, the offer is of another coin (Engine.kt `offerLooked`).
  const [offerLooked, setOfferLooked] = useState<number | null>(null);
  const onchainNow = balance?.onchain ?? null;
  useEffect(() => {
    if (offer) setOfferLooked(onchainNow);
  }, [offer]);
  const [declined] = useDeclined();
  // A wallet made here whose words were never shown (the host's `words_due`): none asked of one that cannot say.
  const wordsDue = useAnswer<boolean>("words_due");
  // None of a core that cannot say, nor of one still asked.
  const wordless = useAnswer<boolean>("has_words") === false;
  const host = useHostState();
  const coming = (host?.incoming.length ?? 0) > 0;
  // Asked again as the wallet first looks at Bitcoin (its scan starts at the birthday), as Settings reads it; a core that cannot say is none.
  const looked = useHostState()?.scan?.from;
  const birthdayDue = useAnswer<boolean>("birthday_due", undefined, looked);
  const birthday = useAnswer<number | null>("birthday", undefined, looked);
  if (!core.caps.vaults || !balance) return null;
  // Not told yet which vaults there are: only what is onchain can be said.
  if (!contracts || !hubs) return coinWaiting(balance) > 0 ? { type: "onchain", coin: coinWaiting(balance), why: null } : null;
  const why = offer?.type === "not_offered" ? offer.why : null;
  let protect: Extract<Next, { type: "protect" }> | null = null;
  for (const hub of hubs) {
    const c = hubCover(hub.url, holdings?.find((h) => h.hub === hub.url), contracts, notes ?? []);
    if (suggestProtecting(c, hub, readUnprotectedDismissed(pageStore(), hub.url))) {
      protect = { type: "protect", hub: hub.url, missing: c.exposed, first: !hasVault(contracts) };
      break;
    }
  }
  // An offer declined is not offered again unasked (NextStep.kt).
  const offered = offer?.type === "quoted" && !offerDeclined(offer.quote, declined);
  // What the live contracts have room for is moved to Licash, not given a contract (NextStep.kt `roomFor`).
  const room = liveRoom(contracts, holdings ?? []);
  const step = vaultStep({ contracts, balance, offered, why, height, protect, backup: wordsDue === true && totalMsat(balance) > 0, wordless, opening: openingHub(contracts) !== null, room, looking: offerLooked !== balance.onchain });
  if (step) return step;
  // The birthday, if it is still to be written down; else, with no vault yet and nothing held, Home guides the first funding.
  const fund = hubs.some((h) => h.contracts) && !hasVault(contracts) && balance.notes_msat === 0 && balance.onchain === 0;
  const behind = behindBitcoin({ connections: host?.connections ?? [], scan: host?.scan ?? null });
  return quietStep({ fund, coming, behind, opening: openingHub(contracts) !== null, birthday: { due: birthdayDue === true, block: birthday } });
}

/** What a step says: its title, a line under it and its button (NextStep.kt `stepWords`). */
export function stepWords(next: Next): { title: string; line: string; action: string } {
  switch (next.type) {
    case "fund":
      if (next.behind && !next.coming) return { title: CHECKING, line: ALREADY_SENT, action: "Show address" };
      // Where the funding stands, as Android's setup card says it (Funding.kt `setupWords`): the stages a card with nothing held yet can be at.
      return { title: "Set up your contract", line: next.coming ? "Your bitcoin is on its way." : "Send bitcoin to open it. It protects what you hold.", action: "Continue" };
    case "confirm":
      return { title: "Your bitcoin arrived", line: "Open a contract with it to use it in Licash.", action: "Review" };
    case "onchain":
      return { title: `${sat(next.coin)} not in Licash yet`, line: next.roomy ? ROOMY : notOffered(next.why, shortHost), action: "Open a contract" };
    case "birthday":
      return {
        title: "Write down your wallet's birthday",
        line: `Block ${next.block.toLocaleString("en-US")}. A restore from your words looks for coins from there. Keep it with your words.`,
        action: "I wrote it down",
      };
    case "backup":
      return { title: "Back up your wallet", line: "Save your recovery words. Without them, a lost phone is lost money.", action: "Back up" };
    case "wordless":
      return { title: "Move to a new wallet", line: NO_WORDS, action: "Why" };
    case "renew":
      return { title: next.blocks === 0 ? `Renew your contract at ${shortHost(next.hub)} now` : `Renew your contract at ${shortHost(next.hub)} within ${blocksSpanOf(next.blocks)}`, line: "Open a new one so what you hold there stays protected.", action: "Renew" };
    case "protect":
      return {
        title: `${sat(next.missing)} at ${shortHost(next.hub)} not protected`,
        line: next.first ? "Open a contract paid from your balance: no deposit needed." : "Beyond your contract, you trust the hub.",
        action: "Protect",
      };
  }
}

const blocksSpanOf = (blocks: number) => blocksSpan(blocks);

/** The glyph of a step's card (Home.kt: the vault for the first funding and an offer, Bitcoin's sign, a key, a shield, one empty). */
export const stepIcon = (next: Next): IconName => ({ fund: "vault", confirm: "vault", onchain: "bitcoin", backup: "key", wordless: "key", birthday: "key", renew: "shield", protect: "shieldOff" } as const)[next.type];

/** Home's card for a vault step, its button going where the step says. */
export function VaultStepCard(props: { next: Next }) {
  const core = useCore();
  const router = useRouter();
  const offer = useAnswer<ContractOffer | null>("contract_offer");
  const [offering, setOffering] = useState(false);
  const [backingUp, setBackingUp] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  // The coins to move in, asked when the button is pressed (not kept asked: this card sits on pages shown while a contract is opened): the chooser of where and how (Home.kt `MoveCoinSheet`).
  const [coins, setCoins] = useState<SendableCoin[] | null>(null);
  const words = stepWords(props.next);
  // The birthday written down: the wallet forgets it was to be asked, and Home asks its answers again.
  const noted = async () => {
    setFailure(null);
    try {
      await core.call("birthday_noted");
      pokeAnswers();
    } catch (e) {
      setFailure(failureOf(e).message);
    }
  };
  if (props.next.type === "birthday") {
    return (
      <>
        <StepCard icon={stepIcon(props.next)} title={words.title} sub={words.line} testid="birthday-card">
          <Button label={words.action} onClick={noted} testid="birthday-noted" />
          <Button label="Show words" kind="quiet" onClick={() => setBackingUp(true)} testid="birthday-words" />
          {failure ? <Problem title="Couldn't save that" failure={failure} /> : null}
        </StepCard>
        {backingUp ? <Phrase close={() => (setBackingUp(false), pokeAnswers())} /> : null}
      </>
    );
  }
  // As Android's Home: the protection offered opens in a sheet over it; a vault to renew or to protect is its hub's page (the latter asking its cost at once).
  const go = async () => {
    const n = props.next;
    if (n.type === "fund") router.push({ page: "vaults", sub: "fund" });
    // Its coin to move, here; else its page lists what is onchain.
    else if (n.type === "onchain") {
      const found = core.caps.onchain ? await core.call<SendableCoin[]>("sendable_coins").catch(() => []) : [];
      if (found.length) setCoins(found);
      else router.push({ page: "money", sub: "onchain" });
    }
    else if (n.type === "confirm") setOffering(true);
    else if (n.type === "backup" || n.type === "wordless") setBackingUp(true);
    else if (n.type === "renew") router.push({ page: "money", sub: heldSub(n.hub) });
    else if (n.type === "protect") router.push({ page: "money", sub: heldSub(n.hub, true) });
  };
  return (
    <>
      {asRow(props.next) ? (
        <StepRow title={words.title} action={words.action} onClick={go} testid="next-step" />
      ) : (
        <StepCard icon={stepIcon(props.next)} title={words.title} sub={words.line} testid="next-step">
          <Button label={words.action} kind="quiet" onClick={go} testid="next-step-go" />
        </StepCard>
      )}
      {offering && offer?.type === "quoted" ? <OfferSheet q={offer.quote} toHub close={() => setOffering(false)} /> : null}
      {backingUp ? <Phrase close={() => setBackingUp(false)} /> : null}
      {coins ? (
        <MoveCoinSheet
          coins={coins}
          close={() => setCoins(null)}
          moved={(activity) => {
            setCoins(null);
            router.push({ page: "details", sub: keyOf(activity) });
          }}
        />
      ) : null}
    </>
  );
}

// ---- The page ----

export function Vaults() {
  const router = useRouter();
  const sub = router.route.sub;
  if (sub === "fund" || sub === FUND_SEND) return <Fund hint={sub === FUND_SEND ? NOTHING_TO_SEND : null} />;
  if (sub === "protect") return <Protect />;
  return (
    <main class="page" data-testid="vaults">
      <TopBar title="Contracts" back={() => router.pop()}>
        <Info title="Contracts" text={VAULT_MEANS} />
      </TopBar>
      <KeepOpenBanner />
      <VaultCards />
      <Group>
        <Entry title="Open a contract" sub="Protect what a hub holds for you" icon="shield" onClick={() => router.push({ page: "vaults", sub: "protect" })} testid="open-vault" />
      </Group>
      <Exits />
    </main>
  );
}

// ---- Cards ----

/** The vaults, one card each, those protecting first; nothing while there are none. */
export function VaultCards(props: { hub?: string } = {}) {
  const all = useAnswer<Contract[]>("contracts");
  const recoveries = useAnswer<Recovery[]>("recoveries");
  const [advanced] = useAdvanced();
  const now = Date.now() / 1000;
  // One closed with its hub still shows while its fold is awaited; the rest of the ended only in advanced mode (MoneyHub.kt).
  const wanted = (c: Contract) => (!props.hub || sameHub(c.hub, props.hub)) && (advanced || shownContract(c, now) || (recoveries ?? []).some((r) => r.id === c.id && carriedOn(r)));
  const contracts = all ? all.filter(wanted) : all;
  if (!contracts) return null;
  // Of one hub, as its page shows them: none, nothing said.
  if (props.hub && !contracts.length) return null;
  const order = (c: Contract) => (isLive(c) ? 0 : c.state.type === "ending" ? 1 : 2);
  const shown = [...contracts].sort((a, b) => order(a) - order(b) || b.created_at - a.created_at);
  if (!shown.length) {
    return (
      <Group title="Your contracts">
        <p class="empty" data-testid="no-vaults">No contracts yet</p>
      </Group>
    );
  }
  return (
    <Group title="Your contracts">
      {shown.map((c) => (
        <VaultCard key={c.id} c={c} recovery={recoveries?.find((r) => r.id === c.id) ?? null} />
      ))}
    </Group>
  );
}

type Sheets = "end" | "force" | "allow" | "giveup" | null;

/** A vault in a row, how much it covers, how long it has left and where it stands; a tap unfolds the rest. */
function VaultCard(props: { c: Contract; recovery: Recovery | null }) {
  const { c, recovery } = props;
  const state = useHostState();
  const [advanced] = useAdvanced();
  const height = useHeight();
  const secs = blockSeconds(state?.network ?? null);
  const [open, setOpen] = useState(false);
  const [sheet, setSheet] = useState<Sheets>(null);
  const [planning, setPlanning] = useState(false);
  const here = cover(c, height, secs);
  const holdings = useAnswer<Holding[]>("holdings");
  const heldSat = Math.floor((holdings?.find((h) => h.hub === c.hub)?.available_msat ?? 0) / 1000);
  const forced = props.recovery ? forcing(props.recovery, height, secs) : null;
  const closing = recovery?.stage === "folding";
  const step = c.step && (c.seconds_left ?? 0) > 0 ? c.step : null;
  const left = step ? contractTimeLeft(c) : null;
  const plan = useAnswer<ContractSafety>("contract_safety", { id: c.id }, open && !recovery ? 1 : 0);
  // Where nothing watches the vault closed: when to open the app, once its deadline is near and she has not let it be exited.
  const core = useCore();
  const consent = useAnswer<ExitConsent | null>("exit_consent", undefined, state?.revision);
  const unwatched = !core.caps.watchesClosed;
  const router = useRouter();
  const before = !core.caps.watchesClosed && here.held && !recovery ? openBefore(plan, height, secs, Date.now() / 1000, consent !== null) : null;
  const details = useAnswer<ContractInspection>("contract_inspection", { id: c.id }, open ? 1 : 0);
  const tone = forced ? (forced.failed ? "error" : "tertiary") : here.failed ? "error" : here.on ? "primary" : "muted";
  const cost = costOf(c);
  // The amounts of this card, read against each other: all to the same decimals (a row not shown holds none; Protect.kt `Unfolded`).
  const said = msatGroup([here.on ? c.covers_msat : 0, (cost ? cost.cost : c.price) * 1000, (cost?.reserve ?? 0) * 1000]) as [string, string, string];
  // Its blocks, in advanced mode alone: when it is to be renewed by and protects until (Protect.kt `Unfolded`).
  const until = advanced ? atBlock(c.protects_until, height, secs, Date.now() / 1000) : null;
  const renewBy = advanced && here.on ? atBlock(renewal(c), height, secs, Date.now() / 1000) : null;
  return (
    <div class="vault" data-testid="contract">
      <button class="vault-head" onClick={() => setOpen(!open)} aria-expanded={open} data-testid="contract-toggle">
        <span class={`vault-mark ${tone}`} aria-hidden="true">
          <svg viewBox="0 0 24 24" width="20" height="20" fill="currentColor">
            <path d="M12 2 4 5v6c0 5 3.4 9.4 8 11 4.6-1.6 8-6 8-11V5l-8-3z" opacity={here.on || forced ? 1 : 0.45} />
          </svg>
        </span>
        <span class="entry-text">
          <span class="entry-title">Up to {sat(c.cap)}</span>
          {(closing ? null : (forced?.says ?? left ?? here.left)) ? (
            <span class="entry-sub wrap" data-testid={step ? "contract-step" : undefined}>
              {forced?.says ?? left ?? here.left}
            </span>
          ) : null}
          {advanced && !forced && step ? (
            <span class="entry-sub wrap" data-testid="contract-waits">
              {setupSays(step)}
            </span>
          ) : null}
          {advanced && c.transfer && !forced && step ? (
            <span class="entry-sub wrap" data-testid="contract-transfer">
              {transferred(c.transfer, step?.type === "preparing")}
            </span>
          ) : null}
        </span>
        <span class={`vault-state ${tone}`} data-testid="contract-state">
          {forced?.stands ?? here.stands}
        </span>
      </button>
      {closing && forced?.says ? (
        <p class="vault-note" data-testid="contract-closing">
          {forced.says}
        </p>
      ) : null}
      {!recovery && here.held && c.state.type !== "ending" ? (
        <>
          {notesPending(c) ? (
            <p class="hint vault-note" data-testid="close-waits">
              {NOTES_UNRECEIVED}
            </p>
          ) : null}
          <div class="vault-actions vault-foot">
            <Button label="Close contract" kind="quiet" small disabled={notesPending(c)} onClick={() => setSheet("end")} testid="close-contract" />
          </div>
        </>
      ) : null}
      {step ? <progress class="bar" value={openingBar(c)} max={1} aria-label="Setting up" /> : null}
      {step && !forced ? <PreparingHelp id={c.id} step={c.step} /> : null}
      {step && !forced && unwatched ? <Notice {...settingUpSays(core.kind === "web")} testid="setting-up-open" /> : null}
      {before ? (
        <p class="hint error vault-note" data-testid="open-before">
          {before}
        </p>
      ) : null}
      {here.runs && !recovery && c.mock ? (
        <p class="hint error" data-testid="worth">
          {MOCK}
        </p>
      ) : null}
      {open ? (
        <div class="vault-body">
          {recovery ? (
            <Forced r={recovery} reserve={c.reserve} advanced={advanced} height={height} secs={secs} sheet={(s) => setSheet(s)} />
          ) : (
            <>
              {c.state.type === "failed" ? <Line label="Why" value={c.state.reason} /> : null}
              {here.on ? <Line label="Covers now" value={said[0]} testid="covers" /> : null}
              {!here.failed ? (
                cost ? (
                  <>
                    <Line label="Cost" value={said[1]} quiet={share(cost.cost * 1000, c.cap * 1000) ?? undefined} testid="contract-cost" />
                    {cost.reserve > 0 ? <Line label="Reserve, stays yours" value={said[2]} testid="contract-reserve" /> : null}
                  </>
                ) : (
                  <Line label="Paid" value={said[1]} testid="contract-paid" />
                )
              ) : null}
              {c.funded > 0 && !here.failed ? <Line label="You funded" value={`${sat(c.funded)} · ${c.funded_received ? "in your balance" : "on its way"}`} testid="contract-funded" /> : null}
              {unwatched && here.held ? (
                <Notice {...unwatchedDetail(plan, height, secs, Date.now() / 1000, core.kind === "web", advanced, c.reserve)} testid="vault-unwatched">
                  <p>{WORDS_NOT_VAULT}</p>
                  <Button label="About backups" kind="quiet" small onClick={() => router.push({ page: "settings", sub: "backup" })} testid="vault-backup-link" />
                </Notice>
              ) : null}
              {renewBy ? <Line label="Renew by" value={renewBy} /> : null}
              {until ? <Line label="Protects until" value={until} /> : null}
              {advanced && here.ends ? <Line label="Ends by itself in" value={here.ends} /> : null}
              {here.held && plan ? (
                <>
                  <Line label="Come back by" value={safetyStatus(plan, height, secs, Date.now() / 1000, advanced)} testid="planning" />
                  <button class="link" onClick={() => setPlanning(true)} data-testid="planning-more">
                    About coming back
                  </button>
                </>
              ) : null}
              {advanced ? (
                <>
                  <Line label="Paid from" value={`A coin of ${sat(c.paid_from)}`} />
                  <Line label="Closes at" value={atBlock(c.closes_at, height, secs, Date.now() / 1000)} />
                  {c.funding ? <Copy compact label="Funding" text={c.funding} testid="contract-funding" /> : null}
                </>
              ) : null}
              <Copy compact label="Contract id" text={c.id} testid="contract-id" />
              {c.state.type === "ending" ? (
                <p class="hint" data-testid="ended-says">
                  {endedSays(heldSat)}
                </p>
              ) : here.held && advanced && here.on ? (
                <div class="vault-actions">
                  <Button label="Force close contract" kind="danger" small onClick={() => setSheet("force")} testid="force-close" />
                </div>
              ) : null}
            </>
          )}
          {details ? <Layout info={details} ended={!(here.held || here.runs)} /> : null}
        </div>
      ) : null}
      {sheet === "end" ? <EndSheet c={c} height={height} secs={secs} close={() => setSheet(null)} /> : null}
      {sheet === "force" ? <ForceSheet c={c} close={() => setSheet(null)} /> : null}
      {sheet === "allow" && recovery ? <AllowFeeSheet r={recovery} reserve={c.reserve} height={height} secs={secs} close={() => setSheet(null)} /> : null}
      {sheet === "giveup" && recovery ? <GiveUpSheet r={recovery} close={() => setSheet(null)} /> : null}
      {planning && plan ? (
        <Sheet title="Come back by" close={() => setPlanning(false)}>
          <Line label="Your exit margin" value={blocksSpan(plan.exit_margin, secs)} />
          <Line label="During a forced close" value={`Come online at least every ${checkInHours(plan.challenge_window, secs)} hours`} />
          <Say text={`A guide, not a promise. Come back earlier to leave time for confirmation. Stay online: the wallet checks the hub's proof and must challenge a bad one within ${blocksSpan(plan.challenge_window, secs)}.`} />
        </Sheet>
      ) : null}
    </div>
  );
}

/** A vault's lock and the rest of what was signed; once `ended`, as it was. */
function Layout(props: { info: ContractInspection; ended: boolean }) {
  const { info } = props;
  const network = useHostState()?.network ?? null;
  const link = explorerAddressLink(network, info.address);
  const [technical, setTechnical] = useState(false);
  const parts = [
    ["Payout pool", info.payout_pool, "pool"],
    ["Your reserve", info.holder_reserve, "mine"],
    ["Hub reserve", info.hub_reserve, "hub"],
  ] as const;
  const largest = Math.max(...parts.map(([, amount]) => amount));
  const lock = (
    <>
      <div class="line">
        <span class="label">
          {props.ended ? "Was locked onchain" : "Locked onchain"} <Info title="Locked onchain" text={lockMeans(info.holder_reserve)} />
        </span>
        <span class="value" data-testid="contract-locked">
          {sat(info.locked)}
        </span>
      </div>
      {/* One bar each, each sized against the largest: told apart by color and by a name, never one bar of three. */}
      <div class="split" data-testid="contract-split" role="group" aria-label="How the lock splits">
        {parts.map(([label, amount, tone]) => (
          <div key={label} class="split-item">
            <div class="split-row">
              <span class={`split-dot split-${tone}`} aria-hidden="true" />
              <span class="split-label">{label}</span>
              <span class="split-amount">{sat(amount)}</span>
            </div>
            <div class="split-track">
              <span class={`split-part split-${tone}`} data-testid={`contract-split-${tone}`} style={{ width: `${splitFraction(amount, largest) * 100}%` }} />
            </div>
          </div>
        ))}
      </div>
      {info.holder_reserve === 0 ? <Say text={NO_RESERVE_SAYS} /> : null}
      {info.claim_limit < info.payout_pool ? (
        <div class="line">
          <span class="label">
            Maximum claim <Info title="Maximum claim" text={CLAIM_MEANS} />
          </span>
          <span class="value" data-testid="contract-claim-limit">
            {sat(info.claim_limit)}
          </span>
        </div>
      ) : null}
    </>
  );
  return (
    <>
      {props.ended ? null : lock}
      {link ? <ExplorerLink label="View contract onchain" url={link} testid="contract-explorer" /> : null}
      <button class="link" onClick={() => setTechnical(!technical)} data-testid="contract-technical">
        {technical ? "Hide technical details" : "Technical details"}
      </button>
      {technical ? (
        <>
          {props.ended ? lock : null}
          <Line label="Type" value="Native corrected" />
          <Line label="Graph version" value={digits(info.graph_version)} />
          <Line label="Claim note limit" value={digits(info.note_limit)} />
          <Copy compact full label="Keyset" text={info.keyset} testid="contract-keyset" />
          <Copy compact full label="Hub program" text={info.program} testid="contract-program" />
          {info.payout_unit ? (
            <>
              <Line label="Payout unit" value={sat(info.payout_unit)} testid="contract-unit" />
              <Line
                label={
                  <>
                    Smallest dispute output <Info title="Smallest dispute output" text={OUTPUT_MEANS} />
                  </>
                }
                value={sat(info.smallest_output ?? 0)}
                testid="contract-smallest-output"
              />
              {info.extra_output ? <Line label="Extra output" value={sat(info.extra_output)} testid="contract-extra-output" /> : null}
            </>
          ) : null}
          <Copy compact full label="Address" text={info.address} testid="contract-address" />
        </>
      ) : null}
    </>
  );
}

/** A vault forced closed, unfolded: what it claimed, the steps it takes, what stopped it, giving it up, a higher fee. */
function Forced(props: { r: Recovery; reserve: number | null; advanced: boolean; height: number; secs: number; sheet: (s: Sheets) => void }) {
  const { r } = props;
  const plain = forcing(r, props.height, props.secs);
  const steps = r.steps.length > 0;
  const restored = r.error?.startsWith("Restored backup:") ?? false;
  return (
    <>
      {steps ? null : <Line label="Claimed" value={sat(r.claimed)} testid="recovery-claimed" />}
      {r.corrected !== null ? (
        <>
          <Line label="Owed, the hub says" value={sat(r.corrected)} testid="recovery-corrected" />
          <Say text={props.reserve === 0 ? "Before Bitcoin fees." : "Before reserves and Bitcoin fees."} />
        </>
      ) : null}
      {r.received !== null ? (
        <>
          <Line label="Back onchain" value={sat(r.received)} testid="recovery-received" />
          <Say text={props.reserve === 0 ? "Your claim, after Bitcoin fees." : "Your claim with your reserve, after Bitcoin fees."} />
        </>
      ) : null}
      {r.fee_capped ? (
        <>
          <Line label="Stopped by" value={props.reserve === 0 ? "The fee it is set to pay" : "The fee its reserve pays"} testid="recovery-fee-capped" />
          {props.advanced && r.error ? <Say text={r.error} /> : null}
        </>
      ) : r.error ? (
        <Line label="Stopped by" value={r.error} />
      ) : null}
      <Copy compact label="Contract id" text={r.id} testid="contract-id" />
      {steps ? <RecoverySteps r={r} height={props.height} secs={props.secs} /> : <ForcedRows r={r} advanced={props.advanced} height={props.height} secs={props.secs} />}
      <div class="vault-actions">
        {restored ? <Button label="Continue closing" kind="danger" small onClick={() => props.sheet("force")} testid="continue-recovery" /> : null}
        {r.fee_capped ? <Button label="Allow a higher fee" kind="quiet" small onClick={() => props.sheet("allow")} testid="allow-publication-fee" /> : null}
        {plain.revocable ? <Button label="Cancel closing" kind="danger" small onClick={() => props.sheet("giveup")} testid="give-up-recovery" /> : null}
      </div>
    </>
  );
}

/**
 * The path a recovery takes, as the core lists it: not reordered, nothing
 * inferred here. "Hub's time left to prove" is not repeated: the step it
 * waits on says the block it must be by.
 */
function RecoverySteps(props: { r: Recovery; height: number; secs: number }) {
  const { r } = props;
  const network = useHostState()?.network ?? null;
  const now = Date.now() / 1000;
  return (
    <div class="timeline" data-testid="recovery-steps">
      {r.steps.map((step, i) => {
        const link = step.txid ? explorerLink(network, step.txid) : null;
        return (
          <Step key={`${step.kind}-${i}`} mark={step.mark} title={stepTitle(step.kind, step.mark === "done")} detail={stepDetail(step, props.height, props.secs, now, r.proved) || undefined} last={i === r.steps.length - 1}>
            {step.txid ? <Copy compact label="Tx" text={step.txid} testid="recovery-step-txid" /> : null}
            {link ? <ExplorerLink label="View onchain" url={link} testid="recovery-step-explorer" /> : null}
          </Step>
        );
      })}
    </div>
  );
}

/** What a host older than the steps tells of a forced close: its stage's transactions and blocks (advanced). */
function ForcedRows(props: { r: Recovery; advanced: boolean; height: number; secs: number }) {
  const { r } = props;
  const short = (v: string | null) => (v ? <span class="mono">{v.slice(0, 16)}…</span> : null);
  return (
    <>
      {r.stage === "answered" && props.height > 0 && r.deadline !== null ? <Line label="Hub's time left to prove" value={`${Math.max(0, r.deadline - props.height)} blocks`} /> : null}
      {props.advanced ? (
        <>
          {r.next_at !== null ? <Line label="Next step at" value={atBlock(r.next_at, props.height, props.secs, Date.now() / 1000)} /> : null}
          {r.request ? <Line label="Request" value={short(r.request)} /> : null}
          {r.publication ? <Line label="Claim" value={short(r.publication)} /> : null}
          {r.timeout ? <Line label="Payback" value={short(r.timeout)} /> : null}
          {r.response ? <Line label="Hub's answer" value={short(r.response)} /> : null}
          {r.deadline !== null ? <Line label="Hub proves by" value={atBlock(r.deadline, props.height, props.secs, Date.now() / 1000)} /> : null}
          {r.assertion ? <Line label="Hub's proof" value={short(r.assertion)} /> : null}
          {/* On a timeout, its payback is its payout: said once. */}
          {r.payout && r.payout !== r.timeout ? <Line label="Payout" value={short(r.payout)} /> : null}
          {r.sweep ? <Line label="Sweep" value={short(r.sweep)} /> : null}
          {r.fold ? <Line label="Fold" value={short(r.fold)} /> : null}
        </>
      ) : null}
    </>
  );
}

// ---- Sheets ----

/** Closing a vault early with its hub: what you hold there, up to what it covers, comes to you onchain. */
function EndSheet(props: { c: Contract; height: number; secs: number; close: () => void }) {
  const { c } = props;
  const core = useCore();
  const router = useRouter();
  const holdings = useAnswer<Holding[]>("holdings");
  const { failure, run } = useAction();
  // The close goes on without this sheet (the call is the core's), so it may be left (Protect.kt `EndSheet`).
  const [closing, setClosing] = useState(false);
  const message = failure ? closeFailure(failure.message) : null;
  const restored = message === RESTORED_CLOSE_SAYS;
  const state = useHostState();
  const [shown, setShown] = useState<{ preview: ClosePreview | null; failed: Failure | null }>({ preview: null, failed: null });
  useEffect(() => {
    if (!state?.open || closing) return;
    let live = true;
    core.call<ClosePreview>("close_preview", { id: c.id }).then(
      (preview) => live && setShown({ preview, failed: null }),
      (e) => live && setShown({ preview: null, failed: failureOf(e) }),
    );
    return () => {
      live = false;
    };
  }, [core, c.id, state?.open, state?.revision, closing]);
  const { preview, failed } = shown;
  const held = Math.floor(((holdings?.find((h) => h.hub === c.hub)?.available_msat ?? 0) / 1000));
  const ends = cover(c, props.height, props.secs).ends;
  const name = shortHost(c.hub);
  return (
    <Sheet title={`Close contract with ${name}`} close={props.close}>
      {preview ? (
        <div class="say-row">
          <span class="say">{closeGets(preview.claimed)}</span>
          <Info title="Closing" text={closeMeans(name, c.cap, preview.claimed, ends)} />
        </div>
      ) : failed ? (
        <Problem title="Couldn't work out what closing pays" failure={failed} />
      ) : (
        <Say text={CLOSE_PREVIEWING} />
      )}
      {preview && preview.consolidation_fee_msat !== null ? <Say text={closeCombines(preview.consolidation_fee_msat)} /> : null}
      {preview && preview.kept_msat >= 1000 ? <Say text={closeKeeps(preview.kept_msat, name)} /> : null}
      {preview?.pinned ? <Say text={CLOSE_SIGNED_SAYS} /> : null}
      {notesPending(c) ? <Say text={NOTES_UNRECEIVED} /> : null}
      {restored ? <Say text={RESTORED_CLOSE_SAYS} /> : failure ? <Problem title="Couldn't close it" failure={{ ...failure, message: message ?? failure.message }} /> : null}
      <Button
        label={restored ? "Backup is the only copy: close" : "Close and receive"}
        disabled={notesPending(c) || !preview}
        onClick={async () => {
          if (!preview) return;
          setClosing(true);
          try {
            const args = {
              id: c.id,
              ...(restored ? { confirm_unused: true } : {}),
              ...(preview.pinned ? {} : { at_least: preview.claimed }),
            };
            const done = await run(async () => {
              try {
                return await core.call("close_contract", args);
              } catch (e) {
                if (closeFailure(failureOf(e).message) === CLOSE_CHANGED_SAYS) setShown({ preview: null, failed: null });
                throw e;
              }
            });
            if (done !== undefined) props.close();
          } finally {
            setClosing(false);
          }
        }}
        testid={restored ? "end-close-confirm" : "end-close"}
      />
      {closing ? <Waited leave /> : null}
      <p class="hint">{CLOSE_WHEN}</p>
      {held > 0 ? (
        <>
          <Button
            label={`Cash out ${sat(held)} first`}
            kind="quiet"
            onClick={() => {
              props.close();
              router.push({ page: "send", sub: sendSub({ cashOut: c.hub }) });
            }}
            testid="end-cash-out"
          />
          <p class="hint">{CASH_OUT_WHEN}</p>
        </>
      ) : null}
      <Button label="Not now" kind="quiet" onClick={props.close} />
    </Sheet>
  );
}

/** Forcing a vault closed, for a hub that stopped answering: final once its request is signed. */
function ForceSheet(props: { c: Contract; close: () => void }) {
  const { c } = props;
  const core = useCore();
  const state = useHostState();
  const [advanced] = useAdvanced();
  const holdings = useAnswer<Holding[]>("holdings");
  const [fees, setFees] = useState<{ read: boolean; fees: ForceCloseFees | null }>({ read: false, fees: null });
  const [trial, setTrial] = useState<DisputeTrial>({ dispute: false, overclaim: false, contest_anyway: false });
  const [started, setStarted] = useState(false);
  const [forcing, setForcing] = useState(false);
  const { failure, run } = useAction();
  if (!started) {
    setStarted(true);
    run(async () => {
      try {
        setFees({ read: true, fees: await core.call<ForceCloseFees>("force_close_fees", { id: c.id }) });
      } catch {
        setFees({ read: true, fees: null });
      }
    });
  }
  const elsewhere = Math.floor((holdings ?? []).filter((h) => h.hub !== c.hub).reduce((n, h) => n + h.available_msat, 0) / 1000);
  const held = Math.floor((holdings?.find((h) => h.hub === c.hub)?.available_msat ?? 0) / 1000);
  const claimed = Math.min(held, c.cap);
  const trying = advanced && state?.network !== "bitcoin";
  return (
    <Sheet title="Force close contract" close={props.close}>
      <Say text={`Only if ${shortHost(c.hub)} stopped answering: while it answers, close with it instead, which pays the same. Your ${sat(claimed)} there leave your balance and are claimed onchain, back onchain in days if the hub stays silent. ${c.reserve === 0 ? "Its fees come from your own onchain coins, as this contract holds no reserve of yours: without them it can't be started." : "Its fees come from your reserve in the contract."}`} />
      {fees.read ? forceFeeWarnings(fees.fees, elsewhere, c.reserve).map((w) => <Say key={w} text={w} />) : <Say text="Checking the network's fees…" />}
      <Say text="Once its request is signed, it cannot be canceled, even before it is onchain." />
      {trying ? (
        <>
          <Toggle title="Ask the hub to dispute" on={trial.dispute} set={(v) => setTrial({ ...trial, dispute: v })} sub="Only a hub built for tests of disputes agrees" means="The hub answers that your claim is owed nothing. Your wallet contests, the hub cannot prove it, and you are paid your claim and the hub's reserve. Stay online until it is over: an answer left uncontested pays you nothing." testid="trial-dispute" />
          <Toggle title="Overclaim" on={trial.overclaim} set={(v) => setTrial({ ...trial, overclaim: v })} sub="Also claim notes you already spent" means="The hub answers with their spends, and you are paid what your own notes recover. The notes you spent stay spent." testid="trial-overclaim" />
          <Toggle title="Contest anyway" on={trial.contest_anyway} set={(v) => setTrial({ ...trial, contest_anyway: v })} sub="Even an answer your wallet finds right" means="The hub must prove its answer onchain, and you are paid what its proof shows." testid="trial-contest" />
        </>
      ) : null}
      {failure ? <Problem title="Couldn't force it closed" failure={failure} /> : null}
      <Say text="After restoring a backup, continue only if no other copy started closing this contract. Otherwise use that copy or a newer backup: starting a different claim can lose the entire payout." />
      <Button
        label="Force close"
        kind="danger"
        onClick={async () => {
          setForcing(true);
          try {
            const done = await run(() => core.call("force_close_contract", { id: c.id, trial: trying ? trial : { dispute: false, overclaim: false, contest_anyway: false } }));
            if (done !== undefined) props.close();
          } finally {
            setForcing(false);
          }
        }}
        testid="force-close-confirm"
      />
      {forcing ? <Waited leave /> : null}
      <Button label="Not now" kind="quiet" onClick={props.close} />
    </Sheet>
  );
}

/** Let a forced close's claim pay up to a total fee typed, past what its reserve pays. */
function AllowFeeSheet(props: { r: Recovery; reserve: number | null; height: number; secs: number; close: () => void }) {
  const core = useCore();
  const [amount, setAmount] = useState("");
  const { failure, run } = useAction();
  const sats = /^\d+$/.test(amount.trim()) ? Number(amount) : null;
  const [waiting, setWaiting] = useState(false);
  // Its claim not waiting for a fee any more (it was allowed, or fees fell): said, with nothing to allow (Protect.kt `AllowFeeSheet`).
  if (!props.r.fee_capped) {
    return (
      <Sheet title="Allow a higher fee" close={props.close}>
        <Say text="Its claim no longer waits for a higher fee." />
        <Button label="Done" onClick={props.close} testid="allow-fee-done" />
      </Sheet>
    );
  }
  return (
    <Sheet title="Allow a higher fee" close={props.close}>
      <Say
        text={
          props.reserve === 0
            ? "Fees on Bitcoin are higher than the fee set for publishing this contract's claim, which your onchain coins pay. Allow a higher total fee for it: it comes from your onchain coins."
            : "Fees on Bitcoin are higher than this contract's reserve pays for publishing its claim. Allow a total fee for it: what the reserve does not cover comes from your onchain coins."
        }
      />
      <Say text={publishWindowSays(publishWindow(props.r.publish_by, props.height, props.secs))} />
      <Field label="Total fee, in sat">
        <input inputMode="numeric" value={amount} onInput={(e) => setAmount(e.currentTarget.value)} autoComplete="off" data-testid="allow-fee-amount" />
      </Field>
      {waiting ? <Say text="Waiting for the sync under way to finish first." /> : null}
      {failure ? <Problem title="Couldn't allow it" failure={failure} /> : null}
      <Button
        label={waiting ? "Allowing…" : "Allow"}
        disabled={!sats || waiting}
        onClick={async () => {
          setWaiting(true);
          const done = await run(() => core.call("allow_publication_fee", { id: props.r.id, sats }));
          setWaiting(false);
          if (done !== undefined) props.close();
        }}
        testid="allow-publication-fee-confirm"
      />
      <Button label="Not now" kind="quiet" onClick={props.close} />
    </Sheet>
  );
}

/** Cancel only this unsigned attempt, not the vault or the right to try again. */
function GiveUpSheet(props: { r: Recovery; close: () => void }) {
  const core = useCore();
  const height = useHeight();
  const allowed = forcing(props.r, height).revocable;
  const { failure, run } = useAction();
  return (
    <Sheet title={allowed ? "Cancel closing?" : "Closing changed"} close={props.close}>
      {allowed ? (
        <>
          <Line label="Back to wallet" value={sat(props.r.claimed)} />
          <Line label="Notes" value={digits(props.r.notes)} />
          <Say text="Stops this attempt and frees what it held back. It does not close the contract or recover anything onchain." />
          <Say text="You can force close again while the contract allows it. An offline hub still cannot pay you." />
          {failure ? <Problem title="Couldn't cancel it" failure={failure} /> : null}
          <Button
            label="Stop this attempt"
            kind="danger"
            onClick={async () => {
              if ((await run(() => core.call("give_up_recovery", { id: props.r.id }))) !== undefined) props.close();
            }}
            testid="give-up-recovery-confirm"
          />
          <Button label="Keep closing" kind="quiet" onClick={props.close} />
        </>
      ) : (
        <>
          <Say text="This attempt has moved on. It can no longer be canceled here." />
          <Button label="Done" onClick={props.close} />
        </>
      )}
    </Sheet>
  );
}

// ---- Open a vault ----

/** Choose a hub for a vault: each says what it covers; one is asked for its quote. */
function Protect() {
  const router = useRouter();
  const hubs = useAnswer<Hub[]>("hubs");
  const contracts = useAnswer<Contract[]>("contracts");
  const holdings = useAnswer<Holding[]>("holdings");
  const notes = useAnswer<Notes[]>("notes");
  const [picked, setPicked] = useState<string | null>(null);
  return (
    <main class="page" data-testid="vaults-protect">
      <TopBar title="Protect at a hub" back={() => router.pop()} />
      <Say text="Choose the hub to protect your balance at. Only hubs that open contracts are listed as open." />
      <Group>
        {(hubs ?? []).map((h) => {
          const t = h.contracts;
          const c = hubCover(h.url, holdings?.find((x) => x.hub === h.url), contracts ?? [], notes ?? []);
          const why = !t ? "It opens no contracts." : t.full ? "Full right now: it opens no more." : (c.says ?? (t.range ? `Covers ${digits(t.range.min_cap)} to ${digits(t.range.max_cap)} sat` : `Covers up to ${digits(t.cap)} sat`));
          return <Entry key={h.url} title={shortHost(h.url)} tooltip={host(h.url)} sub={why} icon="bank" onClick={t && !t.full ? () => setPicked(h.url) : undefined} testid="protect-hub" />;
        })}
      </Group>
      {picked ? <ProtectSheet hub={picked} close={() => setPicked(null)} /> : null}
    </main>
  );
}

/**
 * What protecting at a hub covers, lasts and costs, before it is paid, as
 * Android's MoneyHub.kt asks it: the sheet choosing the terms within the
 * hub's range, paid from a coin or from notes (the same `ChooseSheet` as
 * Home's offer). A quote with no range, which no hub sends, is said so.
 */
export function ProtectSheet(props: { hub: string; close: () => void }) {
  const { core, trail, act: observe } = useTrail(useCore());
  const { settle, dismiss } = observe;
  const router = useRouter();
  const holdings = useAnswer<Holding[]>("holdings");
  const contracts = useAnswer<Contract[]>("contracts");
  const notes = useAnswer<Notes[]>("notes");
  const [quote, setQuote] = useState<ContractQuote | null>(null);
  const [paid, setPaid] = useState<PaidContractQuote | null>(null);
  const [asked, setAsked] = useState(false);
  // Paying with notes from the sheet choosing it: asked, and refused if it was.
  const [buying, setBuying] = useState(false);
  const [refused, setRefused] = useState<Refused | null>(null);
  const ask = useAction();
  const act = useAction();
  const [askStorage, storageSheet] = useStorageAsk();
  const name = shortHost(props.hub);
  if (!asked) {
    setAsked(true);
    ask.run(async () => setQuote(await core.call<ContractQuote>("contract_quote", { hub: props.hub })));
  }
  const done = () => {
    props.close();
    router.push({ page: "vaults" });
  };
  const open = async (price: number, chosen: { cap: number; blocks: number; coin: string } | null) => {
    if (!quote) return;
    const opening = openingOf(quote, price, chosen);
    if ((await act.run(() => openVault(core, askStorage, opening.call, opening.args))) !== undefined) done();
  };
  // Cash out to herself first, to pay it: her own address, as Send's own-address cash out.
  const cashOutTo = async (coin: number) => {
    const own = await act.run(() => core.call<string>("bitcoin_address"));
    if (own === undefined) return;
    props.close();
    router.push({ page: "send", sub: sendSub({ link: bitcoinLink(own, coin), own }) });
  };
  if (paid) {
    const total = paid.value * 1000 + paid.payout.fee_msat;
    return (
      <>
      <Sheet title={`Protect at ${name}`} close={props.close}>
        <Line label="Covers up to" value={sat(paid.cap)} testid="paid-cap" />
        <Line label="Onchain coin bought" value={sat(paid.value)} testid="paid-coin" />
        <Line label="Of it back into your balance" value={sat(paid.funded)} testid="paid-funded" />
        <Line label="Swap fee" value={msat(paid.payout.fee_msat)} testid="paid-fees" />
        <Line label="Swap provider" value={paid.payout.provider_name ?? shortHost(paid.payout.provider)} testid="paid-provider" />
        <Say text={`Paid from your balance here. The contract opens on the coin once it confirms, and takes ${SETUP_TAKES.charAt(0).toLowerCase()}${SETUP_TAKES.slice(1)}. Should it not be, the coin stays yours.`} />
        {act.failure ? <Problem title="Couldn't pay for it" failure={act.failure} /> : null}
        {trail && <Trail trail={trail} dismiss={dismiss} />}
        <Button label={`Pay ${msat(total)}`} onClick={async () => {
            const opened = await observe(async () => {
              const result = await act.run(() => openVault(core, askStorage, "open_paid_contract", { quote: paid }));
              if (result === undefined) settle("failed");
              return result;
            });
            if (opened !== undefined) done();
          }} testid="pay-paid" />
      </Sheet>
      {storageSheet}
      </>
    );
  }
  const q = quote;
  if (q?.range) {
    const same = (a: string) => a.replace(/\/+$/, "") === props.hub.replace(/\/+$/, "");
    return (
      <>
      <ChooseSheet
        title={`Protect at ${name}`}
        dismiss={props.close}
        busy={buying}
        q={q}
        range={q.range}
        coins={q.coins}
        cover={hubCover(props.hub, holdings?.find((h) => same(h.hub)), contracts ?? [], notes ?? [])}
        hub={name}
        intent={keptIntent()}
        chooseIntent={keepIntent}
        asking={buying}
        refused={refused}
        problem={act.failure ? <Problem title="Couldn't open it" failure={act.failure} /> : null}
        open={(chosen, price) => open(price, chosen)}
        payWithNotes={async (cap, blocks, coin) => {
          setBuying(true);
          setRefused(null);
          try {
            setPaid(await core.call<PaidContractQuote>("paid_contract_quote", { hub: props.hub, from: props.hub, cap, blocks, worth: coin }));
          } catch (e) {
            setRefused({ coin, why: failureOf(e).message });
          } finally {
            setBuying(false);
          }
        }}
        cashOut={cashOutTo}
        receiveOnchain={() => {
          props.close();
          router.push({ page: "receive", sub: ONCHAIN_SUB });
        }}
      />
      {storageSheet}
      </>
    );
  }
  return (
    <Sheet title={`Protect at ${name}`} close={props.close}>
      {ask.failure ? <Problem title="Couldn't ask the hub" failure={ask.failure} /> : null}
      {!q && !ask.failure ? <Say text="Asking the hub…" /> : null}
      {q ? <Say text={NO_RANGE} /> : null}
    </Sheet>
  );
}

// ---- Funding a first vault ----

/** The guide to a first vault: the address to send to, how much, the steps to a protected balance. */
function Fund(props: { hint: string | null }) {
  const router = useRouter();
  const core = useCore();
  const state = useHostState();
  const balance = useAnswer<Balance>("balance");
  const contracts = useAnswer<Contract[]>("contracts");
  const hubs = useAnswer<Hub[]>("hubs");
  const code = useAnswer<Code>("bitcoin_code");
  const offer = useAnswer<ContractOffer | null>("contract_offer");
  const [offering, setOffering] = useState(false);
  // Why a vault was not opened (said by its sheet), and another hub being looked for instead (Setup.kt `another`).
  const [openFailed, setOpenFailed] = useState<string | null>(null);
  const [another, setAnother] = useState(false);
  const hubCount = hubs?.length ?? 0;
  const [hubsBefore, setHubsBefore] = useState(hubCount);
  // Another hub added: back to the funding.
  useEffect(() => {
    if (hubCount !== hubsBefore) {
      setHubsBefore(hubCount);
      setAnother(false);
    }
  }, [hubCount]);
  // The protection offered for the bitcoin that arrived, if a vault takes a coin of it whole.
  const fits = useFitting(offer?.type === "quoted" ? offer.quote : null);
  const offered = !!fits && fits.length > 0;
  const deposit = FIRST_DEPOSIT;
  const coming = Math.floor((state?.incoming ?? []).reduce((n, a) => n + a.amount_msat, 0) / 1000);
  const at: FundingStage = fundingStage(contracts ?? [], balance, coming, false);
  const behind = behindBitcoin({ connections: state?.connections ?? [], scan: state?.scan ?? null });
  // Felt when the funding moves on to seeing the bitcoin, opening the vault, and ready (Setup.kt), not at the first look.
  const was = useRef<FundingStage | null>(null);
  useEffect(() => {
    if (was.current !== null && was.current !== at && (at === "seen" || at === "opening" || at === "ready")) feelConfirm();
    was.current = at;
  }, [at]);
  const range = hubs?.find((h) => h.contracts?.range)?.contracts?.range ?? null;
  const split = range ? depositSplit(deposit, range) : null;
  const from = balanceHub(hubs ?? [], balance?.notes_msat ?? 0);
  const vault = [...(contracts ?? [])].sort((x, y) => y.created_at - x.created_at).find(isLive) ?? null;
  const address = code?.address ?? null;
  const [copied, setCopied] = useState(false);
  // Where to send bitcoin, and how much (Setup.kt `Fund`).
  const sendBitcoin = (
    <>
      <p class="fund-how" data-testid="how-much">
        {HOW_MUCH}
      </p>
      {split ? <ContractFlowPicture flow={depositFlow(deposit, split)} testid="deposit-split" /> : null}
      <More label="How much to send">
        <Say text={DEPOSIT_MORE} />
      </More>
      {code ? (
        <div class="fund-code">
          <Qr text={code.qr} />
          {address ? (
            <p class="fund-address" data-testid="fund-address">
              {address}
            </p>
          ) : null}
          {address ? (
            <Button
              label={copied ? "Copied" : "Copy address"}
              kind="quiet"
              onClick={async () => {
                await navigator.clipboard.writeText(address);
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              }}
              testid="copy-address"
            />
          ) : null}
        </div>
      ) : (
        <p class="empty">Making an address…</p>
      )}
    </>
  );
  if (another) return <AddHub title="Another hub" onDone={() => setAnother(false)} back={() => setAnother(false)} />;
  return (
    <main class="page" data-testid="vaults-fund">
      <TopBar title="Set up your contract" back={() => router.pop()}>
        <Info title="Contract" text={VAULT_MEANS} />
      </TopBar>
      <div class="fund-head">
        <h1 data-testid="funding-title">{fundTitle(at, behind, STAGE_TITLES)}</h1>
        <p class="fund-says">{fundSays(at, coming, behind, !!state?.network && state.network !== "bitcoin", blockSeconds(state?.network ?? null))}</p>
        {props.hint ? <p class="fund-hint" data-testid="setup-hint">{props.hint}</p> : null}
      </div>
      {at === "waiting" ? (
        from ? (
          <>
            <p class="fund-how" data-testid="funding-use-balance">
              {USE_BALANCE_SAYS}
            </p>
            <Button label="Use your balance" onClick={() => router.push({ page: "money", sub: heldSub(from, true) })} testid="use-balance" />
            <More label="Send bitcoin instead">{sendBitcoin}</More>
          </>
        ) : (
          sendBitcoin
        )
      ) : null}
      <Group>
        {STAGES.map((stage, i) => (
          <Step
            key={stage}
            mark={markOf(stage, at)}
            title={STAGE_TITLES[stage]}
            detail={fundDetail(stage, at, { coming, offered, vault })}
            last={i === STAGES.length - 1}
          >
            {stage === "opening" && at === "opening" ? <OpeningProgress vault={vault} /> : null}
            {/* Under what it waits for, and not before it: a block is enough. */}
            {stage === "in_block" && STAGES.indexOf(at) <= STAGES.indexOf(stage) ? (
              <div class="stack">
                <Button
                  label="Open your contract"
                  disabled={at !== stage}
                  onClick={() => (offered ? setOffering(true) : router.push({ page: "vaults", sub: "protect" }))}
                  testid="open-vault-now"
                />
                {at === stage && openFailed ? (
                  <>
                    <Problem title="Couldn't open it" failure={{ kind: "failed", message: openFailed }} />
                    {openFailed === HUB_NO_ROOM ? <Button label="Use another hub" kind="text" onClick={() => setAnother(true)} testid="another-hub" /> : null}
                  </>
                ) : null}
                {at === stage && !offered ? <Button label="See it" kind="text" onClick={() => router.push({ page: "money", sub: "onchain" })} testid="see-bitcoin" /> : null}
              </div>
            ) : null}
          </Step>
        ))}
      </Group>
      {at === "opening" && vault?.step ? <PreparingHelp id={vault.id} step={vault.step} /> : null}
      {at === "opening" && !core.caps.watchesClosed ? <Notice {...settingUpSays(core.kind === "web")} testid="setting-up-open" /> : null}
      {state ? <FirstCatchUp state={state} /> : null}
      {at === "ready" ? (
        <div class="stack">
          <Button label="Done" onClick={() => router.home()} testid="setup-done" />
        </div>
      ) : (
        <Button label={at === "opening" ? "Go to my wallet" : "Not now"} kind="text" onClick={() => router.home()} testid="funding-hide" />
      )}
      {offering && offer?.type === "quoted" ? <OfferSheet q={offer.quote} verb="Open" close={() => setOffering(false)} failed={setOpenFailed} /> : null}
    </main>
  );
}

const STAGES: FundingStage[] = ["waiting", "seen", "in_block", "opening", "ready"];

/** What each stage of the first funding is called (Funding.kt `FundingStage`). */
const STAGE_TITLES: Record<FundingStage, string> = { waiting: "Waiting", seen: "Seen", in_block: "In a block", opening: "Opening contract", ready: "Ready" };

/** What a step says under its title: the sat on their way once seen, a block being enough, what the vault being set up does (Setup.kt `Fund`). */
function fundDetail(stage: FundingStage, at: FundingStage, now: { coming: number; offered: boolean; vault: Contract | null }): string | undefined {
  const here = stage === at;
  switch (stage) {
    case "seen":
      return here ? `${sat(now.coming)} on its way` : undefined;
    case "in_block":
      return STAGES.indexOf(at) < STAGES.indexOf(stage) ? "One block is enough." : here && !now.offered ? "No contract fits it yet. Send more, or see it under your balance." : undefined;
    case "opening":
      return here ? (now.vault?.step ? setupSays(now.vault.step) : "Asking the hub") : undefined;
    default:
      return undefined;
  }
}

const HOW_MUCH = `Send at least ${sat(FIRST_DEPOSIT)}.`;

/** The vault being set up, in sight until it protects: the bar and how long is left, and under Details, what was sent and how far it is (Setup.kt `Opening`). */
function OpeningProgress(props: { vault: Contract | null }) {
  const step = props.vault?.step;
  if (!props.vault || !step) return <progress class="bar" aria-label="Setting up" />;
  const transfer = props.vault.transfer;
  const busy = step.type === "preparing";
  const left = (props.vault.seconds_left ?? 0) > 0 ? contractTimeLeft(props.vault) : null;
  return (
    <div class="stack">
      <progress class="bar" value={openingBar(props.vault)} max={1} aria-label="Setting up" data-testid="setup-progress" />
      {left ? <p class="hint" data-testid="setup-left">{left}</p> : null}
      <More label="Details">
        <Line label="Step" value={`${stepNumber(step)} of ${SETUP_STEPS}`} testid="setup-step" />
        {step.type === "confirming" ? <Line label="Confirmations" value={String(step.confirmations)} testid="setup-confirmations" /> : null}
        {transfer ? <Line label="Sent" value={transferred(transfer, busy)} testid="setup-transfer" /> : null}
      </More>
    </div>
  );
}
const DEPOSIT_MORE = "Send a bit more than you expect to spend. Your contract is sized to your deposit, so the extra leaves room to swap some out later if you need more room to receive.";

// ---- Exits ----

/** Where the vaults being protected stand on leaving. Her consent to exit them is Settings' (Advanced, Recovery safety), as on Android. */
function Exits() {
  const state = useHostState();
  const height = useHeight();
  const secs = blockSeconds(state?.network ?? null);
  const exits = state?.exits ?? [];
  return (
    <Group title="Leaving a contract">
      {exits.map((e) => (
        <Entry key={e.id} title={shortHost(e.hub)} sub={e.error ?? exitSays(e, height, secs)} icon={exitNeedsYou(e) ? "warning" : "shield"} tone={exitNeedsYou(e) ? "error" : undefined} testid="exit" />
      ))}
      {!exits.length ? <p class="empty">Nothing is leaving</p> : null}
    </Group>
  );
}
