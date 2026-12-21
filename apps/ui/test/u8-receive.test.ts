import { describe, expect, test } from "bun:test";
import { ADD_HUB_ROUTE, ONCHAIN_SUB, RECEIVED_UNPROTECTED, SILENT_NEEDS_HUB, buyNameLabel, closedWays, donationName, donationRange, donationWords, hubsKey, initialWay, invoiceOnlineWords, licashCodeOpen, openWays, silentNeedsHub, tabOf, unprotectedWay } from "../src/receive-logic";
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
    expect(donationWords({ ...donation, fee_base_msat: 0, fee_ppm: 0 })).toBe("Paid to you by swaps.example, with no fee.");
    expect(donationWords({ ...donation, name: "Swaps" })).toBe("Paid to you by Swaps, less its fee of 1 sat + 0.01%.");
    expect(donationWords({ ...donation, fee_ppm: 0 })).toBe("Paid to you by swaps.example, less its fee of 1 sat.");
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

describe("the Licash code without a hub", () => {
  test("is open only once a hub is added: not while the hubs load, not with none", () => {
    expect(licashCodeOpen(null)).toBe(false);
    expect(licashCodeOpen([])).toBe(false);
    expect(licashCodeOpen([{ url: "http://hub.example" }])).toBe(true);
  });

  test("the Onchain tab warns that silent payments need a hub, once the hubs are loaded and none is added", () => {
    expect(silentNeedsHub(null)).toBe(false);
    expect(silentNeedsHub([])).toBe(true);
    expect(silentNeedsHub([{ url: "http://hub.example" }])).toBe(false);
    expect(SILENT_NEEDS_HUB).toBe("Silent payments are found once you add a hub. Payments to this address arrive without one.");
  });

  test("Add a hub leads to Settings, Hubs", () => {
    expect(ADD_HUB_ROUTE).toEqual({ page: "settings", sub: "hubs" });
  });

  test("the hubs added are told apart, so a code made for others is let go of", () => {
    expect(hubsKey(null)).toBe("");
    expect(hubsKey([])).toBe("");
    expect(hubsKey([{ url: "a" }])).not.toBe(hubsKey([{ url: "a" }, { url: "b" }]));
    expect(hubsKey([{ url: "a" }])).not.toBe(hubsKey([]));
    expect(hubsKey([{ url: "a" }, { url: "b" }])).toBe(hubsKey([{ url: "a" }, { url: "b" }]));
  });
});

describe("an invoice shown (Receive.kt invoiceOnlineWords)", () => {
  test("says the wallet must stay online until it is paid, of a shown invoice only", () => {
    expect(invoiceOnlineWords("lightning", "lnbc1")).toBe("Keep Licash open and online until it's paid, or the payment goes back to the payer.");
    expect(invoiceOnlineWords("lightning", null)).toBeNull();
    expect(invoiceOnlineWords("donations", "lnbc1")).toBeNull();
    expect(invoiceOnlineWords("licash", undefined)).toBeNull();
  });
});
