// Where the money is, after Android's Money.kt: the balance, how much of it is
// protected and how much is not, what each hub holds and what is on Bitcoin.
// A hub's row opens its page here (what it holds, cash it out, protect it),
// its terms in Settings; Onchain has its own page. The vault flows
// (protecting, offers) are in vaults.tsx.

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { RESERVE_MEANS } from "./fees";
import { exposed, keyOf, ownShare, percent, protection } from "./everyday";
import { openingHub } from "./home-logic";
import { digits, msat, msatExact, sat, shortHost } from "./format";
import { Icon, type IconName } from "./icons";
import { Actions, Button, Entry, Group, Host, Info, Line, Problem, Say, Sheet, TopBar } from "./parts";
import { COINS_GROUP, coinRow } from "./coin-send-logic";
import { sendSub } from "./send-logic";
import { SendCoinSheet } from "./send-coin";
import { hubSub } from "./settings-hubs";
import { CoverBar, OfferSheet, useFitting } from "./choose";
import { MoveSheet } from "./move";
import { msatDigits } from "./home-logic";
import { heldOf, heldSub, hubCover, notOffered, paidWaits, suggestProtecting } from "./vault-logic";
import { pageStore, readUnprotectedDismissed, useAdvanced, writeUnprotectedDismissed } from "./prefs";
import { useRouter } from "./router";
import { ProtectSheet, VaultCards } from "./vaults";
import type { Balance, Contract, ContractOffer, Holding, Hub, Notes, PaidContract, SendableCoin } from "./types";

const PROTECTED_MEANS =
  "Notes claimable from a live contract, should their hub fail you. Coverage counts whole eligible notes within each contract's payout and note limits. Recovering costs Bitcoin fees and needs the app opened before the contract's deadline.";
const NOT_PROTECTED_MEANS =
  "Held on credit: a hub owes it to you, on its word alone. Protect it with a contract, paid with a coin you hold onchain, or cash it out onchain.";
const SAFE_ONCHAIN_MEANS =
  "Bitcoin you hold yourself: safe whatever a hub does. Paying for a contract with a coin of it protects your notes at that hub, and adds the rest of the coin to your balance.";
const ON_BITCOIN_MEANS =
  "Bitcoin you hold yourself: already safe. Send it onchain one coin at a time, or move it to Licash to pay there: protected, through a contract at a hub that covers it, or without protection, on the hub's word.";
const ADD_ONCHAIN = "Move it to Licash, protected or not";
const SEE_VAULT = "See what a contract costs there";
const NOTHING_ONCHAIN = "Receive at an onchain address, then add it here";
const ADD_UNPROTECTED = "Your largest coin moves to your hub whole, with no contract to recover it.";
const UNPROTECTED_MOVE = "In your balance, it is held at your hub: if the hub fails or refuses to pay, it is lost. A contract recovers it onchain instead. Keep it here, or protect it first. Your largest coin moves in whole, never joined with another.";

const same = (a: string, b: string) => a.replace(/\/+$/, "") === b.replace(/\/+$/, "");

/** What a hub holds, with what its hub says is held at it. */
export function Money() {
  const router = useRouter();
  const at = router.route.sub;
  const held = heldOf(at);
  if (held) return <HubHeld url={held.url} protect={held.protect} />;
  return at === "onchain" ? <OnBitcoin /> : <Summary />;
}

function Share(props: { icon: IconName; tone: string; label: string; amount: number; testid: string; means: string }) {
  return (
    <div class="share-row">
      <span class={`share-icon ${props.tone}`}>
        <Icon name={props.icon} size={20} />
      </span>
      <span class="share-label">{props.label}</span>
      <Info title={props.label} text={props.means} />
      <span class="share-amount" data-testid={props.testid}>
        {msatExact(props.amount)}
      </span>
    </div>
  );
}

/**
 * How much of the balance is protected: the gauge, and what holds each part
 * (what is onchain, what vaults cover, the reserve, what rests on a hub's word).
 * Money's page, and Home on a wide window; what is passed is drawn under them.
 */
