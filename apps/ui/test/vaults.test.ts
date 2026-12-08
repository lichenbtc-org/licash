import { describe, expect, test } from "bun:test";
import { contract, contractQuote, exits, forceFees, hubWithFixedVault, hubWithVaults, recovery, safety } from "./fixtures";
import { stepIcon, stepWords } from "../src/vaults";
import {
  anyNoReserve,
  balanceHub,
  hasNoReserve,
  blocksSpan,
  consentProblem,
  coverAfter,
  cover,
  renewal,
  OUTPUT_MEANS,
  denominationsSaid,
  depositSplit,
  exitNeedsYou,
  exitSays,
  forceFeeWarnings,
  forcing,
  fundingStage,
  hubCover,
  liveRoom,
  protectedNow,
  protectLabel,
  roomFor,
  ROOMY,
  markOf,
  marginOf,
  notOffered,
  renewing,
  CASH_OUT_WHEN,
  CLOSE_WHEN,
  closeGets,
  closeMeans,
  safetyStatus,
  splitFraction,
  stepTitle,
  quietStep,
  smallestContract,
  preparingSays,
  preparingStalled,
  PREPARING_RESTART,
  PREPARING_STALLED,
  STALL_MS,
  watchPreparing,
  type PreparingWatch,
  stageSays,
  setupSays,
  openingBar,
  SETUP_STEPS,
  sized,
  stepNumber,
  timeLeft,
  suggestProtecting,
  transferred,
  vaultStep,
  DEFAULT_EXIT_MARGIN,
} from "../src/vault-logic";
import type { Balance, Contract, Contracts, ContractRange, Hub } from "../src/types";
import { balance, found, inspection } from "./fixtures";

const protecting = (over: Partial<Contract> = {}): Contract => ({ ...contract, state: { type: "protecting" }, step: null, transfer: null, ...over });
const range = contractQuote.range!;
/** A hub's vaults as the host sends them (the Rust record, tests/view.rs), of `range`. */
const terms = (r: ContractRange, over: Partial<Contracts> = {}): Contracts => ({ ...hubWithVaults.contracts!, range: r, ...over });
const hubWith = (over: Partial<Hub> = {}): Hub => ({ ...found[0]!.hub, url: "https://hub.example", contracts: terms(range), ...over });

