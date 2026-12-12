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
import { exposed, keyOf, percent, protection } from "./everyday";
import { OPENING_ROW, onTheWay, onchainRows, openingHub, safeSplit, settingUpContract } from "./home-logic";
import { digits, msat, msatDigits, msatGroup, sat, shortHost } from "./format";
import { DUST_MEANS, dustName, dustRole } from "./dust-logic";
import { DonateSheet } from "./dust";
import { Icon, type IconName } from "./icons";
import { Actions, Button, Entry, Group, Host, Info, Line, Problem, Say, Sheet, TopBar, Value } from "./parts";
import { COINS_GROUP, coinRow } from "./coin-send-logic";
import { sendSub } from "./send-logic";
import { CoinSheet } from "./coin-sheet";
import { hubSub } from "./settings-hubs";
import { CoverBar } from "./choose";
import { NoteList } from "./notes";
import { MoveSheet } from "./move";
import { AFTER_OPENING, CASH_OUT_LEAST, canCashOut, heldOf, heldSub, hubCover, incomingMsat, paidWaits, protectedNow, protectLabel, smallestContract, suggestProtecting } from "./vault-logic";
import { pageStore, readUnprotectedDismissed, useAdvanced, writeUnprotectedDismissed } from "./prefs";
import { useRouter } from "./router";
import { ProtectSheet, VaultCards } from "./vaults";
import type { Balance, Contract, Dust, Holding, Hub, Notes, PaidContract, SendableCoin } from "./types";

const PROTECTED_MEANS =
  "Your Licash balance that you can recover onchain from a live contract, should its hub fail you. Recovering costs Bitcoin fees and needs the app opened before the contract's deadline.";
const NOT_PROTECTED_MEANS =
  "Held on credit: a hub owes it to you, on its word alone. Protect it with a contract, paid with a coin you hold onchain, or cash it out onchain.";
const SAFE_ONCHAIN_MEANS =
  "Bitcoin you hold yourself: safe whatever a hub does. Paying for a contract with a coin of it protects your balance at that hub, and adds the rest of the coin to it.";
const ON_BITCOIN_MEANS =
  "Bitcoin you hold yourself: already safe. Send it onchain one coin at a time, or open a contract with it to pay in Licash.";
/** What bitcoin being opened into a contract is, said on a tap (Money.kt `OPENING_MEANS`). */
const OPENING_MEANS = "Bitcoin paying for your contract: no longer in your wallet, not yet protecting.";
const ADD_ONCHAIN = "Open a contract with it";
const NOTHING_ONCHAIN = "Receive at an onchain address, then open a contract with it";

const same = (a: string, b: string) => a.replace(/\/+$/, "") === b.replace(/\/+$/, "");

/** What a hub holds, with what its hub says is held at it. */
export function Money() {
  const router = useRouter();
  const at = router.route.sub;
  const held = heldOf(at);
  if (held) return <HubHeld url={held.url} protect={held.protect} />;
  return at === "onchain" ? <OnBitcoin /> : <Summary />;
}

/** A share of the balance: `amount` as it is said (to the decimals of the rows it is read against). */
function Share(props: { icon: IconName; tone: string; label: string; amount: string; testid: string; means: string }) {
  return (
    <div class="share-row">
      <span class={`share-icon ${props.tone}`}>
        <Icon name={props.icon} size={20} />
      </span>
      <span class="share-label">{props.label}</span>
      <Info title={props.label} text={props.means} />
      <span class="share-amount" data-testid={props.testid}>
        <Value value={props.amount} />
      </span>
    </div>
  );
}

/**
 * How much of the balance is protected: the gauge, and what holds each part
 * (what is onchain, what vaults cover, the reserve, what rests on a hub's word).
 * Money's page, and Home on a wide window; what is passed is drawn under them.
 */
