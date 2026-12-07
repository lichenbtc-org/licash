// What can be done with one coin held onchain, from its own row: open a
// contract with it, send it onchain whole, or move it to Licash without
// protection (and Send's way to move a coin of her choosing). The coin is
// the subject of each, so none picks one for her. Only one sheet shows at a
// time: a choice here switches to its sheet.

import { useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { OfferSheet, useFitting } from "./choose";
import {
  MOVE_COIN_CHOOSE,
  MOVE_COIN_SAYS,
  MOVE_COIN_TITLE,
  coinContract,
  coinWarning,
  largestCoin,
  moveCoinLabel,
} from "./coin-send-logic";
import { failureOf } from "./core";
import { sat, shortHost } from "./format";
import { Actions, Button, Entry, Group, Problem, Say, Sheet } from "./parts";
import { SendCoinSheet } from "./send-coin";
import { explain } from "./send-logic";
import { useRouter } from "./router";
import { heldSub, notOffered } from "./vault-logic";
import type { Activity, Balance, ContractOffer, Hub, SendableCoin } from "./types";

const SEE_VAULT = "See what a contract costs there";

/**
 * Moving a coin to Licash with no contract to recover it, said in words
 * first. One coin moves whole: `coins` has her choose among several (the
 * largest at first), else the one is fixed. Stays open on its work, and on
 * why it failed.
 */
export function MoveCoinSheet(props: { coins: SendableCoin[]; close: () => void; moved: (activity: Activity) => void }) {
  const core = useCore();
  const [chosen, setChosen] = useState<string | null>(() => largestCoin(props.coins)?.coin ?? null);
  const [moving, setMoving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  // A coin spent meanwhile is no longer there to be chosen: the largest left.
  const coin = props.coins.find((c) => c.coin === chosen) ?? largestCoin(props.coins);
  if (!coin) return null;
  const warning = coinWarning(coin);
  const move = async () => {
    setMoving(true);
    setFailure(null);
    try {
      props.moved(await core.call<Activity>("move_coin_to_licash", { coin: coin.coin }));
    } catch (e) {
      setFailure(explain(failureOf(e)));
    } finally {
      setMoving(false);
    }
  };
  return (
    <Sheet title={MOVE_COIN_TITLE} close={props.close} busy={moving}>
      <div data-testid="move-coin">
        <Say text={MOVE_COIN_SAYS} />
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
        {failure ? <Problem title="Couldn't move it" failure={failure} /> : null}
        <Actions>
          <Button label={moveCoinLabel(coin)} kind="danger" onClick={move} disabled={moving} testid="move-in-anyway" />
        </Actions>
      </div>
    </Sheet>
  );
}

type View = "coin" | "open" | "send" | "move";

/** A coin's sheet, opened from its row: a contract with it, sending it, or moving it without protection. */
export function CoinSheet(props: { coin: SendableCoin; close: () => void }) {
  const { coin, close } = props;
  const core = useCore();
  const router = useRouter();
  const [view, setView] = useState<View>("coin");
  const balance = useAnswer<Balance>("balance");
  const offer = useAnswer<ContractOffer | null>("contract_offer");
  const hubs = useAnswer<Hub[]>("hubs");
  const offered = core.caps.vaults && offer?.type === "quoted" ? offer.quote : null;
  const fits = useFitting(offered);
  const contract = coinContract(core.caps.vaults, offer, fits, coin);
  const hubsOpening = core.caps.vaults ? (hubs ?? []).filter((h) => h.contracts) : [];
  const canMove = core.caps.onchain && !!balance && balance.moving === 0;
  if (view === "open" && contract?.kind === "open") return <OfferSheet q={contract.quote} coin={coin.coin} close={close} />;
  if (view === "send") return <SendCoinSheet coin={coin} close={close} />;
  if (view === "move") return <MoveCoinSheet coins={[coin]} close={close} moved={close} />;
  return (
    <Sheet title={sat(coin.value)} close={close}>
      <div data-testid="coin-sheet">
        {contract?.kind === "not-offered" || contract?.kind === "no-fit" ? (
          <>
            <p class="quiet wrap" data-testid="not-offered">
              {notOffered(contract.kind === "no-fit" ? { type: "no_fit" } : contract.why, shortHost)}
            </p>
            {hubsOpening.length ? (
              <Group title="Protect at">
                {hubsOpening.map((h) => (
                  <Entry
                    key={h.url}
                    title={shortHost(h.url)}
                    sub={SEE_VAULT}
                    onClick={() => {
                      close();
                      router.push({ page: "money", sub: heldSub(h.url) });
                    }}
                    testid="protect-at"
                  />
                ))}
              </Group>
            ) : null}
          </>
        ) : null}
        <Actions>
          {contract?.kind === "open" ? <Button label="Open a contract with it" onClick={() => setView("open")} testid="offer-protect" /> : null}
          <Button label="Send onchain" kind={contract?.kind === "open" ? "quiet" : "primary"} onClick={() => setView("send")} testid="coin-send" />
          {canMove ? <Button label={MOVE_COIN_TITLE} kind="quiet" onClick={() => setView("move")} testid="move-in" /> : null}
        </Actions>
      </div>
    </Sheet>
  );
}