describe("a vault as a card", () => {
  test("says where it stands and how long it has", () => {
    const c = cover(protecting({ renew_by: 900_000, protects_until: 901_000, closes_at: 902_016 }), 899_000);
    expect(c).toMatchObject({ stands: "Live", on: true, runs: true, held: true, failed: false });
    // One line: the time to renew by, and the day.
    expect(c.left).toMatch(/^7 days left · renew by [A-Z][a-z]{2} \d{1,2}(, \d{4})?$/);
    expect(c.ends).toBe("21 days");
  });
  test("past its renew-by block it says so, and once ending when its reserve comes back", () => {
    expect(cover(protecting({ renew_by: 898_000, protects_until: 901_000 }), 899_000).left).toBe("Renew now");
    const ending = cover(protecting({ state: { type: "ending" }, closes_at: 902_016 }), 899_000);
    expect(ending.left).toMatch(/^Reserve back around [A-Z][a-z]{2} \d{1,2}(, \d{4})?$/);
    expect(cover(protecting({ state: { type: "ending" }, closes_at: 899_000 }), 899_000).left).toBeNull();
  });
  test("a vault whose terms are not read is renewed by the block it stops protecting", () => {
    expect(renewal(protecting({ renew_by: 0, protects_until: 901_000 }))).toBe(901_000);
    expect(renewal(protecting({ renew_by: 900_000, protects_until: 901_000 }))).toBe(900_000);
  });
  test("says nothing of time while the chain is unknown", () => {
    expect(cover(protecting(), 0)).toMatchObject({ left: null, ends: null });
  });
  test("a vault being set up, ended or failed holds nothing of its own", () => {
    expect(cover(protecting({ state: { type: "opening" } }), 1)).toMatchObject({ stands: "Setting up", runs: true, held: false });
    expect(cover(protecting({ state: { type: "closed" } }), 1)).toMatchObject({ stands: "Ended", runs: false, held: false });
    expect(cover(protecting({ state: { type: "failed", reason: "x" } }), 1)).toMatchObject({ failed: true, stands: "Failed" });
    expect(cover(protecting({ state: { type: "ending" } }), 1)).toMatchObject({ held: true, on: false });
  });
  test("a test vault is told apart", () => {
    expect(cover(protecting({ mock: true }), 1).stands).toBe("Protecting");
  });
  test("steps of setting up", () => {
    expect(setupSays({ type: "preparing", seconds: 125 })).toBe("Preparing the contract");
    expect(setupSays({ type: "confirming", confirmations: 0 })).toBe("Waiting for Bitcoin");
    expect(setupSays({ type: "confirming", confirmations: 1 })).toBe("Confirming");
    expect(setupSays({ type: "terms" })).toBe("Asking the hub");
    expect(setupSays({ type: "uploading" })).toBe("Sending to the hub");
    expect(stepNumber({ type: "terms" })).toBe(1);
    expect(stepNumber({ type: "confirming", confirmations: 0 })).toBe(SETUP_STEPS);
  });
  test("what a transfer says, for advanced mode", () => {
    expect(transferred({ bytes: 12_000_000, expected: 100_000_000, expected_known: true, seconds: 8 })).toBe("12.0 MB of about 100.0 MB · 1.5 MB/s");
    expect(transferred({ bytes: 12_000_000, expected: 100_000_000, expected_known: true, seconds: 8 }, true)).toBe("12.0 MB of about 100.0 MB");
    const guess = { bytes: 5_000_000, seconds: 10, expected: 251_000_000, expected_known: false };
    expect(sized(guess)).toBe(false);
    expect(transferred(guess)).toBe("5.0 MB sent · 0.5 MB/s");
    expect(transferred({ bytes: 100_000, expected: 250_000_000, expected_known: true, seconds: 48 })).toBe("0.1 MB of about 250.0 MB · 2 kB/s");
  });
  test("the time left is the core's estimate, never zero (Words.kt timeLeft)", () => {
    expect(timeLeft(900)).toBe("About 15 min left");
    expect(timeLeft(60)).toBe("About 1 min left");
    expect(timeLeft(90)).toBe("About 2 min left");
    expect(timeLeft(59)).toBe("Less than a minute left");
    expect(timeLeft(0)).toBe("Less than a minute left");
    expect(timeLeft(89 * 60)).toBe("About 89 min left");
    expect(timeLeft(90 * 60)).toBe("About 2 hours left");
    expect(timeLeft(3 * 3600)).toBe("About 3 hours left");
  });
  test("the bar is the core's progress (Words.kt openingBar)", () => {
    const opening = { ...protecting(), progress: 0, state: { type: "opening" } } as Contract;
    expect(openingBar(opening)).toBe(0);
    expect(openingBar({ ...opening, progress: 250 })).toBe(0.25);
    expect(openingBar({ ...opening, progress: 5_000 })).toBe(1);
  });
  test("spans of blocks", () => {
    expect(blocksSpan(0)).toBe("now");
    expect(blocksSpan(6)).toBe("1 hour");
    expect(blocksSpan(2016)).toBe("14 days");
    expect(blocksSpan(2, 30)).toBe("1 min");
  });
});

describe("a forced close", () => {
  test("may be given up only while claimed and not final", () => {
    expect(forcing({ ...recovery, stage: "claimed" }, 100).revocable).toBe(true);
    expect(forcing({ ...recovery, stage: "claimed", irrevocable: true }, 100).revocable).toBe(false);
    expect(forcing({ ...recovery, stage: "requested" }, 100).revocable).toBe(false);
  });
  test("says what it waits for", () => {
    expect(forcing({ ...recovery, stage: "requested", next_at: 244 }, 100).says).toBe("The hub has 24 hours to answer");
    expect(forcing({ ...recovery, stage: "done", received: 500 }, 0)).toMatchObject({ stands: "Recovered", says: "500 sat back onchain" });
    expect(forcing({ ...recovery, stage: "lost" }, 0).failed).toBe(true);
    // A closing waits on the hub's transaction: with no reserve, nothing of it comes back, and her coins carry it on.
    expect(forcing({ ...recovery, stage: "folding", reserve: 25_000 }, 0).says).toContain("your notes and reserve come back onchain");
    expect(forcing({ ...recovery, stage: "folding", reserve: null }, 0).says).toContain("your notes and reserve come back onchain");
    const none = forcing({ ...recovery, stage: "folding", reserve: 0 }, 0).says!;
    expect(none).not.toContain("and reserve");
    expect(none).toContain("coins of yours onchain");
  });
});

