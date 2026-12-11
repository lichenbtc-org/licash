// Moving a coin to Licash, in words and a choice first (MoveIn.kt): where,
// then adding it to the balance there or opening a contract with it. One
// coin moves whole: `coins` has her choose among several (the largest at
// first), else the one is fixed. Adding carries on without the sheet (the
// core's call goes on), so it may be left; it fails in words. A move made
// is told to `moved`, to follow it. Opening a contract goes on in the
// contract's own sheet, and once opened the hub's page shows it set up.

import { useEffect, useRef, useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { OfferSheet, useFitting } from "./choose";
import { failureOf } from "./core";
import { sat } from "./format";
import { type Room } from "./first-hub-logic";
import { coinWarning } from "./coin-send-logic";
import {
  MOVE_COIN_CHOOSE,
  MOVE_COIN_TITLE,
  MOVE_COIN_TOO_SMALL,
  MOVE_HUB_CHOOSE,
  MOVE_HUB_TAKES_NONE,
  MOVE_SETTING_UP,
  MOVE_WAYS,
  type MoveWay,
  canOpenWith,
  defaultMoveHub,
  largestCoin,
  moveAdvice,
  moveCoinLabel,
  moveHubs,
  moveOffer,
} from "./move-in-logic";
import { Actions, Button, Problem, Say, Sheet, Waited } from "./parts";
import { explain } from "./send-logic";
import { anyNoReserve, sameHub, hubCover } from "./vault-logic";
import { shortHost } from "./format";
import type { Activity, Contract, ContractQuote, Holding, Hub, SendableCoin } from "./types";

export function MoveCoinSheet(props: { coins: SendableCoin[]; close: () => void; moved: (activity: Activity) => void }) {
  const core = useCore();
  const hubsAll = useAnswer<Hub[]>("hubs");
  const contracts = useAnswer<Contract[]>("contracts") ?? [];
  const holdings = useAnswer<Holding[]>("holdings") ?? [];
  const [chosen, setChosen] = useState<string | null>(() => largestCoin(props.coins)?.coin ?? null);
  const [hubUrl, setHubUrl] = useState<string | null>(null);
  const [picked, setPicked] = useState<MoveWay | null>(null);
  const [moving, setMoving] = useState(false);
  const [opening, setOpening] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [unprotected, setUnprotected] = useState(false);
  const [fee, setFee] = useState<number | null>(null);
  const [addable, setAddable] = useState(true);
  const [quote, setQuote] = useState<ContractQuote | null>(null);
  const [room, setRoom] = useState<Room | null>(null);
  // Said only until she leaves it: a move that ends after that is not followed.
  const left = useRef(false);
  // The coin is spent by its move: it stays shown, so the sheet is there to tell the move made.
  const kept = useRef<SendableCoin | null>(null);
  const current = props.coins.find((c) => c.coin === chosen) ?? largestCoin(props.coins);
  if (current) kept.current = current;
  const coin = kept.current;
  const hubs = moveHubs(hubsAll ?? []);
  const rooms = Object.fromEntries(hubs.map((h) => [h.url, hubCover(h.url, holdings.find((x) => sameHub(x.hub, h.url)), contracts, []).room]));
  const hub = hubs.find((h) => h.url === hubUrl) ?? (coin ? defaultMoveHub(hubs, rooms, coin.value) : null);
  // Its contract quote and room, read for the hub shown: none is known to fit before.
  useEffect(() => {
    setQuote(null);
    setRoom(null);
    if (!core.caps.vaults || !hub?.contracts) return;
    let live = true;
    core.call<ContractQuote>("contract_quote", { hub: hub.url }).then((q) => live && setQuote(q), () => {});
    core.call<Room>("contract_room", { terms: hub.contracts }).then((r) => live && setRoom(r), () => {});
    return () => {
      live = false;
    };
  }, [core, hub?.url, !!hub?.contracts]);
  // What moving it costs, read for the coin and hub shown, before the tap.
  useEffect(() => {
    setFee(null);
    setAddable(true);
    if (!coin || !hub) return;
    let live = true;
    core
      .call<number | null>("move_coin_fee", { coin: coin.coin, hub: hub.url })
      .then((f) => live && (setFee(f), setAddable(f !== null)), () => {});
    return () => {
      live = false;
    };
  }, [core, coin?.coin, hub?.url]);
  const fits = useFitting(quote);
  if (!coin) return null;
  if (opening && quote) {
    // The contract's own flow, for this coin: only closed, never declined.
    return <OfferSheet q={quote} coin={coin.coin} toHub close={props.close} />;
  }
  const roomy = !!hub && (rooms[hub.url] ?? 0) >= coin.value;
  const canOpen = !!hub && canOpenWith(hub, room, quote, fits, coin);
  const live = !!hub && contracts.some((c) => sameHub(c.hub, hub.url) && c.state.type === "protecting");
  const advice = moveAdvice(roomy, canOpen, live, !!quote?.costly.includes(coin.coin));
  const settled = !hub?.contracts || !core.caps.vaults || (quote !== null && room !== null);
  const offer = moveOffer(addable, canOpen, settled);
  const way: MoveWay = offer === "open" ? "open" : offer === "both" ? (picked ?? advice.way) : "add";
  const warning = coinWarning(coin, anyNoReserve(contracts));
  const move = async () => {
    if (way === "open") return setOpening(true);
    setMoving(true);
    setFailure(null);
    setUnprotected(false);
    try {
      const activity = await core.call<Activity>("move_coin_to_licash", { coin: coin.coin, hub: hub?.url ?? null });
      if (!left.current) props.moved(activity);
    } catch (e) {
      if (!left.current) {
        const f = failureOf(e);
        setUnprotected(f.kind === "unprotected");
        setFailure(explain(f));
      }
    } finally {
      if (!left.current) setMoving(false);
    }
  };
  return (
    <Sheet
      title={MOVE_COIN_TITLE}
      close={() => {
        left.current = true;
        props.close();
      }}
    >
      <div data-testid="move-coin">
        {props.coins.length > 1 ? (
          <div class="coins">
            <span class="slider-label">{MOVE_COIN_CHOOSE}</span>
            <div class="chips">
              {props.coins.map((c) => (
                <button
                  key={c.coin}
                  class={c.coin === coin.coin ? "coin-chip on" : "coin-chip"}
                  aria-pressed={c.coin === coin.coin}
                  disabled={moving}
                  onClick={() => setChosen(c.coin)}
                  data-testid="move-coin-choice"
                >
                  {sat(c.value)}
                </button>
              ))}
            </div>
          </div>
        ) : null}
        {warning ? (
          <div data-testid="move-coin-fee-coin">
            <Say text={warning} />
          </div>
        ) : null}
        {hubs.length > 1 ? (
          <div class="coins">
            <span class="slider-label">{MOVE_HUB_CHOOSE}</span>
            <div class="chips">
              {hubs.map((h) => (
                <button
                  key={h.url}
                  class={h.url === hub?.url ? "coin-chip on" : "coin-chip"}
                  aria-pressed={h.url === hub?.url}
                  disabled={moving}
                  onClick={() => (setHubUrl(h.url), setPicked(null))}
                  data-testid="move-hub-choice"
                >
                  {shortHost(h.url)}
                </button>
              ))}
            </div>
          </div>
        ) : hub ? (
          <Say text={`At ${shortHost(hub.url)}`} />
        ) : null}
        {/* Two to choose from once a contract can be opened with it and adding is possible: else the one there is. */}
        {offer === "both" ? (
          <div class="ways" role="radiogroup" aria-label="How">
            {MOVE_WAYS.map((o) => {
              const recommended = o.way === advice.way && advice.why !== null;
              return (
                <label key={o.way} class={o.way === way ? "way on" : "way"} data-testid={`move-way-${o.way}`}>
                  <input type="radio" name="move-way" checked={o.way === way} disabled={moving} onChange={() => setPicked(o.way)} />
                  <span class="way-text">
                    <span class="entry-title">
                      {o.title}
                      {recommended ? <span class="recommended"> Recommended</span> : null}
                    </span>
                    <span class="entry-sub wrap">{recommended ? advice.why : o.says}</span>
                  </span>
                </label>
              );
            })}
          </div>
        ) : null}
        {way === "add" && fee !== null ? (
          <div data-testid="move-coin-fee">
            <Say text={`Fee ${sat(fee)}`} />
          </div>
        ) : null}
        {offer === "none" ? <Say text={hub?.contracts ? MOVE_COIN_TOO_SMALL : MOVE_HUB_TAKES_NONE} /> : null}
        {failure ? <Problem title="Couldn't move it" failure={failure} /> : null}
        {unprotected && canOpen ? <Button label="Open a contract with it" kind="quiet" onClick={() => setOpening(true)} testid="move-open-instead" /> : null}
        {moving ? <Waited stage={MOVE_SETTING_UP} leave /> : null}
        {offer === "none" ? null : (
          <Actions>
            <Button label={way === "open" ? "Continue" : moveCoinLabel(coin)} onClick={move} disabled={!hub || offer === "reading" || moving} testid="move-in-anyway" />
          </Actions>
        )}
      </div>
    </Sheet>
  );
}