export function ProtectionShares(props: { balance: Balance; children?: ComponentChildren }) {
  const { balance } = props;
  const p = protection(balance);
  // Of the share protected, its reserves apart, in the color Home draws them in (Money.kt `Summary`).
  const safe = percent(p);
  const own = safe * ownShare(p);
  const onchain = balance.onchain + balance.moving + balance.opening;
  // Of what is protected, what is reserved in vaults, what is on Bitcoin and what vaults cover (Words.kt `safeSplit`).
  const mine = p.protected - p.reserved;
  const bitcoinSafe = Math.min(mine, onchain * 1000);
  const contracts = mine - bitcoinSafe;
  return (
    <div class="shares">
      <div class="gauge" role="img" aria-label={`${percent(p)}% protected`}>
        {own > 0 ? <span class="gauge-own" style={{ flex: own }} /> : null}
        {safe > own ? <span class="gauge-reserve" style={{ flex: safe - own }} /> : null}
        {safe < 100 ? <span class="gauge-open" style={{ flex: 100 - safe }} /> : null}
      </div>
      {bitcoinSafe > 0 ? <Share icon="bitcoin" tone="primary" label="Onchain" amount={bitcoinSafe} testid="safe-onchain" means={SAFE_ONCHAIN_MEANS} /> : null}
      <Share icon="shield" tone="primary" label="Protected by contracts" amount={contracts} testid="protected" means={PROTECTED_MEANS} />
      {p.reserved > 0 ? <Share icon="vault" tone="tertiary" label="Reserve held" amount={p.reserved} testid="reserve-held" means={RESERVE_MEANS} /> : null}
      <Share icon="shieldOff" tone="muted" label="Not protected" amount={p.open} testid="credit" means={NOT_PROTECTED_MEANS} />
      {props.children}
    </div>
  );
}

function Summary() {
  const core = useCore();
  const router = useRouter();
  const [advanced] = useAdvanced();
  const [again, setAgain] = useState(0);
  const balance = useAnswer<Balance>("balance");
  const hubs = useAnswer<Hub[]>("hubs");
  const holdings = useAnswer<Holding[]>("holdings", undefined, again);
  const visited = useAnswer<Holding[]>("visited", undefined, again);
  const notes = useAnswer<Notes[]>("notes");
  const allContracts = useAnswer<Contract[]>("contracts");
  const [adding, setAdding] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [joining, setJoining] = useState(false);
  const back = () => router.pop();
  if (!balance) return <main class="page" data-testid="money"><TopBar title="Balance" back={back} /></main>;
  const p = protection(balance);
  const onchain = balance.onchain + balance.moving + balance.opening;
  const held = [
    ...(hubs ?? []).map((h) => ({ hub: h.url, ...(holdings?.find((x) => same(x.hub, h.url)) ?? { available_msat: 0, pending_msat: 0 }) })),
    ...(holdings ?? []).filter((h) => !(hubs ?? []).some((x) => same(x.url, h.hub))).map((h) => ({ ...h })),
  ];
  const noteCount = (notes ?? []).reduce((n, x) => n + x.count, 0);
  return (
    <main class="page" data-testid="money">
      <TopBar title="Balance" back={back} />
      <div class="figures heading" data-testid="money-total">
        <span class="figure-number">{msatExact(p.total).replace(/ sat$/, "")}</span>
        <span class="figure-unit"> sat</span>
      </div>
      {p.total > 0 && core.caps.vaults ? (
        <ProtectionShares balance={balance}>
          {/* Not while a contract is set up: it is that coin's being protected, as Onchain says. */}
          {exposed(p) > 0 && balance.onchain > 0 && openingHub(allContracts ?? []) === null ? (
            <Entry title="Protect it with your bitcoin" sub="A contract paid with an onchain coin covers notes here" onClick={() => router.push({ page: "money", sub: "onchain" })} testid="protect-with-bitcoin" />
          ) : null}
        </ProtectionShares>
      ) : null}
      {advanced && notes ? <Line label="Notes" value={String(noteCount)} testid="note-count" /> : null}
      <Group>
        {held.map((h) => {
          // How much of it its vaults cover, and the notes it is in (counted in advanced mode only).
          const cover = hubCover(h.hub, h, allContracts ?? [], notes ?? []);
          const sub = [cover.says, advanced && cover.notes > 0 ? `${cover.notes === 1 ? "1 note" : `${digits(cover.notes)} notes`}` : null].filter(Boolean).join(" · ");
          return (
            <div key={h.hub}>
              <Entry
                title={<Host url={h.hub} />}
                value={msat(h.available_msat + h.pending_msat)}
                sub={core.caps.vaults && sub ? sub : undefined}
                onClick={() => router.push({ page: "money", sub: heldSub(h.hub) })}
                testid="holding"
              />
              {core.caps.vaults ? <CoverBar cover={cover} /> : null}
            </div>
          );
        })}
        <Entry
          title="Onchain"
          value={sat(onchain)}
          sub={balance.onchain > 0 && balance.moving === 0 ? ADD_ONCHAIN : undefined}
          onClick={() => router.push({ page: "money", sub: "onchain" })}
          testid="onchain"
        />
      </Group>
      {core.caps.vaults ? (
        <>
          <VaultCards />
          <Group>
            <Entry title="Contracts" sub="Open, close and plan your contracts" icon="shield" onClick={() => router.push({ page: "vaults" })} testid="to-vaults" />
          </Group>
        </>
      ) : null}
      {visited && visited.length ? (
        <Group title="Not in your balance">
          {visited.map((h) => (
            <Entry key={h.hub} title={<Host url={h.hub} />} value={msat(h.available_msat + h.pending_msat)} onClick={() => setAdding(h.hub)} testid="visited" />
          ))}
        </Group>
      ) : null}
      {adding ? (
        <Sheet title="Add this hub" close={() => setAdding(null)} busy={joining}>
          <Say text="Left over from paying someone at this hub. Add the hub to use it." />
          <Button
            label="Add hub"
            testid="add-visited"
            onClick={async () => {
              setJoining(true);
              setFailure(null);
              try {
                await core.call("add_hub", { url: adding });
                setAdding(null);
                setAgain((n) => n + 1);
              } catch (e) {
                setFailure(failureOf(e).message);
              } finally {
                setJoining(false);
              }
            }}
          />
          {failure ? <Problem title="Couldn't add it" failure={failure} /> : null}
        </Sheet>
      ) : null}
    </main>
  );
}