describe("fees of a forced close", () => {
  test("warns that they could not be checked", () => {
    expect(forceFeeWarnings(null)).toEqual(["Fees could not be checked now."]);
  });
  test("warns only of what is tight or short", () => {
    expect(forceFeeWarnings({ ...forceFees, publication: "enough", challenge: "enough", challenge_shortfall: null })).toEqual([]);
    const w = forceFeeWarnings({ ...forceFees, publication: "insufficient", challenge: "tight", challenge_shortfall: 20_000 }, 30_000);
    expect(w).toHaveLength(3);
    expect(w[0]).toContain("below the least the network takes (1 sat/vB)");
    expect(w[1]).toContain("below the 5 sat/vB to confirm within the hour");
    expect(w[2]).toContain("20,000 sat");
    expect(w[2]).toContain("notes of yours at other hubs are cashed out");
  });
  test("a coin short is not made up by notes that are not there", () => {
    expect(forceFeeWarnings({ ...forceFees, challenge_shortfall: 20_000 }, 0).at(-1)).toContain("a challenge pays what your coins hold");
  });
  test("rates to a tenth", () => {
    expect(forceFeeWarnings({ ...forceFees, publication: "unchecked", publication_rate: 2.5 })[0]).toContain("2.5 sat/vB");
  });
  test("a contract with a reserve says it pays the claim; one of an unknown reserve says the same", () => {
    const fees = { ...forceFees, publication: "insufficient" as const };
    expect(forceFeeWarnings(fees, 0, 25_000)[0]).toContain("your reserve pays the claim");
    expect(forceFeeWarnings(fees, 0, null)[0]).toContain("your reserve pays the claim");
  });
  test("a contract with no reserve says her own onchain coins pay the claim, and never a reserve", () => {
    for (const publication of ["insufficient", "tight", "unchecked"] as const) {
      const [said] = forceFeeWarnings({ ...forceFees, publication }, 0, 0);
      expect(said).toContain("paid from your onchain coins");
      expect(said).not.toContain("reserve");
    }
    expect(forceFeeWarnings({ ...forceFees, publication: "enough", challenge: "enough", challenge_shortfall: null }, 0, 0)).toEqual([]);
  });
});

describe("a contract with no reserve of hers", () => {
  test("is told from one with a reserve, and from one not known, which is not none", () => {
    expect(hasNoReserve({ ...contract, reserve: 0 })).toBe(true);
    expect(hasNoReserve({ ...contract, reserve: 25_000 })).toBe(false);
    expect(hasNoReserve({ ...contract, reserve: null })).toBe(false);
  });
  test("is found among those protecting, not among those ended", () => {
    const live: Contract = { ...contract, reserve: 0, state: { type: "protecting" } };
    const ended: Contract = { ...contract, reserve: 0, state: { type: "closed" } };
    expect(anyNoReserve([live])).toBe(true);
    expect(anyNoReserve([ended])).toBe(false);
    expect(anyNoReserve([{ ...live, reserve: 25_000 }])).toBe(false);
    expect(anyNoReserve(null)).toBe(false);
  });
});

