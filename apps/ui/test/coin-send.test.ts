// Sending one coin onchain, whole (CoinSend.kt, Money.kt, Send.kt): the words, the quote's rows, how it ended and when Send points to the coins.

import { describe, expect, test } from "bun:test";
import {
  COINS_INSTEAD_ACTION,
  COINS_INSTEAD_SAYS,
  COINS_INSTEAD_TITLE,
  COIN_FEE_COIN_SAYS,
  COIN_FEE_COIN_NO_RESERVE_SAYS,
  SEE_COINS,
  COIN_SEND_FINAL,
  COIN_SEND_SAYS,
  COIN_SEND_TITLE,
  COIN_SENDING_SAYS,
  coinQuoteRows,
  coinRow,
  coinWarning,
  coinSentOutcome,
  coinsInstead,
} from "../src/coin-send-logic";
import {
  MOVE_COIN_CHOOSE,
  MOVE_COIN_SAYS,
  MOVE_COIN_TITLE,
  MOVE_HUB_CHOOSE,
  MOVE_SETTING_UP,
  canOpenWith,
  defaultMoveHub,
  largestCoin,
  moveAdvice,
  moveCoinLabel,
  moveHubs,
  moveOffer,
} from "../src/move-in-logic";
import { noNotesHeld } from "../src/send-logic";
import { notOffered } from "../src/vault-logic";
import type { CoinSendQuote, ContractQuote, Failure, Hub, SendableCoin } from "../src/types";

const coin: SendableCoin = { coin: `${"ab".repeat(32)}:1`, value: 123_456, height: 800_000, fee_coin: false };
const quote: CoinSendQuote = { to: "bcrt1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qzf4jry", pays: 120_000, fee: 3_456, fee_rate: 12.5 };
const invalid = (reason: string): Failure => ({ kind: "invalid", message: reason, reason }) as Failure;

describe("a coin that can be sent", () => {
  test("is its amount, and says nothing more once in a block", () => {
    expect(coinRow(coin)).toEqual({ title: "123,456 sat", sub: null });
    expect(coinRow({ ...coin, height: 0 }).sub).toBe("Arriving");
  });
});

describe("the coin held back for a forced close's fees", () => {
  test("is warned about before it is sent, in a line of its own", () => {
    expect(coinWarning(coin)).toBeNull();
    expect(coinWarning({ ...coin, fee_coin: true })).toBe("This coin pays the fees if a contract has to be closed without the hub. Without it, a forced close may have to wait for another coin.");
  });
  test("where a contract has no reserve, it says that without coins onchain no forced close can start", () => {
    expect(coinWarning({ ...coin, fee_coin: true }, true)).toBe(COIN_FEE_COIN_NO_RESERVE_SAYS);
    expect(COIN_FEE_COIN_NO_RESERVE_SAYS).toContain("no reserve");
    expect(COIN_FEE_COIN_NO_RESERVE_SAYS).toContain("can't force it closed at all");
    expect(coinWarning(coin, true)).toBeNull();
  });
  test("whatever else it is, it is still a coin that can be sent", () => {
    expect(coinRow({ ...coin, fee_coin: true })).toEqual({ title: "123,456 sat", sub: null });
  });
});

