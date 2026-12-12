import { describe, expect, test } from "bun:test";
import { charge, paying, percent, span } from "../src/format";
import { appBudget, appWords, DEFAULT_APP_BUDGET_SAT, needsScript, rulesOf, rulesWords, zapKeyWords } from "../src/settings-apps";
import { aboutHub, hubSub, noRoom, raises } from "../src/settings-hubs";
import { bitcoinStatus, titleOf, torSwitch, torWord } from "../src/settings";
import { SLIDES } from "../src/tour";
import { contractQuote, feesRaised, found, hubWithVaults } from "./fixtures";

const terms = { ...hubWithVaults.contracts!, range: contractQuote.range! };

describe("what a hub charges", () => {
  test("words rates as Android does", () => {
    expect(percent(1000)).toBe("0.1%");
    expect(charge({ base_msat: 0, ppm: 0 })).toBe("None");
    expect(charge({ base_msat: 1000, ppm: 0 })).toBe("1 sat");
    expect(charge({ base_msat: 0, ppm: 1000 })).toBe("0.1%");
    expect(charge({ base_msat: 1000, ppm: 1000 })).toBe("1 sat + 0.1%");
  });

  test("adds the fee of each note made", () => {
    expect(paying({ fee_base_msat: 0, fee_output_msat: 100 })).toBe("0.1 sat a note");
    expect(paying({ fee_base_msat: 1000, fee_output_msat: 1000 })).toBe("1 sat + 1 sat a note");
  });

  test("summarizes a hub in a line", () => {
    const hub = found[0]!.hub;
    expect(aboutHub({ ...hub, fee_base_msat: 0, contracts: null })).toBe("No fee");
    expect(aboutHub({ ...hub, fee_base_msat: 1000, contracts: terms })).toBe("Fee 1 sat · Contracts");
  });

  test("says why a hub is no place for a vault, only where vaults are made", () => {
    const hub = { ...found[0]!.hub, contracts: null };
    expect(noRoom(hub, true)).toBe("It opens no contracts.");
    expect(noRoom(hub, false)).toBeNull();
    expect(noRoom({ ...hub, contracts: terms }, true)).toBeNull();
  });

  test("lists only the fees a hub raised", () => {
    const raised = { ...feesRaised[0]!, agreed: feesRaised[0]!.charged };
    expect(raises(raised)).toEqual([]);
    expect(raises({ ...raised, agreed: { ...raised.agreed, output_msat: raised.charged.output_msat + 1000 } }).map((r) => r.what)).toEqual(["Each note made"]);
  });

  test("a hub's route round trips its address", () => {
    const url = "http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion:8080";
    expect(titleOf(hubSub(url))).toBe("qydin6is….onion:8080");
  });
});

describe("spans", () => {
  test("take the largest unit they fill", () => {
    expect(span(850)).toBe("1 s");
    expect(span(90_000)).toBe("2 min");
    expect(span(3_600_000)).toBe("1 hour");
    expect(span(172_800_000)).toBe("2 days");
  });
});

describe("network words", () => {
  test("says how far Bitcoin is followed", () => {
    const scan = { from: 1, next: 5, height: 20, tweaks: true, found: 0, found_value: 0 };
    expect(bitcoinStatus({ scan: null }, false)).toEqual({ word: "Connecting" });
    expect(bitcoinStatus({ scan: null }, false, false)).toEqual({ word: "Not used yet" });
    expect(bitcoinStatus({ scan }, false)).toEqual({ word: "Checking", detail: undefined });
    expect(bitcoinStatus({ scan }, true)).toEqual({ word: "Checking", detail: "Block 5 of 20" });
    expect(bitcoinStatus({ scan: { ...scan, next: 21 } }, true)).toEqual({ word: "Up to date", detail: "Block 20" });
  });

  test("says how Tor stands", () => {
    expect(torWord(null)).toBe("Starting");
    expect(torWord({ percent: 100, ready: true, summary: "", blocked: null })).toBe("Connected");
    expect(torWord({ percent: 10, ready: false, summary: "", blocked: "no route" })).toBe("Stuck");
    expect(torWord({ percent: 45, ready: false, summary: "", blocked: null })).toBe("45%");
  });

  test("shows the Tor switch as turned at once, and not to be turned again meanwhile", () => {
    expect(torSwitch(false, null)).toEqual({ on: false, busy: false });
    expect(torSwitch(false, true)).toEqual({ on: true, busy: true });
    expect(torSwitch(true, false)).toEqual({ on: false, busy: true });
    expect(torSwitch(true, null)).toEqual({ on: true, busy: false });
  });
});