describe("coverage", () => {
  test("less than the least payout missing beside a live vault is not said missing", () => {
    const live = [protecting({ hub: "h", cap: 4_000_000, covers_msat: 7_331_000 })];
    const almost = hubCover("h", { hub: "h", available_msat: 7_842_000, pending_msat: 0 }, live, []);
    expect(almost).toMatchObject({ missing: 511, exposed: 0, protectedAll: true });
    expect(almost.says).toBe("All protected, room for 3,992,669 sat more");
    expect(protectLabel(almost, null)).toBe("New contract");
    expect(protectedNow(almost, 7_331_000, 7_842_000)).toBe("7,842 sat");
    expect(suggestProtecting(almost, { contracts: { cap: 100, range: null } } as unknown as Hub, null)).toBe(false);
    const least = hubCover("h", { hub: "h", available_msat: 7_843_000, pending_msat: 0 }, live, []);
    expect(least).toMatchObject({ missing: 512, exposed: 512, protectedAll: false });
    expect(least.says).toBe("7,331 of 7,843 sat protected, 512 sat not");
    expect(protectedNow(least, 7_331_000, 7_843_000)).toBe("7,331 of 7,843 sat");
    // Compared, so to the same decimals.
    expect(protectedNow(least, 7_331_000, 7_331_150)).toBe("7,331.000 of 7,331.150 sat");
    // Nothing protected, or no contract: any amount is said.
    expect(hubCover("h", { hub: "h", available_msat: 100_000, pending_msat: 0 }, [protecting({ hub: "h", cap: 4_000, covers_msat: 0 })], []).says).toBe("100 sat not protected");
    expect(hubCover("h", { hub: "h", available_msat: 100_000, pending_msat: 0 }, [], []).says).toBe("Not protected");
  });
  const holding = { hub: "https://hub.example", available_msat: 80_000_000, pending_msat: 0 };
  test("what a hub's vaults cover of what it holds", () => {
    const c = hubCover("https://hub.example/", holding, [protecting({ hub: "https://hub.example", cap: 50_000, covers_msat: 50_000_000 })], []);
    expect(c).toMatchObject({ held: 80_000, covered: 50_000, missing: 30_000, room: 0 });
    expect(c.says).toBe("50,000 of 80,000 sat protected, 30,000 sat not");
  });
  test("room left and no vault", () => {
    expect(hubCover("h", holding, [], []).says).toBe("Not protected");
    expect(hubCover("h", undefined, [], []).says).toBeNull();
    const c = hubCover("h", { ...holding, hub: "h", available_msat: 10_000_000 }, [protecting({ hub: "h", cap: 100_000, covers_msat: 10_000_000 })], []);
    expect(c.says).toBe("All protected, room for 90,000 sat more");
  });
  test("a vault opening adds to what is covered, capped by what is held", () => {
    const now = hubCover("h", { ...holding, hub: "h" }, [], []);
    const after = coverAfter(now, 100_000, 20_000);
    expect(after).toMatchObject({ held: 100_000, covered: 100_000, missing: 0, caps: 100_000 });
  });
  test("the smallest vault is the range's least cap, else the one fixed vault's (Coverage.kt smallestContract)", () => {
    expect(smallestContract(hubWithVaults)).toBe(10_000);
    expect(smallestContract(hubWithFixedVault)).toBe(10_000);
    expect(smallestContract({ ...hubWithFixedVault, contracts: { ...hubWithFixedVault.contracts!, cap: 77_000 } })).toBe(77_000);
    expect(smallestContract({ ...hubWithVaults, contracts: null })).toBeNull();
    expect(smallestContract(undefined)).toBeNull();
  });
  test("protecting is suggested from the smallest vault, unless dismissed", () => {
    const c = hubCover("h", { ...holding, hub: "h" }, [], []);
    expect(suggestProtecting(c, hubWith({ contracts: terms({ ...range, min_cap: 50_000 }) }), null)).toBe(true);
    expect(suggestProtecting(c, hubWith({ contracts: terms({ ...range, min_cap: 90_000 }) }), null)).toBe(false);
    expect(suggestProtecting(c, hubWith({ contracts: terms({ ...range, min_cap: 50_000 }) }), 80_000)).toBe(false);
    expect(suggestProtecting(c, hubWith({ contracts: null }), null)).toBe(false);
  });
});

describe("a first vault", () => {
  test("the deposit's split, none while it pays for no more than reserve and fee", () => {
    expect(depositSplit(1_000, range)).toBeNull();
    const split = depositSplit(50_000, range)!;
    expect(split).toEqual({ fee: range.fee, reserve: range.reserve, spend: 50_000 - range.reserve - range.fee, interest: range.ppm_year_funded > 0 });
    expect(split.fee + split.reserve + split.spend).toBe(50_000);
    expect(depositSplit(50_000, { ...range, ppm_year_funded: 5_000 })!.interest).toBe(true);
  });
  test("the deposit's split at a hub holding no reserve: all of it but the fee is hers to spend", () => {
    const split = depositSplit(50_000, { ...range, reserve: 0 })!;
    expect(split).toEqual({ fee: range.fee, reserve: 0, spend: 50_000 - range.fee, interest: range.ppm_year_funded > 0 });
    expect(depositSplit(500, { ...range, reserve: 0 })).toBeNull();
  });
  test("a vault is paid for from the balance at a hub that is not full and while the notes cover reserve and fee", () => {
    const need = (range.reserve + range.fee) * 1000;
    expect(balanceHub([hubWith()], need + 1)).toBe("https://hub.example");
    expect(balanceHub([hubWith()], need)).toBeNull();
    expect(balanceHub([hubWith({ contracts: terms(range, { full: true }) })], need * 10)).toBeNull();
    expect(balanceHub([hubWith({ contracts: null })], need * 10)).toBeNull();
  });
  test("a hub fixing its terms has no range to pay for a vault from the balance with (Funding.kt balanceHub)", () => {
    expect(balanceHub([hubWithFixedVault], 10_000_000)).toBeNull();
    expect(balanceHub([hubWithFixedVault, hubWith()], (range.reserve + range.fee) * 1000 + 1)).toBe("https://hub.example");
  });
  test("where the funding stands", () => {
    const b = (over: Partial<Balance>): Balance => ({ ...balance, onchain: 0, kept: 0, ...over });
    expect(fundingStage([], b({}), 0, false)).toBe("waiting");
    expect(fundingStage([], b({}), 5, false)).toBe("seen");
    expect(fundingStage([], b({ onchain: 100 }), 0, false)).toBe("in_block");
    expect(fundingStage([], b({ onchain: 100, kept: 100 }), 0, false)).toBe("waiting");
    expect(fundingStage([protecting({ state: { type: "opening" } })], b({}), 0, false)).toBe("opening");
    expect(fundingStage([protecting()], b({ onchain: 100 }), 0, false)).toBe("ready");
  });
  test("marks: done before, now at, next after; a block and ready are the end", () => {
    expect(markOf("waiting", "seen")).toBe("done");
    expect(markOf("seen", "seen")).toBe("now");
    expect(markOf("opening", "seen")).toBe("next");
    expect(markOf("in_block", "in_block")).toBe("done");
    expect(markOf("ready", "ready")).toBe("done");
  });
});