/** What is held on Bitcoin, by where it stands, and what is on its way. */
function OnBitcoin() {
  const core = useCore();
  const router = useRouter();
  const state = useHostState();
  const balance = useAnswer<Balance>("balance");
  const [warned, setWarned] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const offer = useAnswer<ContractOffer | null>("contract_offer");
  const hubs = useAnswer<Hub[]>("hubs");
  // The coins that can be sent whole, where the wallet can send them: tapped, one is sent from a sheet.
  const coins = useAnswer<SendableCoin[]>("sendable_coins");
  const [sendingCoin, setSendingCoin] = useState<SendableCoin | null>(null);
  const offered = core.caps.vaults && offer?.type === "quoted" ? offer.quote : null;
  const fits = useFitting(offered);
  const back = () => router.pop();
  if (!balance) return <main class="page" data-testid="money-onchain"><TopBar title="Onchain" back={back}><Info title="Onchain" text={ON_BITCOIN_MEANS} /></TopBar></main>;
  const coming = Math.floor((state?.incoming ?? []).reduce((n, a) => n + a.amount_msat, 0) / 1000);
  const rows: [string, number, string][] = (
    [
      ["In your wallet", balance.onchain, "kept"],
      ["Of it, kept for fees", balance.fees, "fees"],
      ["Being added", balance.moving, "moving"],
      ["Change coming back", balance.opening, "change"],
      ["Arriving", coming, "coming"],
    ] as [string, number, string][]
  ).filter((r) => r[1] > 0);
  const canAdd = core.caps.onchain && balance.onchain > 0 && balance.moving === 0;
  // What a vault is offered for it, as Android's Money.kt: the offer, else why none is and where to see what each hub asks.
  const quoted = offered && fits && fits.length > 0 ? offered : null;
  const hubsOpening = core.caps.vaults ? (hubs ?? []).filter((h) => h.contracts) : [];
  return (
    <main class="page" data-testid="money-onchain">
      <TopBar title="Onchain" back={back}>
        <Info title="Onchain" text={ON_BITCOIN_MEANS} />
      </TopBar>
      <div class="figures heading" data-testid="money-total">
        <span class="figure-number">{(balance.onchain + balance.moving + balance.opening).toLocaleString("en-US")}</span>
        <span class="figure-unit"> sat</span>
      </div>
      <Group>
        {rows.length ? rows.map(([label, amount, tag]) => <Line key={tag} label={label} value={sat(amount)} testid={tag} />) : <Entry title="Nothing here" sub={NOTHING_ONCHAIN} />}
      </Group>
      {core.caps.onchain && coins?.length ? (
        <Group title={COINS_GROUP}>
          {coins.map((c) => (
            <Entry key={c.coin} title={coinRow(c).title} sub={coinRow(c).sub ?? undefined} onClick={() => setSendingCoin(c)} testid="coin-row" />
          ))}
        </Group>
      ) : null}
      {sendingCoin ? <SendCoinSheet coin={sendingCoin} close={() => setSendingCoin(null)} /> : null}
      {quoted ? (
        <Actions>
          <Button label="Open a contract with it" onClick={() => setChoosing(true)} testid="offer-protect" />
        </Actions>
      ) : core.caps.vaults && balance.onchain > 0 ? (
        <>
          <p class="quiet wrap" data-testid="not-offered">
            {notOffered(offer?.type === "not_offered" ? offer.why : null, shortHost)}
          </p>
          {hubsOpening.length ? (
            <Group title="Protect at">
              {hubsOpening.map((h) => (
                <Entry key={h.url} title={shortHost(h.url)} sub={SEE_VAULT} onClick={() => router.push({ page: "money", sub: heldSub(h.url) })} testid="protect-at" />
              ))}
            </Group>
          ) : null}
        </>
      ) : null}
      {choosing && quoted ? <OfferSheet q={quoted} close={() => setChoosing(false)} /> : null}
      {canAdd ? (
        <>
          <Actions>
            <Button label="Add without protection" kind="quiet" onClick={() => setWarned(true)} testid="move-in" />
          </Actions>
          <p class="quiet center wrap">{ADD_UNPROTECTED}</p>
        </>
      ) : null}
      {warned ? (
        <Sheet title="Not protected" close={() => setWarned(false)} busy={adding}>
          <Say text={UNPROTECTED_MOVE} />
          <Button
            label="Add anyway"
            kind="danger"
            testid="move-in-anyway"
            onClick={async () => {
              setAdding(true);
              setFailure(null);
              try {
                await core.call("move_to_licash");
                setWarned(false);
              } catch (e) {
                setFailure(failureOf(e).message);
              } finally {
                setAdding(false);
              }
            }}
          />
          {failure ? <Problem title="Couldn't add it" failure={failure} /> : null}
        </Sheet>
      ) : null}
    </main>
  );
}