describe("a contract opens with a coin", () => {
  const hub = (url: string, over: Partial<Hub> = {}): Hub =>
    ({ url, contracts: null, fee_base_msat: 0, fee_ppm: 0, fee_output_msat: 0, silent: false, mailbox: false, lock_fee: { base_msat: 0, ppm: 0 }, refund_fee: { base_msat: 0, ppm: 0 }, ...over }) as Hub;
  const opens = hub("https://hub.example", { contracts: { cap: 4096 } as never });
  const quote = { hub: "https://hub.example" } as ContractQuote;
  const fits = [{ outpoint: coin.coin, value: coin.value }];
  test("only where the hub has room and its quote takes this coin whole", () => {
    expect(canOpenWith(opens, "open", quote, fits, coin)).toBe(true);
    expect(canOpenWith(opens, "open", quote, [{ outpoint: "other:0", value: 1 }], coin)).toBe(false);
    expect(canOpenWith(opens, "open", quote, [], coin)).toBe(false);
  });
  test("not before the quote or the room is read", () => {
    expect(canOpenWith(opens, "open", null, fits, coin)).toBe(false);
    expect(canOpenWith(opens, "open", quote, null, coin)).toBe(false);
    expect(canOpenWith(opens, null, quote, fits, coin)).toBe(false);
  });
  test("not at a hub that opens none, or says it is full or cannot fund", () => {
    expect(canOpenWith(hub("https://a.example"), "open", quote, fits, coin)).toBe(false);
    expect(canOpenWith(opens, "full", quote, fits, coin)).toBe(false);
    expect(canOpenWith(opens, "unfunded", quote, fits, coin)).toBe(false);
  });
  test("a coin is offered only the ways that can be done", () => {
    expect(moveOffer(true, true, true)).toBe("both");
    expect(moveOffer(true, false, false)).toBe("add");
    expect(moveOffer(false, true, true)).toBe("open");
    expect(moveOffer(false, false, true)).toBe("none");
    expect(moveOffer(false, false, false)).toBe("reading");
  });
  test("a coin moves to hubs that open contracts", () => {
    const a = hub("https://a.example", { contracts: { cap: 1 } as never });
    expect(moveHubs([a, hub("https://c.example"), opens])).toEqual([a, opens]);
    // None says so: all, a swap provider may take it for one that does not.
    expect(moveHubs([hub("https://c.example")])).toEqual([hub("https://c.example")]);
  });
  test("the hub to start at is one with room, else the first", () => {
    const a = hub("https://a.example", { contracts: { cap: 1 } as never });
    const b = hub("https://b.example", { contracts: { cap: 1 } as never });
    const c = hub("https://c.example");
    expect(defaultMoveHub([a, b, c], { [c.url]: 5000 }, 5000)).toBe(c);
    expect(defaultMoveHub([a, b, c], { [a.url]: 9000, [c.url]: 9000 }, 5000)).toBe(a);
    expect(defaultMoveHub([a, b, c], { [a.url]: 4999 }, 5000)).toBe(a);
    expect(defaultMoveHub([a], {}, 5000)).toBe(a);
    expect(defaultMoveHub([], {}, 5000)).toBeNull();
  });
  test("adding is recommended when the contracts have room, else a contract when one opens", () => {
    expect(moveAdvice(true, true, true, false)).toEqual({ way: "add", why: "Your contract covers it" });
    expect(moveAdvice(true, false, true, false)).toEqual({ way: "add", why: "Your contract covers it" });
    expect(moveAdvice(false, true, true, false)).toEqual({ way: "open", why: "Your contracts would not cover it" });
    expect(moveAdvice(false, true, false, false)).toEqual({ way: "open", why: "No contract covers it yet" });
    expect(moveAdvice(false, false, true, false)).toEqual({ way: "add", why: null });
  });
  test("a costly contract is never recommended, and says why as Home does", () => {
    const why = notOffered({ type: "costly" }, () => "");
    expect(moveAdvice(false, true, true, true)).toEqual({ way: "add", why });
    expect(moveAdvice(false, true, false, true)).toEqual({ way: "add", why });
    expect(moveAdvice(true, true, true, true)).toEqual({ way: "add", why: "Your contract covers it" });
    expect(moveAdvice(false, false, true, true)).toEqual({ way: "add", why: null });
  });
});

describe("moving a coin to Licash", () => {
  const coins: SendableCoin[] = [
    { ...coin, coin: "a:0", value: 10_000 },
    { ...coin, coin: "b:0", value: 90_000 },
    { ...coin, coin: "c:0", value: 90_000 },
  ];
  test("the largest coin is chosen first, the first of equals", () => {
    expect(largestCoin(coins)!.coin).toBe("b:0");
    expect(largestCoin([])).toBeNull();
  });
  test("its button names the coin, and the sheet says one short line", () => {
    expect(moveCoinLabel(coins[1]!)).toBe("Move 90,000 sat");
    expect(moveCoinLabel(coins[1]!, true)).toBe("Use this coin");
    expect(MOVE_COIN_SAYS).toBe("Move it to Licash to use it there.");
    expect(MOVE_COIN_TITLE).toBe("Move to Licash");
  });
  test("the fee coin is warned about beside the button that spends it, after the choices", async () => {
    const view = await Bun.file("src/move-in.tsx").text();
    expect(view.indexOf("move-coin-fee-coin")).toBeGreaterThan(view.indexOf("move-hub-choice"));
    expect(view.indexOf("move-coin-fee-coin")).toBeLessThan(view.indexOf("move-in-anyway"));
    const kotlin = await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/MoveIn.kt").text();
    expect(kotlin.indexOf("move-coin-fee-coin")).toBeGreaterThan(kotlin.indexOf("move-hub-choice"));
    expect(kotlin.indexOf("move-coin-fee-coin")).toBeLessThan(kotlin.indexOf("move-in-anyway"));
  });
  test("the fee coin is warned about as it is when sent", () => {
    expect(coinWarning({ ...coins[0]!, fee_coin: true })).toBe(COIN_FEE_COIN_SAYS);
  });
});