describe("Home's next step about vaults", () => {
  const bal = (over: Partial<Balance> = {}): Balance => ({ ...balance, onchain: 0, ...over });
  const base = { contracts: [] as Contract[], offered: false, why: null, height: 0, protect: null };
  test("nothing before the balance is known", () => {
    expect(vaultStep({ ...base, balance: null })).toBeNull();
  });
  test("bitcoin that arrived: a vault offered, or why none is", () => {
    expect(vaultStep({ ...base, balance: bal({ onchain: 5000 }), offered: true })).toEqual({ type: "confirm" });
    expect(vaultStep({ ...base, balance: bal({ onchain: 5000 }), why: { type: "too_little" } })).toEqual({ type: "onchain", coin: 5000, why: { type: "too_little" } });
  });
  test("a vault is never offered for bitcoin the live vaults have room to cover: it is moved", () => {
    // The owner's case: a contract protecting at one hub, a coin onchain, an offer at another hub; 55,000 of the onchain is the wallet's own change.
    const coin = bal({ onchain: 87_331, kept: 55_000 });
    const live = [protecting({ hub: "https://hub.example", cap: 131_071, covers_msat: 0 })];
    expect(vaultStep({ ...base, contracts: live, balance: coin, offered: true })).toEqual({ type: "confirm" });
    const room = liveRoom(live, []);
    expect(room).toBe(131_071);
    expect(roomFor(coin, room)).toBe(true);
    const step = vaultStep({ ...base, contracts: live, balance: coin, offered: true, room });
    expect(step).toEqual({ type: "onchain", coin: 32_331, why: null, roomy: true });
    expect(stepWords(step!)).toEqual({ title: "32,331 sat ready to move", line: ROOMY, action: "Move it" });
    // Not enough room for all of it: offered still.
    expect(vaultStep({ ...base, contracts: live, balance: coin, offered: true, room: 32_330 })).toEqual({ type: "confirm" });
    // Only the wallet's own change onchain: nothing waits.
    expect(vaultStep({ ...base, balance: bal({ onchain: 55_000, kept: 55_000 }) })).toBeNull();
  });
  test("the card says what it offers, not a second onchain figure", () => {
    expect(stepWords({ type: "onchain", coin: 105_898, why: null })).toMatchObject({ title: "105,898 sat ready to move", action: "Move it" });
  });
  test("renew a vault ending within two weeks of blocks, unless renewed", () => {
    const c = protecting({ hub: "https://hub.example", renew_by: 1000 + 1500, protects_until: 1000 + 20_000 });
    expect(renewing([c], 1000)).toEqual({ type: "renew", hub: "https://hub.example", blocks: 1500 });
    expect(renewing([c], 0)).toBeNull();
    expect(renewing([c, protecting({ id: "b", hub: "https://hub.example/", renew_by: 1000 + 9000, protects_until: 1000 + 20_000 })], 1000)).toBeNull();
    expect(renewing([c, protecting({ id: "b", hub: "https://hub.example", state: { type: "opening" } })], 1000)).toBeNull();
    expect(renewing([protecting({ renew_by: 1000 + 5000, protects_until: 1000 + 20_000 })], 1000)).toBeNull();
    // Past its renew-by block but protecting still: renew now.
    expect(renewing([protecting({ renew_by: 900, protects_until: 1000 + 20_000 })], 1000)?.blocks).toBe(0);
    // Where its terms are not read, by the block it stops protecting.
    expect(renewing([protecting({ renew_by: 0, protects_until: 1000 + 1500 })], 1000)?.blocks).toBe(1500);
  });
  test("the soonest to end first", () => {
    const a = protecting({ id: "a", hub: "https://a", renew_by: 1800, protects_until: 9000 });
    const b = protecting({ id: "b", hub: "https://b", renew_by: 1200, protects_until: 9000 });
    expect(renewing([a, b], 1000)?.hub).toBe("https://b");
  });
  test("then what a hub holds beyond its vaults", () => {
    const protect = { type: "protect", hub: "https://h", missing: 5000, first: false } as const;
    expect(vaultStep({ ...base, balance: bal(), protect })).toEqual(protect);
  });
  test("words for why no vault is offered", () => {
    const name = (h: string) => h;
    expect(notOffered(null, name)).toBe("Not in Licash yet. Open a contract with it, or move it to Licash to use it there.");
    expect(notOffered({ type: "no_coin" }, name)).toBe(notOffered(null, name));
    expect(notOffered({ type: "no_hub" }, name)).toBe("None of your hubs opens contracts. Move it to Licash to use it there.");
    expect(notOffered({ type: "busy", hub: "x", closing: true }, name)).toBe("Your contract at x is still closing. Move it to Licash, or protect it once that is over.");
    expect(notOffered({ type: "busy", hub: "x", closing: false }, name)).toBe("You have a contract at x already. Move it to Licash to use it there.");
    expect(notOffered({ type: "too_little" }, name)).toBe("Too little for a contract. Move it to Licash to use it there.");
    expect(notOffered({ type: "costly" }, name)).toBe("A contract would cost more than half of it. Move it to Licash to use it there.");
    expect(notOffered({ type: "no_fit" }, name)).toBe("No contract takes this coin whole. See what each hub offers.");
    expect(notOffered({ type: "too_short" }, name)).toBe("No hub offers a contract long enough to be of use. Move it to Licash to use it there.");
    expect(notOffered({ type: "unanswered", hub: "x" }, name)).toBe("x offers no contract right now. Try later, or move it to Licash.");
  });
  test("a coin that arrived is said as one to use in Licash, not as one added to the balance", () => {
    expect(stepWords({ type: "confirm" })).toEqual({ title: "Your bitcoin arrived", line: "Open a contract with it to use it in Licash.", action: "Review" });
    expect(stageSays("in_block", 0)).toBe("Your bitcoin is here. Open your contract to use it in Licash.");
  });
  test("while a contract opens, its coin still onchain gets no card of its own: Home says the opening", () => {
    const opening = { ...base, balance: bal({ onchain: 5000 }), why: { type: "no_coin" } as const, opening: true };
    expect(vaultStep(opening)).toBeNull();
    // Nothing else is hidden by it: what a hub holds beyond its contracts is still said.
    const protect = { type: "protect", hub: "https://h", missing: 5000, first: false } as const;
    expect(vaultStep({ ...opening, protect })).toEqual(protect);
    // Once it is over, the coin is said again.
    expect(vaultStep({ ...opening, opening: false })).toEqual({ type: "onchain", coin: 5000, why: { type: "no_coin" } });
  });
});