describe("connected apps", () => {
  test("words top-up rules, in msat from sats typed", () => {
    expect(rulesOf("1,000", "5000", "10000", "")).toEqual({ below_msat: 1_000_000, up_to_msat: 5_000_000, daily_msat: 10_000_000, max_fee_msat: null });
    expect(rulesOf("1000", "5000", "10000", "20")?.max_fee_msat).toBe(20_000);
    expect(rulesOf("5000", "1000", "10000", "")).toBeNull();
    expect(rulesOf("1000", "5000", "", "")).toBeNull();
    expect(rulesOf("1000", "5000", "10000", "x")).toBeNull();
    expect(rulesOf("0.5", "1.5", "10", "")).toEqual({ below_msat: 500, up_to_msat: 1_500, daily_msat: 10_000, max_fee_msat: null });
    expect(rulesOf("1", "2", "10", "0.25")?.max_fee_msat).toBe(250);
    expect(rulesOf("1", "2", "10", "0")).toBeNull();
    expect(rulesOf("1", "1.0005", "10", "")).toBeNull();
    expect(rulesWords(null)).toBe("Topped up by hand");
    expect(rulesWords({ below_msat: 1000, up_to_msat: 5000, daily_msat: 10000, max_fee_msat: null })).toBe("Below 1 sat, up to 5 sat, 10 sat a day at most");
  });

  test("words what an app may do", () => {
    const app = { key: "k", name: "A", pay: true, receive: false, max_payment_msat: null, budget_msat: null, period: null, spent_msat: 0, expires_at: null, revoked: false, created_at: 0 };
    expect(appWords(app)).toBe("Pays");
    expect(appWords({ ...app, pay: false, receive: true })).toBe("Is paid");
    expect(appWords({ ...app, receive: true })).toBe("Pays and is paid");
    expect(appWords({ ...app, revoked: true })).toBe("Revoked");
    const budgeted = { ...app, budget_msat: 100_000, spent_msat: 20_000 };
    expect(appWords({ ...budgeted, period: "weekly" })).toBe("Pays, 20 sat of 100 sat a week");
    expect(appWords({ ...budgeted, period: "never" })).toBe("Pays, 20 sat of 100 sat");
  });

  test("words a zap key short, or none", () => {
    expect(zapKeyWords(null)).toBe("None");
    expect(zapKeyWords("npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6")).toBe("npub180cvv07…yjh6w6");
  });

  test("connects an app that pays with 10,000 sat a week unless another budget is typed, never unlimited", () => {
    expect(DEFAULT_APP_BUDGET_SAT).toBe("10000");
    expect(appBudget(true, DEFAULT_APP_BUDGET_SAT, "weekly")).toEqual({ budget_msat: 10_000_000, period: "weekly" });
    expect(appBudget(true, "  ", "weekly")).toEqual({ budget_msat: 10_000_000, period: "weekly" });
    expect(appBudget(true, "500", "daily")).toEqual({ budget_msat: 500_000, period: "daily" });
    expect(appBudget(true, "2.5", "daily")).toEqual({ budget_msat: 2_500, period: "daily" });
    expect(appBudget(true, "lots", "weekly")).toBeNull();
    expect(appBudget(true, "0", "weekly")).toBeNull();
    expect(appBudget(false, "", "weekly")).toEqual({ budget_msat: null, period: "weekly" });
  });

  test("asks which address a cold key is for only when an extended key does not say", () => {
    expect(needsScript("xpub6CUG")).toBe(true);
    expect(needsScript(" tpubD6N")).toBe(true);
    expect(needsScript("zpub6r")).toBe(false);
  });
});

describe("the tour", () => {
  test("has Android's five slides", () => {
    expect(SLIDES.map((s) => s.title)).toEqual([
      "Bitcoin is like gold",
      "A gold bar for a loaf of bread?",
      "So people pay with digital cash",
      "Yours is backed by a contract",
      "Your contract protects your balance",
    ]);
  });
  test("says a token is only a promise, and what the contract does for the balance (TourTest.kt)", () => {
    expect(SLIDES[1]!.line).toBe("Paying onchain is slow, costs a fee, and is public.");
    expect(SLIDES[2]!.line).toContain("only a promise (an IOU)");
    expect(SLIDES.some((s) => /token|vault/i.test(`${s.title} ${s.line}`))).toBe(false);
    expect(SLIDES.some((s) => s.line.includes("only its promise"))).toBe(false);
    expect(SLIDES[3]!.line).toBe("Real bitcoin is locked for you alone. If the hub fails, you take your balance back onchain.");
  });
});
