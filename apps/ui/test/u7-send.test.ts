import { describe, expect, test } from "bun:test";
import { ADDING, RECEIVE_FIRST, addFirst, addable, contractEndsSoonSaid, explain, heldBack, lack, noHub, noPayout, notEnough, nearestAllowed, notesIn, payingUpTo, payoutFailedSaid, payoutLeastSaid, payoutRangeSaid, plain } from "../src/send-logic";
import { balance } from "./fixtures";
import type { Failure } from "../src/types";

const invalid = (reason: string): Failure => ({ kind: "invalid", reason, message: reason });
const NO_PAYOUT = "no swap provider found pays 150000 sat out on Bitcoin now";
const NO_HUB = "no hub it names is one trusted holding 2000 sat and the fee: pay bc1qxyz on Bitcoin";

describe("what the core says, in the app's words", () => {
  test("no provider pays an amount out", () => {
    expect(plain(NO_PAYOUT)).toBe("No one can send onchain right now. Try later.");
    expect(plain("no swap provider found moves 2500.5 sat from http://a to http://b now")).toBe("No one can move 2,500.5 sat between your hubs right now. Try less, or later.");
  });

  test("no hub holds the amount and its fee, nor a swap brings it", () => {
    expect(plain(NO_HUB)).toBe("Your balance can't pay 2,000 sat and its fee here.");
    expect(plain(`${NO_HUB}, and no swap provider found brings 2000 sat to http://b now`)).toBe(
      "Your money is at another hub than the payee's, and no one can move it there right now. Try later.",
    );
  });

  test("other reasons: amounts grouped, the rail said as the app says it, a sentence", () => {
    expect(plain("the address on Bitcoin pays 12000 sat")).toBe("The onchain address pays 12,000 sat");
    expect(plain("nothing on Bitcoin")).toBe("Nothing onchain");
  });

  test("a balance too small is told what it lacks", () => {
    const f: Failure = { kind: "insufficient", needed_msat: 2_000_000, available_msat: 1_000_000, message: "x" };
    expect(explain(f)).toBe("Not enough: 2,000 sat needed, 1,000 sat available.");
    expect(explain(invalid(NO_PAYOUT))).toBe("No one can send onchain right now. Try later.");
  });

  test("failures are told apart by their reason, as Android does", () => {
    expect(noPayout(invalid(NO_PAYOUT))).toBe(true);
    expect(noPayout(invalid(NO_HUB))).toBe(false);
    expect(noPayout({ kind: "unavailable", message: NO_PAYOUT })).toBe(false);
    expect(noHub(invalid(NO_HUB))).toBe(true);
    expect(noHub(invalid("no hub it names is one trusted holding 12.5 sat and the fee"))).toBe(true);
    expect(noHub(invalid(NO_PAYOUT))).toBe(false);
  });
});

describe("an amount outside what providers pay out onchain", () => {
  const range = { least: 38_400, most: 10_000_000 };
  test("the range is said in plain words", () => {
    expect(payoutRangeSaid(range, 21_000)).toBe("The smallest onchain payment is 38,400 sat.");
    expect(payoutRangeSaid(range, 20_000_000)).toBe("The largest onchain payment is 10,000,000 sat.");
    expect(payoutRangeSaid(range, null)).toBe("Onchain payments here are 38,400 to 10,000,000 sat.");
    expect(payoutLeastSaid(range)).toBe("The smallest onchain payment is 38,400 sat");
  });
  test("a typed refusal is said without reading the core's text", () => {
    expect(explain({ kind: "outside_range", least: 32_300, most: 10_000_000, message: "x" })).toBe("Onchain payments here are 32,300 to 10,000,000 sat.");
    expect(explain({ kind: "contract_ends_soon", hub: "https://hub.example", message: "x" })).toBe("Your contract at hub.example ends too soon for this. Renew it first.");
    expect(contractEndsSoonSaid("https://hub.example")).toBe("Your contract at hub.example ends too soon for this. Renew it first.");
  });
  test("a payout failing is one sentence, not the core's", () => {
    expect(payoutFailedSaid(invalid("a lock at https://hub expiring at 3662252 is owed its refund at depth 3 only after block 3662138"))).toBe("The payment didn't go through.");
    expect(payoutFailedSaid({ kind: "unavailable", message: "down" })).toBe("Couldn't reach the provider. Try again in a moment.");
    expect(payoutFailedSaid({ kind: "no_chain_source", message: "no chain source: name one in the settings" })).toMatch(/no chain source/i);
  });
  test("below the least is raised to it, above the most lowered to it", () => {
    expect(nearestAllowed(21_000, range)).toBe(38_400);
    expect(nearestAllowed(20_000_000, range)).toBe(10_000_000);
  });
  test("within the range, all of it, or no range known: nothing to offer", () => {
    expect(nearestAllowed(38_400, range)).toBeNull();
    expect(nearestAllowed(10_000_000, range)).toBeNull();
    expect(nearestAllowed(100_000, range)).toBeNull();
    expect(nearestAllowed(null, range)).toBeNull();
    expect(nearestAllowed(21_000, null)).toBeNull();
  });
});