describe("exits and consent", () => {
  test("an address and a margin", () => {
    expect(consentProblem("", "")).toContain("Type the address");
    expect(consentProblem("hello", "")).toBe("That is not a Bitcoin address.");
    expect(consentProblem("bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", "")).toBeNull();
    expect(consentProblem("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", "100")).toBeNull();
    expect(consentProblem("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", "1.5")).toContain("whole number");
    expect(consentProblem("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", "0")).toContain("at least one");
    expect(consentProblem("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", "-3")).toContain("whole number");
  });
  test("a blank margin is the default", () => {
    expect(marginOf("")).toBe(DEFAULT_EXIT_MARGIN);
    expect(marginOf(" 144 ")).toBe(144);
  });
  test("what an exit waits for", () => {
    const e = exits[0]!;
    expect(exitNeedsYou({ ...e, step: "needs_consent" })).toBe(true);
    expect(exitNeedsYou({ ...e, step: "waiting" })).toBe(false);
    expect(exitSays({ ...e, step: "needs_consent", uncovered: 5000 }, 0, 600)).toContain("5,000 sat");
    expect(exitSays({ ...e, step: "waiting", cash_at: 244 }, 100, 600)).toBe("Starts to close in 24 hours");
  });
  test("the latest day to come back, in words and its block only in advanced mode (Safety.kt)", () => {
    const now = new Date(2026, 11, 5, 12, 0).getTime() / 1000;
    expect(safetyStatus(safety, 0, 600, now)).toBe("Not known yet");
    expect(safetyStatus({ ...safety, request_by: null }, 5, 600, now)).toBe("Contract too short for your margin");
    expect(safetyStatus({ ...safety, request_by: 100 }, 101, 600, now)).toBe("Act now");
    expect(safetyStatus({ ...safety, request_by: 100 }, 101, 600, now, true)).toBe("Act now");
    // 864 blocks of ten minutes: six days.
    expect(safetyStatus({ ...safety, request_by: 964 }, 100, 600, now)).toBe("Dec 11");
    expect(safetyStatus({ ...safety, request_by: 964 }, 100, 600, now, true)).toBe("Dec 11 · block 964");
    // Equality still fits: today.
    expect(safetyStatus({ ...safety, request_by: 100 }, 100, 600, now)).toBe("Today");
  });
  test("closing says what it brings and when to choose it over cashing out (Protect.kt)", () => {
    expect(closeGets(3_000)).toBe("You get about 3,000 sat onchain, in one transaction.");
    expect(closeGets(0)).toBe("Your part of the contract's cost comes back onchain.");
    expect(closeMeans("Hub", 4_096, 3_000, "3 days")).toBe(
      "Hub pays you what you hold there, up to 4,096 sat, and your part of the contract's cost comes back with it, in one transaction. It protects nothing from then on. Otherwise it ends by itself in 3 days.",
    );
    expect(closeMeans("Hub", 4_096, 0, null)).toBe("You hold nothing at Hub: closing brings your part of the contract's cost back onchain. It protects nothing from then on.");
    expect(CLOSE_WHEN).toBe("If you just want to be done with it.");
    expect(CASH_OUT_WHEN).toBe("If you are in no hurry: the contract stays open, its reserve still yours.");
  });
  test("each part of a lock has a bar sized against the largest (Protect.kt splitFraction)", () => {
    expect(splitFraction(225_000, 225_000)).toBe(1);
    expect(splitFraction(22_500, 225_000)).toBeCloseTo(0.1, 5);
    expect(splitFraction(1, 225_000)).toBe(0.02);
    expect(splitFraction(0, 225_000)).toBe(0);
    expect(splitFraction(0, 0)).toBe(0);
  });
  test("a cooperative close is closing until it is done (Words.kt)", () => {
    expect(forcing({ ...recovery, stage: "folding", irrevocable: true }, 100).stands).toBe("Closing with the hub");
    expect(stepTitle("fold", false)).toBe("Closing with the hub");
    expect(stepTitle("fold", true)).toBe("Closed with the hub");
    expect(stepTitle("sweep", false)).toBe("Back onchain");
  });
});