describe("Money's onchain page leaves what is done with a coin to the coin", () => {
  test("no page-level button to protect or add: a coin's sheet has them", async () => {
    const page = await Bun.file("src/money.tsx").text();
    const sheet = await Bun.file("src/coin-sheet.tsx").text();
    for (const id of ["offer-protect", "move-in", "move-in-anyway", "not-offered", "protect-at"]) expect(page).not.toContain(`"${id}"`);
    for (const id of ["coin-send", "move-in"]) expect(sheet).toContain(`testid="${id}"`);
    // The contract, the hub and the way are chosen in the move's chooser, not on the coin's sheet.
    for (const id of ["offer-protect", "protect-at"]) expect(sheet).not.toContain(`"${id}"`);
    expect(page).toContain("<CoinSheet");
  });
  test("a contract opened from a coin is not declined, only closed", async () => {
    const choose = await Bun.file("src/choose.tsx").text();
    expect(choose).toContain("props.coin\n          ? undefined");
  });
});

describe("what sending it shows", () => {
  test("what they get, the fee with its share of the coin, and where to", () => {
    expect(coinQuoteRows(quote)).toEqual([
      { label: "They get", value: "120,000 sat", tag: "coin-pays" },
      { label: "Fee", value: "3,456 sat · 2.8%", tag: "coin-fee" },
      { label: "To", value: quote.to, tag: "coin-to" },
    ]);
  });
  test("sent says the amount; not taken yet is under way, not a failure", () => {
    expect(coinSentOutcome({ txid: "t", sent: true }, quote)).toEqual({ mark: "done", title: "Sent", line: "120,000 sat" });
    expect(coinSentOutcome({ txid: "t", sent: false }, quote)).toEqual({ mark: "waiting", title: "Sending", line: "Bitcoin did not take it yet. The app tries again on its own." });
  });
});

describe("when Licash cannot pay an address", () => {
  test("no provider paying it out points to the coins if there are some", () => {
    const none = invalid("no swap provider found pays 5000 sat out on Bitcoin now");
    expect(coinsInstead(none, 1)).toBe(true);
    expect(coinsInstead(none, 0)).toBe(false);
  });
  test("so does no hub holding notes to pay it from", () => {
    const nothing = invalid("no hub trusted holds notes");
    expect(noNotesHeld(nothing)).toBe(true);
    expect(coinsInstead(nothing, 2)).toBe(true);
    expect(coinsInstead(nothing, 0)).toBe(false);
    expect(noNotesHeld(invalid("no hub trusted holds notes, really"))).toBe(false);
  });
  test("too little in the balance is not that outcome: its page offers the coins beside adding", () => {
    expect(coinsInstead({ kind: "insufficient", message: "x" } as Failure, 3)).toBe(false);
    expect(SEE_COINS).toBe("Send a coin onchain instead");
  });
  test("any other failure is said as it is", () => {
    expect(coinsInstead(invalid("That is not a Bitcoin address."), 3)).toBe(false);
    expect(coinsInstead({ kind: "unavailable", message: "no swap provider found pays 5000 sat out on Bitcoin now" } as Failure, 3)).toBe(false);
    expect(coinsInstead({ kind: "insufficient", message: "x" } as Failure, 3)).toBe(false);
  });
});

// ---- Android says the same ----

const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet/ui";
const flat = (text: string) => text.replace(/\\"/g, '"').replace(/"\s*\+\s*"/g, "").replace(/\s+/g, " ");
async function androidWords(file: string, name: string): Promise<string> {
  const source = await Bun.file(`${ANDROID}/${file}`).text();
  const found = new RegExp(`val ${name} =\\s*((?:"(?:[^"\\\\\\n]|\\\\.)*"\\s*\\+?\\s*)+)`).exec(source);
  if (!found) throw new Error(`${name} is not in ${file}`);
  return (found[1]!.match(/"((?:[^"\\\n]|\\.)*)"/g) ?? []).map((s) => s.slice(1, -1)).join("");
}

