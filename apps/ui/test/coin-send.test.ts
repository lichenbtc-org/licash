// Sending one coin onchain, whole (CoinSend.kt, Money.kt, Send.kt): the words, the quote's rows, how it ended and when Send points to the coins.

import { describe, expect, test } from "bun:test";
import {
  COINS_INSTEAD_ACTION,
  COINS_INSTEAD_SAYS,
  COINS_INSTEAD_TITLE,
  COIN_SEND_FINAL,
  COIN_SEND_SAYS,
  COIN_SEND_TITLE,
  COIN_SENDING_SAYS,
  coinQuoteRows,
  coinRow,
  coinSentOutcome,
  coinsInstead,
} from "../src/coin-send-logic";
import type { CoinSendQuote, Failure, SendableCoin } from "../src/types";

const coin: SendableCoin = { coin: `${"ab".repeat(32)}:1`, value: 123_456, height: 800_000 };
const quote: CoinSendQuote = { to: "bcrt1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qzf4jry", pays: 120_000, fee: 3_456, fee_rate: 12.5 };
const invalid = (reason: string): Failure => ({ kind: "invalid", message: reason, reason }) as Failure;

describe("a coin that can be sent", () => {
  test("is its amount, and says nothing more once in a block", () => {
    expect(coinRow(coin)).toEqual({ title: "123,456 sat", sub: null });
    expect(coinRow({ ...coin, height: 0 }).sub).toBe("Arriving");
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

describe("when no provider pays an address out", () => {
  test("Send points to the coins if there are some", () => {
    const none = invalid("no swap provider found pays 5000 sat out on Bitcoin now");
    expect(coinsInstead(none, 1)).toBe(true);
    expect(coinsInstead(none, 0)).toBe(false);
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
  ] as const) {
    test(name, async () => expect(flat(await androidWords("CoinSend.kt", name))).toBe(flat(view)));
  }
  test("the Money page's line on adding", async () => {
    const view = flat(await Bun.file("src/money.tsx").text());
    expect(view).toContain(flat(`const ADD_ONCHAIN = "${await androidWords("Money.kt", "ADD_ONCHAIN")}"`));
  });
});