describe("a vault's technical details", () => {
  test("say every denomination, those below a sat with decimals", () => {
    const info = { ...inspection, denominations: [1, 2], denominations_msat: [125, 250, 500, 1000, 2000, 1_024_000] };
    expect(denominationsSaid(info)).toBe("0.125, 0.25, 0.5, 1, 2, 1,024 sat");
  });
  test("say whole sats alone from a host that sends no msat", () => {
    const { denominations_msat: _, ...old } = inspection;
    expect(denominationsSaid(old)).toBe("1, 2 sat");
    expect(denominationsSaid({ ...old, denominations_msat: [] })).toBe("1, 2 sat");
  });
  test("say what a dispute pays in, for a host that sends it", () => {
    expect(inspection.payout_unit).toBe(1);
    expect(inspection.smallest_output).toBe(512);
    expect(OUTPUT_MEANS).toContain("rounded down");
  });
});

describe("the birthday to write down, on Home", () => {
  const due = { due: true, block: 123_456 };
  test("asked once it is due and known", () => {
    expect(quietStep({ fund: false, birthday: due })).toEqual({ type: "birthday", block: 123_456 });
    expect(stepWords({ type: "birthday", block: 123_456 })).toEqual({
      title: "Write down your wallet's birthday",
      line: "Block 123,456. A restore from your words looks for coins from there. Keep it with your words.",
      action: "I wrote it down",
    });
    expect(stepIcon({ type: "birthday", block: 1 })).toBe("key");
  });
  test("not asked when it is not due, or not known", () => {
    expect(quietStep({ fund: false, birthday: { due: false, block: 123_456 } })).toBeNull();
    expect(quietStep({ fund: false, birthday: { due: true, block: null } })).toBeNull();
    expect(quietStep({ fund: false, birthday: { due: true, block: 0 } })).toBeNull();
  });
  test("before the first funding guided, which comes once it is written down; never while a contract opens", () => {
    expect(quietStep({ fund: true, coming: true, birthday: due })).toEqual({ type: "birthday", block: 123_456 });
    expect(quietStep({ fund: true, coming: true, birthday: { due: false, block: 1 } })).toEqual({ type: "fund", coming: true });
    expect(quietStep({ fund: false, opening: true, birthday: due })).toBeNull();
    expect(quietStep({ fund: true, opening: true, birthday: due })).toEqual({ type: "fund", coming: undefined });
  });
  test("after everything about money: an onchain coin, a backup of the words, a contract to renew or protect", () => {
    // vaultStep says those first, so Home never reaches the birthday while one is due.
    const bal = (over: Partial<Balance> = {}): Balance => ({ ...balance, onchain: 0, ...over });
    const base = { contracts: [] as Contract[], offered: false, why: null, height: 0, protect: null };
    const protect = { type: "protect", hub: "https://h", missing: 5000, first: false } as const;
    expect(vaultStep({ ...base, balance: bal({ onchain: 5000 }), why: { type: "too_little" } })?.type).toBe("onchain");
    expect(vaultStep({ ...base, balance: bal(), protect, backup: true })?.type).toBe("backup");
    expect(vaultStep({ ...base, balance: bal(), protect })).toEqual(protect);
    expect(vaultStep({ ...base, balance: bal() })).toBeNull();
  });
});

