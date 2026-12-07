// Sending one coin onchain, whole (CoinSend.kt, Money.kt, Send.kt): the words, the quote's rows, how it ended and when Send points to the coins.

import { describe, expect, test } from "bun:test";
import {
  COINS_INSTEAD_ACTION,
  COINS_INSTEAD_SAYS,
  COINS_INSTEAD_TITLE,
  COIN_FEE_COIN_SAYS,
  SEE_COINS,
  COIN_SEND_FINAL,
  COIN_SEND_SAYS,
  COIN_SEND_TITLE,
  COIN_SENDING_SAYS,
  MOVE_COIN_CHOOSE,
  MOVE_COIN_SAYS,
  MOVE_COIN_TITLE,
  coinContract,
  largestCoin,
  moveCoinLabel,
  coinQuoteRows,
  coinRow,
  coinWarning,
  coinSentOutcome,
  coinsInstead,
} from "../src/coin-send-logic";
import { noNotesHeld } from "../src/send-logic";
import type { CoinSendQuote, ContractOffer, Failure, SendableCoin } from "../src/types";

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
  test("whatever else it is, it is still a coin that can be sent", () => {
    expect(coinRow({ ...coin, fee_coin: true })).toEqual({ title: "123,456 sat", sub: null });
  });
});

describe("a coin's sheet says of a contract for it", () => {
  const quoted = { type: "quoted", quote: { hub: "https://hub.example", coins: [] } } as unknown as ContractOffer;
  const fits = [{ outpoint: coin.coin, value: coin.value }];
  test("open one where the offer is quoted and a contract takes this coin whole", () => {
    expect(coinContract(true, quoted, fits, coin)).toEqual({ kind: "open", quote: (quoted as { quote: unknown }).quote as never });
  });
  test("that none takes this coin whole where the offer is quoted for another", () => {
    expect(coinContract(true, quoted, [{ outpoint: "other:0", value: 1 }], coin)).toEqual({ kind: "no-fit" });
    expect(coinContract(true, quoted, [], coin)).toEqual({ kind: "no-fit" });
  });
  test("nothing while it is worked out which coins fit", () => {
    expect(coinContract(true, quoted, null, coin)).toBeNull();
  });
  test("why none is offered, the reason or none known", () => {
    expect(coinContract(true, { type: "not_offered", why: { type: "too_little" } }, null, coin)).toEqual({ kind: "not-offered", why: { type: "too_little" } });
    expect(coinContract(true, null, null, coin)).toEqual({ kind: "not-offered", why: null });
  });
  test("nothing where there are no contracts", () => {
    expect(coinContract(false, quoted, fits, coin)).toBeNull();
    expect(coinContract(false, null, null, coin)).toBeNull();
  });
});

describe("moving a coin without protection", () => {
  const coins: SendableCoin[] = [
    { ...coin, coin: "a:0", value: 10_000 },
    { ...coin, coin: "b:0", value: 90_000 },
    { ...coin, coin: "c:0", value: 90_000 },
  ];
  test("the largest coin is chosen first, the first of equals", () => {
    expect(largestCoin(coins)!.coin).toBe("b:0");
    expect(largestCoin([])).toBeNull();
  });
  test("its button names the coin, and the risk is said in words, whole coin never joined", () => {
    expect(moveCoinLabel(coins[1]!)).toBe("Move 90,000 sat");
    expect(MOVE_COIN_SAYS).toContain("it is lost");
    expect(MOVE_COIN_SAYS).toContain("moves in whole, never joined with another");
    expect(MOVE_COIN_SAYS).not.toContain("largest");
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
    for (const id of ["offer-protect", "coin-send", "move-in", "move-in-anyway", "not-offered", "protect-at"]) expect(sheet).toContain(`testid="${id}"`);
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
      { label: "To", value: "bcrt1qrp33…3qzf4jry", tag: "coin-to" },
    ]);
  });
  test("a short address is shown whole", () => {
    expect(coinQuoteRows({ ...quote, to: "bc1qshort" })[2]!.value).toBe("bc1qshort");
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
    ["MOVE_COIN_TITLE", MOVE_COIN_TITLE],
    ["MOVE_COIN_SAYS", MOVE_COIN_SAYS],
    ["MOVE_COIN_CHOOSE", MOVE_COIN_CHOOSE],
  ] as const) {
    test(name, async () => expect(flat(await androidWords("CoinSend.kt", name))).toBe(flat(view)));
  }
  test("the Money page's line on adding", async () => {
    const view = flat(await Bun.file("src/money.tsx").text());
    expect(view).toContain(flat(`const ADD_ONCHAIN = "${await androidWords("Money.kt", "ADD_ONCHAIN")}"`));
  });
});

describe("the page of a payment that finds too little to pay with says the same on both", () => {
  test("its buttons and the way to the coins", async () => {
    const kotlin = await Bun.file(`${ANDROID}/Send.kt`).text();
    const view = await Bun.file("src/send-short.tsx").text();
    for (const label of ["Move to Licash", "Move without protection"]) {
      expect(kotlin).toContain(`"${label}"`);
      expect(view).toContain(`"${label}"`);
    }
    // The coins button beside them, tagged the same.
    expect(kotlin).toContain('testTag("see-coins")');
    expect(view).toContain('testid="see-coins"');
  });
});

describe("a coin's sheet says the same on both", () => {
  test("its buttons and tags", async () => {
    const kotlin = await Bun.file(`${ANDROID}/CoinSend.kt`).text();
    const view = await Bun.file("src/coin-sheet.tsx").text();
    for (const label of ["Open a contract with it", "Send onchain", "Protect at", "Couldn't move it"]) {
      expect(view).toContain(`"${label}"`);
    }
    for (const label of ["Open a contract with it", "Send onchain", "Protect at"]) expect(kotlin).toContain(`"${label}"`);
    for (const id of ["coin-sheet", "move-coin", "move-coin-choice", "move-coin-fee-coin", "move-in-anyway", "offer-protect", "coin-send", "move-in", "not-offered", "protect-at"]) {
      expect(kotlin.includes(`testTag("${id}")`) || kotlin.includes(`tag = "${id}"`)).toBe(true);
      expect(view).toContain(`testid="${id}"`);
    }
  });
});
