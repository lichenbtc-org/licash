import { describe, expect, test } from "bun:test";
import { ADDING, RECEIVE_FIRST, addFirst, addable, explain, heldBack, lack, noHub, noPayout, notEnough, notesIn, offeredInstead, payingUpTo, plain } from "../src/send-logic";
import { balance } from "./fixtures";
import type { Failure } from "../src/types";

const invalid = (reason: string): Failure => ({ kind: "invalid", reason, message: reason });
const NO_PAYOUT = "no swap provider found pays 150000 sat out on Bitcoin now";
const NO_HUB = "no hub it names is one trusted holding 2000 sat and the fee: pay bc1qxyz on Bitcoin";

describe("what the core says, in the app's words", () => {
  test("no provider pays an amount out", () => {
    expect(plain(NO_PAYOUT)).toBe("No one can send 150,000 sat onchain right now. Try less, or later.");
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
    expect(explain(invalid(NO_PAYOUT))).toContain("No one can send");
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

describe("too much onchain", () => {
  test("the most is offered only if some and less than asked", () => {
    expect(offeredInstead(100, 60)).toBe(60);
    expect(offeredInstead(100, 100)).toBeNull();
    expect(offeredInstead(100, 120)).toBeNull();
    expect(offeredInstead(100, 0)).toBeNull();
    expect(offeredInstead(100, null)).toBeNull();
    // Cashing out all: nothing to compare with.
    expect(offeredInstead(null, 60)).toBeNull();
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
    expect(addFirst(true, true)).toContain("Adding it without protection is under More.");
    expect(addFirst(true, false)).toBe("You pay from your balance. Add your largest coin to it now, held at your hub without protection.");
    expect(notEnough(1)).toBe("Not enough in your balance");
    expect(notEnough(0)).toBe("Your bitcoin isn't in your balance yet");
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