describe("how far preparing a contract is", () => {
  const preparing = (done?: number, total?: number, seconds = 12) => ({ type: "preparing", seconds, done, total }) as const;
  test("by its parts while they are counted, finishing once all are done", () => {
    expect(preparingSays(preparing(3, 78))).toBe("Preparing the contract: 3 of 78 parts");
    expect(preparingSays(preparing(0, 78))).toBe("Preparing the contract: 0 of 78 parts");
    expect(preparingSays(preparing(78, 78))).toBe("Preparing the contract: finishing");
    expect(setupSays(preparing(3, 78))).toBe("Preparing the contract: 3 of 78 parts");
  });
  test("with no counter where they are not counted", () => {
    expect(preparingSays(preparing(0, 0, 125))).toBe("Preparing the contract");
    expect(preparingSays({ type: "preparing", seconds: 125 })).toBe("Preparing the contract");
  });
});

describe("preparing says the same on Android", () => {
  test("its words", async () => {
    const words = await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Words.kt").text();
    expect(words).toContain('"Preparing the contract"');
    expect(words).toContain('"About ${(left + 30) / 60} min left"');
    expect(words).toContain('"Preparing the contract: ${step.done} of ${step.total} parts"');
    expect(words).toContain('"Preparing the contract: finishing"');
  });
});

describe("a preparation that stands still", () => {
  const preparing = (done: number, total = 78) => ({ type: "preparing", seconds: 1, done, total }) as const;
  const T = 1_000_000;
  /** What the view sees at each of `looks` (done, ms after the first look), and whether it says stalled at the last. */
  const seen = (looks: [number, number][], total = 78) => {
    let watch: PreparingWatch | null = null;
    for (const [done, at] of looks) watch = watchPreparing(watch, preparing(done, total), T + at);
    return { watch, stalled: preparingStalled(watch, T + looks[looks.length - 1]![1]) };
  };
  test("growing is not stalled, however long it takes", () => {
    expect(seen([[1, 0], [2, 100_000], [3, 200_000], [4, 300_000]]).stalled).toBe(false);
  });
  test("flat for 119 seconds is not stalled, for 120 it is", () => {
    expect(seen([[5, 0], [5, 119_000]]).stalled).toBe(false);
    expect(seen([[5, 0], [5, 120_000]]).stalled).toBe(true);
    expect(STALL_MS).toBe(120_000);
  });
  test("growth after a stall clears it, and counts from there", () => {
    const grown = seen([[5, 0], [5, 130_000], [6, 131_000]]);
    expect(grown.stalled).toBe(false);
    expect(grown.watch).toEqual({ done: 6, since: T + 131_000 });
  });
  test("never where the parts are not counted, nor once all are done", () => {
    expect(seen([[0, 0], [0, 500_000]], 0).stalled).toBe(false);
    expect(seen([[78, 0], [78, 500_000]]).stalled).toBe(false);
  });
  test("started again, from none: the count falls, and the wait begins afresh", () => {
    const restarted = seen([[40, 0], [40, 130_000], [0, 131_000]]);
    expect(restarted.stalled).toBe(false);
    expect(restarted.watch).toEqual({ done: 0, since: T + 131_000 });
  });
  test("leaving preparing forgets it", () => {
    const stalled = seen([[5, 0], [5, 130_000]]).watch;
    expect(watchPreparing(stalled, { type: "choosing" }, T + 140_000)).toBeNull();
    expect(watchPreparing(stalled, null, T + 140_000)).toBeNull();
  });
  test("what is said of it", () => {
    expect(PREPARING_STALLED).toBe("This is taking longer than usual.");
    expect(PREPARING_RESTART).toBe("Nothing is lost: it starts the preparation over.");
  });
});