export function ProtectionShares(props: { balance: Balance; contracts?: Contract[]; children?: ComponentChildren }) {
  const { balance } = props;
  const p = protection(balance);
  // Bitcoin onchain apart from what a contract being opened takes, and both from what contracts cover (Words.kt `safeSplit`; Money.kt `Summary`).
  const coming = onTheWay(balance, settingUpContract(props.contracts ?? []));
  const split = safeSplit(p, balance.onchain * 1000, (coming?.amount ?? 0) * 1000);
  // Licash first: what contracts protect, then what is not, then Bitcoin held, the reserve last. What is not protected and under the least payout reads as protected: it is in that row (Money.kt `Summary`).
  const contracts = split.contracts + (p.open - exposed(p));
  // The rows of one card, read against each other: all to the same decimals (a row not shown holds none).
  const said = msatGroup([contracts, exposed(p), split.bitcoin, split.opening, split.reserved]) as [string, string, string, string, string];
  const parts = [
    { tone: "own", amount: contracts },
    { tone: "open", amount: exposed(p) },
    { tone: "onchain", amount: split.bitcoin },
    { tone: "opening", amount: split.opening },
    { tone: "reserve", amount: split.reserved },
  ].filter((x) => x.amount > 0);
  return (
    <div class="shares">
      <div class="gauge" role="img" aria-label={`${percent(p)}% protected`}>
        {parts.map((x) => (
          <span key={x.tone} class={`gauge-${x.tone}`} style={{ flex: x.amount }} />
        ))}
      </div>
      {/* A share holding nothing is not a row: nothing to read there. */}
      {contracts > 0 ? <Share icon="shield" tone="primary" label="Protected by contracts" amount={said[0]} testid="protected" means={PROTECTED_MEANS} /> : null}
      {exposed(p) > 0 ? <Share icon="shieldOff" tone="muted" label="Not protected" amount={said[1]} testid="credit" means={NOT_PROTECTED_MEANS} /> : null}
      {props.children}
      {split.bitcoin > 0 ? <Share icon="bitcoin" tone="onchain" label="Onchain" amount={said[2]} testid="safe-onchain" means={SAFE_ONCHAIN_MEANS} /> : null}
      {split.opening > 0 ? <Share icon="bitcoin" tone="opening" label={coming?.label ?? OPENING_ROW} amount={said[3]} testid="safe-opening" means={OPENING_MEANS} /> : null}
      {split.reserved > 0 ? <Share icon="vault" tone="reserve" label="In reserve" amount={said[4]} testid="reserve-held" means={RESERVE_MEANS} /> : null}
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
  const dust = useAnswer<Dust[]>("dust", undefined, again);
  const [donating, setDonating] = useState<Dust | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [joining, setJoining] = useState(false);
  const back = () => router.pop();
  if (!balance) return <main class="page" data-testid="money"><TopBar title="Balance" back={back} /></main>;
  const p = protection(balance);
  const onWay = onTheWay(balance, settingUpContract(allContracts ?? []));
  const held = [
    ...(hubs ?? []).map((h) => ({ hub: h.url, ...(holdings?.find((x) => same(x.hub, h.url)) ?? { available_msat: 0, pending_msat: 0 }) })),
    ...(holdings ?? []).filter((h) => !(hubs ?? []).some((x) => same(x.url, h.hub))).map((h) => ({ ...h })),
  ];
  const noteCount = (notes ?? []).length;
  // The rows of the card of holdings, read against each other: all to the same decimals (the hubs, then onchain, then what a contract being opened takes).
  const said = msatGroup([...held.map((h) => h.available_msat + h.pending_msat), balance.onchain * 1000, (onWay?.amount ?? 0) * 1000]);
  const visitedSaid = msatGroup((visited ?? []).map((h) => h.available_msat + h.pending_msat));
  return (
    <main class="page" data-testid="money">
      <TopBar title="Balance" back={back} />
      <div class="figures heading" data-testid="money-total">
        <span class="figure-number">
          <Value value={msatDigits(p.total)} />
        </span>
        <span class="figure-unit"> sat</span>
      </div>
      {p.total > 0 && core.caps.vaults ? (
        <ProtectionShares balance={balance} contracts={allContracts ?? []}>
          {/* Not while a contract is set up: it is that coin's being protected, as Onchain says. */}
          {exposed(p) > 0 && balance.onchain > 0 && openingHub(allContracts ?? []) === null ? (
            <Entry title="Protect it with your bitcoin" sub="A contract paid with an onchain coin covers it" onClick={() => router.push({ page: "money", sub: "onchain" })} testid="protect-with-bitcoin" />
          ) : null}
        </ProtectionShares>
      ) : null}
      {advanced && notes ? <Line label="Notes" value={String(noteCount)} testid="note-count" /> : null}
      <Group>
        {held.map((h, i) => {
          // How much of it its vaults cover, and the notes it is in (counted in advanced mode only).
          const cover = hubCover(h.hub, h, allContracts ?? [], notes ?? []);
          const sub = [cover.says, advanced && cover.notes > 0 ? `${cover.notes === 1 ? "1 note" : `${digits(cover.notes)} notes`}` : null].filter(Boolean).join(" · ");
          return (
            <div key={h.hub}>
              <Entry
                title={<Host url={h.hub} />}
                value={said[i]}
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
          value={said[held.length]}
          sub={balance.onchain > 0 && balance.moving === 0 ? ADD_ONCHAIN : undefined}
          onClick={() => router.push({ page: "money", sub: "onchain" })}
          testid="onchain"
        />
        {/* What a contract being opened takes, apart: it is not onchain any more. */}
        {onWay ? <Entry title={onWay.label} value={said[held.length + 1]} onClick={() => router.push({ page: "money", sub: "onchain" })} testid="opening" /> : null}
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
          {visited.map((h, i) => (
            <Entry key={h.hub} title={<Host url={h.hub} />} value={visitedSaid[i]} onClick={() => setAdding(h.hub)} testid="visited" />
          ))}
        </Group>
      ) : null}
      {dust && dust.length ? (
        <Group title="Too small to send">
          <p class="quiet" data-testid="dust-means">{DUST_MEANS}</p>
          {dust.map((d) => (
            <Entry
              key={`${d.place}:${d.url}`}
              title={dustName(d)}
              sub={`Donate to the ${dustRole(d)}`}
              value={msat(d.amount_msat)}
              onClick={() => setDonating(d)}
              testid="dust"
            />
          ))}
        </Group>
      ) : null}
      {donating ? <DonateSheet dust={donating} close={() => setDonating(null)} done={() => setAgain((n) => n + 1)} /> : null}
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
  // The coins that can be sent whole, where the wallet can send them: each opens its sheet (a contract, sending, moving).
  const coins = useAnswer<SendableCoin[]>("sendable_coins");
  const [openCoin, setOpenCoin] = useState<SendableCoin | null>(null);
  const back = () => router.pop();
  if (!balance) return <main class="page" data-testid="money-onchain"><TopBar title="Onchain" back={back}><Info title="Onchain" text={ON_BITCOIN_MEANS} /></TopBar></main>;
  const coming = Math.floor((state?.incoming ?? []).reduce((n, a) => n + a.amount_msat, 0) / 1000);
  const rows = onchainRows(balance, coming);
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
            <Entry key={c.coin} title={coinRow(c).title} sub={coinRow(c).sub ?? undefined} onClick={() => setOpenCoin(c)} testid="coin-row" />
          ))}
        </Group>
      ) : null}
      {openCoin ? <CoinSheet coin={openCoin} close={() => setOpenCoin(null)} /> : null}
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
  // Nothing in her balance yet, but a contract opening will put some in: that, grayed (MoneyHub.kt `incomingMsat`).
  const incoming = incomingMsat((contracts ?? []).filter((c) => same(c.hub, props.url)), available);
  const held = available + (holding?.pending_msat ?? 0);
  const paidHere = (paid ?? []).filter((p) => same(p.hub, props.url));
  const protectedHere = (contracts ?? []).filter((c) => same(c.hub, props.url) && c.state.type === "protecting").reduce((n, c) => n + c.covers_msat, 0);
  // As Android's MoneyHub.kt: in advanced mode, with notes here and another hub holding some.
  const canMove = core.caps.advanced && advanced && (holdings ?? []).length >= 2 && available > 0 && !!holding;
  return (
    <main class="page hub-held" data-testid="money-hub">
      <TopBar title={shortHost(props.url)} back={back} />
      {incoming > 0 ? (
        <>
          <div class="figures heading projected" data-testid="hub-projected">
            <span class="figure-number">
              <Value value={msatDigits(incoming)} />
            </span>
            <span class="figure-unit"> sat</span>
          </div>
          <p class="quiet">{AFTER_OPENING}</p>
        </>
      ) : (
        <div class="figures heading" data-testid="hub-held">
          <span class="figure-number">
            <Value value={msatDigits(available)} />
          </span>
          <span class="figure-unit"> sat</span>
        </div>
      )}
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
        <Button label="Cash out" kind="quiet" disabled={!canCashOut(available)} onClick={() => cashOut()} testid="cash-out" />
        {canProtect ? <Button label={protectLabel(cover, smallestContract(hub))} onClick={() => setProtecting(true)} testid="open-contract" /> : null}
      </Actions>
      {available > 0 && !canCashOut(available) ? (
        <p class="quiet" data-testid="cash-out-least">
          {CASH_OUT_LEAST}
        </p>
      ) : null}
      {suggest ? (
        <Group title="Not protected">
          <div class="stack">
            <p data-testid="unprotected">{`${sat(cover.exposed)} at ${shortHost(props.url)} is not protected. Protect it, or cash part of it out onchain.`}</p>
            <Button label="Cash out part" kind="quiet" onClick={() => cashOut(cover.exposed)} testid="suggest-cash-out" />
            <Button
              label="Not now"
              kind="text"
              onClick={() => {
                writeUnprotectedDismissed(pageStore(), props.url, cover.exposed);
                setDismissed(cover.exposed);
              }}
              testid="suggest-dismiss"
            />
          </div>
        </Group>
      ) : null}
      {core.caps.vaults && (paidHere.length || (contracts ?? []).some((c) => same(c.hub, props.url))) ? (
        <>
          {/* Of what is held here, how much those running protect. */}
          {protectedHere > 0 ? <Line label="Protected now" value={protectedNow(cover, protectedHere, held)} testid="hub-covered" /> : null}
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
      {advanced ? <Group title="Notes">{notes && !(notes ?? []).some((n) => same(n.hub, props.url)) ? <p class="empty">None</p> : <NoteList notes={(notes ?? []).filter((n) => same(n.hub, props.url))} />}</Group> : null}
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
