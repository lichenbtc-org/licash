import { describe, expect, test } from "bun:test";
import { ONCHAIN_SUB, RECEIVED_UNPROTECTED, buyNameLabel, closedWays, donationName, donationRange, donationWords, initialWay, openWays, tabOf, unprotectedWay } from "../src/receive-logic";
import { donation } from "./fixtures";

const SILENT_AND_DONATIONS = { silent: true, donations: true, address: false };

describe("which more ways are offered", () => {
  test("the open ones in Android's order: silent, donations, address", () => {
    expect(openWays({ silent: true, donations: true, address: true })).toEqual(["silent", "donations", "address"]);
    expect(openWays({ silent: false, donations: true, address: true })).toEqual(["donations", "address"]);
    expect(openWays({ silent: false, donations: false, address: false })).toEqual([]);
  });

  test("the closed ones say why, silent and donations only", () => {
    expect(closedWays(SILENT_AND_DONATIONS, false)).toEqual([]);
    expect(closedWays({ silent: false, donations: false, address: false }, false)).toEqual([
      { way: "silent", why: "Your hubs don't index silent payments" },
      { way: "donations", why: "No provider takes donations now" },
    ]);
    expect(closedWays({ silent: true, donations: false, address: false }, true)).toEqual([{ way: "donations", why: "Looking for a provider…" }]);
  });

  test("what a hub holds on its word alone is said, not what is paid onchain or into a bridge", () => {
    expect(unprotectedWay("licash", false)).toBe(true);
    expect(unprotectedWay("lightning", false)).toBe(true);
    expect(unprotectedWay("donations", false)).toBe(true);
    expect(unprotectedWay("licash", true)).toBe(false);
    for (const way of ["onchain", "silent", "address"]) expect(unprotectedWay(way, false)).toBe(false);
    expect(RECEIVED_UNPROTECTED).toBe("No contract yet: what you receive is held by your hub, not protected.");
  });
});

describe("the tabs of Receive (Receive.kt tabIndex, shownWay)", () => {
  test("the Other tab stands out while listed, or while one of its ways is shown", () => {
    expect(tabOf("licash", false)).toBe("licash");
    expect(tabOf("lightning", false)).toBe("lightning");
    expect(tabOf("onchain", false)).toBe("onchain");
    for (const way of ["silent", "donations", "address"]) expect(tabOf(way, false)).toBe("other");
    expect(tabOf("licash", true)).toBe("other");
  });

  test("it opens on Onchain when the route says so and the wallet has onchain, else on the wallet's code", () => {
    expect(initialWay(ONCHAIN_SUB, true)).toBe("onchain");
    expect(initialWay(ONCHAIN_SUB, false)).toBe("licash");
    expect(initialWay(undefined, true)).toBe("licash");
    expect(initialWay("other", true)).toBe("licash");
  });
});

describe("a donation address in words", () => {
  test("what it costs, by whom it is paid on", () => {
    expect(donationWords({ ...donation, fee_base_msat: 0, fee_ppm: 0 })).toBe("Paid to you in notes by swaps.example, with no fee.");
    expect(donationWords({ ...donation, name: "Swaps" })).toBe("Paid to you in notes by Swaps, less its fee of 1 sat + 0.01%.");
    expect(donationWords({ ...donation, fee_ppm: 0 })).toBe("Paid to you in notes by swaps.example, less its fee of 1 sat.");
  });

  test("a provider not answering or empty is said", () => {
    expect(donationWords({ ...donation, reachable: false })).toContain("It isn't answering right now: payers may be refused until it does.");
    expect(donationWords({ ...donation, stocked: false })).toContain("It can't take donations right now: payers are refused until it can.");
  });

  test("the range it takes", () => {
    expect(donationRange(donation)).toBe("1 sat to 1,000 sat");
  });
});

describe("the Lightning Address of a donation address", () => {
  const unnamed = { ...donation, address: null, name_fee_msat: 2_000_000 };

  test("as registered for the LNURL shown, else as kept", () => {
    expect(donationName(donation, null)).toBe("me@example.com");
    expect(donationName(unnamed, { lnurl: unnamed.lnurl, name: "me@new.example" })).toBe("me@new.example");
    // A name registered for another address is not this one's.
    expect(donationName(unnamed, { lnurl: "other", name: "me@new.example" })).toBeNull();
    expect(donationName(donation, { lnurl: donation.lnurl, name: null })).toBe("me@example.com");
  });

  test("offered to buy only where it costs, none is registered and the provider answers", () => {
    expect(buyNameLabel(unnamed, null)).toBe("Get a Lightning Address (2,000 sat)");
    expect(buyNameLabel({ ...unnamed, name_fee_msat: 0 }, null)).toBeNull();
    expect(buyNameLabel({ ...unnamed, reachable: false }, null)).toBeNull();
    expect(buyNameLabel(unnamed, { lnurl: unnamed.lnurl, name: "me@new.example" })).toBeNull();
    expect(buyNameLabel({ ...unnamed, address: "me@example.com" }, null)).toBeNull();
  });
});
