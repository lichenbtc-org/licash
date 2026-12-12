// What can be done with one coin held onchain, from its own row: send it
// onchain whole, or move it to Licash (and Send's way to move a coin of her
// choosing, and Home's). The coin is the subject of each, so none picks one
// for her. Only one sheet shows at a time: a choice here switches to its
// sheet. A move made opens its page, to follow it (CoinSend.kt `CoinSheet`).

import { useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { keyOf } from "./everyday";
import { sat } from "./format";
import { MOVE_COIN_NO_HUB } from "./move-in-logic";
import { COIN_USE_SAYS } from "./coin-send-logic";
import { MoveCoinSheet } from "./move-in";
import { Actions, Button, Say, Sheet } from "./parts";
import { SendCoinSheet } from "./send-coin";
import { useRouter } from "./router";
import type { Hub, SendableCoin } from "./types";

type View = "coin" | "send" | "move";

/** A coin's sheet, opened from its row: sending it onchain, or moving it to Licash. */
export function CoinSheet(props: { coin: SendableCoin; close: () => void }) {
  const { coin, close } = props;
  const core = useCore();
  const router = useRouter();
  const hubs = useAnswer<Hub[]>("hubs");
  const [view, setView] = useState<View>("coin");
  if (view === "send") return <SendCoinSheet coin={coin} close={close} />;
  if (view === "move") {
    return (
      <MoveCoinSheet
        coins={[coin]}
        close={close}
        moved={(activity) => {
          close();
          router.push({ page: "details", sub: keyOf(activity) });
        }}
      />
    );
  }
  // With no hub to move it to, there is no way left: said instead (CoinSend.kt `CoinSheet`).
  const hubless = hubs !== null && hubs.length === 0;
  return (
    <Sheet title={sat(coin.value)} close={close}>
      <div data-testid="coin-sheet">
        <Say text={hubless ? MOVE_COIN_NO_HUB : COIN_USE_SAYS} />
        <Actions>
          <Button label="Send onchain" kind="quiet" onClick={() => setView("send")} testid="coin-send" />
          {core.caps.onchain ? <Button label="Open a contract" kind="quiet" disabled={hubless} onClick={() => setView("move")} testid="move-in" /> : null}
        </Actions>
      </div>
    </Sheet>
  );
}