describe("where a payment short of balance sends its payer", () => {
  test("a vault offered comes first, for too little or an empty balance", () => {
    expect(lack(true, false, 5_000, 0, true)).toBe("offer");
    expect(lack(false, false, 0, 0, true)).toBe("offer");
    // Notes held and the failure is another: said as it is.
    expect(lack(false, false, 5_000, 0, true)).toBe("other");
  });

  test("bitcoin held or coming is added when the balance is too small, notes held or not", () => {
    expect(lack(true, false, 5_000, 1_000, false)).toBe("bitcoin");
    expect(lack(true, false, 0, 1_000, false)).toBe("bitcoin");
    expect(lack(false, true, 0, 1_000, false)).toBe("bitcoin");
  });

  test("nothing held at all is told to receive, only for a lack", () => {
    expect(lack(true, false, 0, 0, false)).toBe("nothing");
    expect(lack(false, true, 0, 0, false)).toBe("nothing");
    expect(lack(false, false, 0, 0, false)).toBe("other");
  });

  test("no hub with notes held elsewhere is not mended by more bitcoin", () => {
    expect(lack(false, true, 5_000, 1_000, false)).toBe("other");
    expect(lack(true, false, 5_000, 0, false)).toBe("other");
  });
});

describe("words of the too-little pages", () => {
  test("the reserve is said when it holds the balance back", () => {
    expect(heldBack(true, 25_000)).toBe("Your balance counts 25,000 sat in reserve, which can't be spent until its contract ends.");
    expect(heldBack(false, 25_000)).toBeNull();
    expect(heldBack(true, 0)).toBeNull();
  });

  test("a coin is added now only if one is onchain, none is moving and none pays for a vault", () => {
    expect(addable({ ...balance, onchain: 5_000, moving: 0 }, false)).toBe(true);
    expect(addable({ ...balance, onchain: 5_000, moving: 1 }, false)).toBe(false);
    expect(addable({ ...balance, onchain: 5_000, moving: 0 }, true)).toBe(false);
    expect(addable({ ...balance, onchain: 0, moving: 0 }, false)).toBe(false);
  });

  test("what to do about bitcoin held", () => {
    expect(addFirst(false, false)).toContain("still on its way");
    expect(addFirst(true, true)).toContain("Moving a coin without protection is under More.");
    expect(addFirst(true, false)).toBe("You pay from your balance. Move a coin to Licash now, held at your hub without protection.");
    expect(notEnough(1)).toBe("Not enough in your balance");
    expect(notEnough(0)).toBe("Your bitcoin isn't in Licash yet");
    expect(ADDING).toBe("It joins your balance once confirmed onchain, in about an hour. Pay then.");
    expect(RECEIVE_FIRST).toBe("You pay from your balance, and it is empty. Receive some first.");
  });
});

describe("the most a hub charges, said before the notes are known", () => {
  test("the fewest notes an amount is made in", () => {
    expect(notesIn(0)).toBe(0);
    expect(notesIn(1_000)).toBe(1);
    expect(notesIn(7_000)).toBe(3);
    // 3 sat: two notes; 750 msat: 500 + 100 + 100 + 50.
    expect(notesIn(3_750)).toBe(6);
  });

  test("its rate on the amount and its fee on twice as many notes as the amount takes bits and sub-sat notes", () => {
    const hub = { fee_base_msat: 0, fee_ppm: 1_000, fee_output_msat: 100 };
    // 1000 sat: 10 bits, no rest: 20 notes. 1,000 msat of rate and 2,000 of notes.
    expect(payingUpTo(hub, 1_000_000)).toBe(3_000);
    expect(payingUpTo({ ...hub, fee_base_msat: 500 }, 1_000_000)).toBe(3_500);
    expect(payingUpTo(hub, 0)).toBe(0);
    // Rounded up to a msat.
    expect(payingUpTo({ fee_base_msat: 0, fee_ppm: 1, fee_output_msat: 0 }, 1_500)).toBe(1);
  });
});

describe("Send all on a code with no amount (Send.kt `all`)", () => {
  test("a quiet button, not at a hub only visited, quotes all the notes at one hub and pays the quote's amount", async () => {
    const short = await Bun.file("src/send-short.tsx").text();
    const send = await Bun.file("src/send.tsx").text();
    expect(short).toContain('<Button label="Send all" kind="quiet" onClick={props.all} testid="all" />');
    expect(short).toMatch(/props\.visit \? null : <Button label="Send all"/);
    expect(send).toContain('core.call<PayQuote>("pay_all_quote", { code: pasted })');
    expect(send).toContain('setStep({ at: "code", quote: all, amountMsat: all.amount_msat })');
  });
});