/** What is held at one hub, and what to do with it: cash it out, protect it (MoneyHub.kt `HubPage`). */
function HubHeld(props: { url: string; protect: boolean }) {
  const core = useCore();
  const router = useRouter();
  const holdings = useAnswer<Holding[]>("holdings");
  const hubs = useAnswer<Hub[]>("hubs");
  const contracts = useAnswer<Contract[]>("contracts");
  const notes = useAnswer<Notes[]>("notes");
  // Paid for with notes, waiting for its coin onchain to be set up on (MoneyHub.kt `paidHere`).
  const paid = useAnswer<PaidContract[]>("paid_contracts");
  // Asked for from a step: its protection at once, as if Protect were tapped (MoneyHub.kt `protectNow`).
  const [protecting, setProtecting] = useState(false);
  const [moving, setMoving] = useState(false);
  const [advanced] = useAdvanced();
  const [auto, setAuto] = useState(props.protect);
  const back = () => router.pop();
  const holding = holdings?.find((h) => same(h.hub, props.url));
  const hub = hubs?.find((h) => same(h.url, props.url));
  const cover = hubCover(props.url, holding, contracts ?? [], notes ?? []);
  // One being set up here: nothing more to protect until it is.
  const opening = (contracts ?? []).some((c) => same(c.hub, props.url) && c.state.type === "opening");
  const canProtect = core.caps.vaults && !!hub?.contracts && !opening;
  // "Not now" is kept at how much was missing: asked again once more is (Android's dismissUnprotected).
  const [dismissed, setDismissed] = useState(() => readUnprotectedDismissed(pageStore(), props.url));
  const suggest = core.caps.vaults && !opening && suggestProtecting(cover, hub, dismissed);
  useEffect(() => {
    if (auto && canProtect) {
      setAuto(false);
      setProtecting(true);
    }
  }, [auto, canProtect]);
  const cashOut = (amount?: number) => router.push({ page: "send", sub: sendSub({ cashOut: props.url, amount }) });
  const available = holding?.available_msat ?? 0;
  const held = available + (holding?.pending_msat ?? 0);
  const paidHere = (paid ?? []).filter((p) => same(p.hub, props.url));
  const protectedHere = (contracts ?? []).filter((c) => same(c.hub, props.url) && c.state.type === "protecting").reduce((n, c) => n + c.covers_msat, 0);
  // As Android's MoneyHub.kt: in advanced mode, with notes here and another hub holding some.
  const canMove = core.caps.advanced && advanced && (holdings ?? []).length >= 2 && available > 0 && !!holding;
  return (
    <main class="page hub-held" data-testid="money-hub">
      <TopBar title={shortHost(props.url)} back={back} />
      <div class="figures heading" data-testid="hub-held">
        <span class="figure-number">{msatExact(available).replace(/ sat$/, "")}</span>
        <span class="figure-unit"> sat</span>
      </div>
      {holding && holding.pending_msat > 0 ? <Line label="Settling" value={msat(holding.pending_msat)} testid="hub-settling" /> : null}
      {core.caps.vaults && cover.says ? (
        <>
          <CoverBar cover={cover} />
          <p class="quiet" data-testid="hub-cover">
            {/* Its notes counted in advanced mode only. */}
            {advanced ? `${cover.says} · ${cover.notes === 1 ? "1 note" : `${digits(cover.notes)} notes`}` : cover.says}
          </p>
        </>
      ) : null}
      <Actions inline row>
        <Button label="Cash out" kind="quiet" disabled={available <= 0} onClick={() => cashOut()} testid="cash-out" />
        {canProtect ? <Button label="Protect" onClick={() => setProtecting(true)} testid="open-contract" /> : null}
      </Actions>
      {suggest ? (
        <Group title="Not protected">
          <div class="stack">
            <p data-testid="unprotected">{`${sat(cover.missing)} at ${shortHost(props.url)} is not protected. Protect it, or cash part of it out onchain.`}</p>
            <Actions inline row>
              <Button label="Protect" onClick={() => setProtecting(true)} testid="suggest-protect" />
              <Button label="Cash out part" kind="quiet" onClick={() => cashOut(cover.missing)} testid="suggest-cash-out" />
            </Actions>
            <Button
              label="Not now"
              kind="text"
              onClick={() => {
                writeUnprotectedDismissed(pageStore(), props.url, cover.missing);
                setDismissed(cover.missing);
              }}
              testid="suggest-dismiss"
            />
          </div>
        </Group>
      ) : null}
      {core.caps.vaults && (paidHere.length || (contracts ?? []).some((c) => same(c.hub, props.url))) ? (
        <>
          {/* Of what is held here, how much those running protect. */}
          {protectedHere > 0 ? <Line label="Protected now" value={`${msatDigits(protectedHere)} of ${msat(held)}`} testid="hub-covered" /> : null}
          <VaultCards hub={props.url} />
          {paidHere.length ? (
            <Group>
              {paidHere.map((p) => (
                <Entry key={p.ticket} title="Setting up" sub={paidWaits(p.value)} testid="opening-paid" />
              ))}
            </Group>
          ) : null}
        </>
      ) : null}
      <Group>
        <Entry title="Fees and limits" sub="Its fees and what it offers" onClick={() => router.push({ page: "settings", sub: hubSub(props.url) })} testid="hub-terms" />
        {canMove ? <Entry title="Move to another hub" icon="swap" onClick={() => setMoving(true)} testid="move" /> : null}
      </Group>
      {moving && holding ? (
        <MoveSheet
          from={holding}
          hubs={holdings ?? []}
          close={() => setMoving(false)}
          // Under way: its line of the history shows how it goes, to the end.
          moved={(line) => {
            setMoving(false);
            if (core.caps.details) router.push({ page: "details", sub: keyOf(line) });
          }}
        />
      ) : null}
      {protecting ? <ProtectSheet hub={props.url} close={() => setProtecting(false)} /> : null}
    </main>
  );
}