describe("the words are Android's", () => {
  for (const [name, view] of [
    ["COIN_SEND_TITLE", COIN_SEND_TITLE],
    ["COIN_SEND_SAYS", COIN_SEND_SAYS],
    ["COIN_SEND_FINAL", COIN_SEND_FINAL],
    ["COIN_SENDING_SAYS", COIN_SENDING_SAYS],
    ["COINS_INSTEAD_TITLE", COINS_INSTEAD_TITLE],
    ["COINS_INSTEAD_SAYS", COINS_INSTEAD_SAYS],
    ["COINS_INSTEAD_ACTION", COINS_INSTEAD_ACTION],
    ["SEE_COINS", SEE_COINS],
    ["COIN_FEE_COIN_SAYS", COIN_FEE_COIN_SAYS],
  ] as const) {
    test(name, async () => expect(flat(await androidWords("CoinSend.kt", name))).toBe(flat(view)));
  }
  for (const [name, view] of [
    ["MOVE_COIN_TITLE", MOVE_COIN_TITLE],
    ["MOVE_COIN_SAYS", MOVE_COIN_SAYS],
    ["MOVE_COIN_CHOOSE", MOVE_COIN_CHOOSE],
    ["MOVE_HUB_CHOOSE", MOVE_HUB_CHOOSE],
  ] as const) {
    test(name, async () => expect(flat(await androidWords("MoveIn.kt", name))).toBe(flat(view)));
  }
  test("what a move waits on is said as the engine says it", async () => {
    const engine = await Bun.file(`${ANDROID}/../Engine.kt`).text();
    expect(engine).toContain(`MOVE_SETTING_UP = "${MOVE_SETTING_UP}"`);
  });
  test("the Money page's line on adding", async () => {
    const view = flat(await Bun.file("src/money.tsx").text());
    expect(view).toContain(flat(`const ADD_ONCHAIN = "${await androidWords("Money.kt", "ADD_ONCHAIN")}"`));
  });
});

describe("the page of a payment that finds too little to pay with says the same on both", () => {
  test("its buttons and the way to the coins", async () => {
    const kotlin = await Bun.file(`${ANDROID}/Send.kt`).text();
    const view = await Bun.file("src/send-short.tsx").text();
    expect(kotlin).toContain('"Open a contract"');
    expect(view).toContain('"Open a contract"');
    expect(kotlin).not.toContain("Move without protection");
    expect(view).not.toContain("Move without protection");
    // The coins button beside them, tagged the same.
    expect(kotlin).toContain('testTag("see-coins")');
    expect(view).toContain('testid="see-coins"');
  });
});

describe("a coin's sheet says the same on both", () => {
  test("its buttons and tags", async () => {
    const kotlin = await Bun.file(`${ANDROID}/CoinSend.kt`).text();
    const view = await Bun.file("src/coin-sheet.tsx").text();
    for (const label of ["Send onchain", "Open a contract"]) {
      expect(view).toContain(`"${label}"`);
      expect(kotlin).toContain(`"${label}"`);
    }
    for (const id of ["coin-sheet", "coin-send", "move-in"]) {
      expect(kotlin.includes(`testTag("${id}")`) || kotlin.includes(`tag = "${id}"`)).toBe(true);
      expect(view).toContain(`testid="${id}"`);
    }
  });
  test("the chooser's labels and tags", async () => {
    const kotlin = await Bun.file(`${ANDROID}/MoveIn.kt`).text();
    const view = await Bun.file("src/move-in.tsx").text();
    const logic = await Bun.file("src/move-in-logic.ts").text();
    for (const label of ["Add to balance", "Open a contract", "Recommended", "Couldn't move it"]) {
      if (label !== "Couldn't move it") expect(kotlin).toContain(`"${label}"`);
      expect(view + logic).toContain(label);
    }
    for (const id of ["move-coin", "move-coin-choice", "move-coin-fee-coin", "move-hub-choice", "move-in-anyway"]) {
      expect(kotlin).toContain(`testTag("${id}")`);
      expect(view.includes(`data-testid="${id}"`) || view.includes(`testid="${id}"`)).toBe(true);
    }
    for (const said of ["This coin is too small to bring in here.", "This hub takes no coins now."]) {
      expect(kotlin).toContain(`"${said}"`);
      expect(logic).toContain(`"${said}"`);
    }
    for (const reason of ["Your contract covers it", "Your contracts would not cover it", "No contract covers it yet"]) {
      expect(kotlin).toContain(`"${reason}"`);
      expect(logic).toContain(`"${reason}"`);
    }
  });
});
