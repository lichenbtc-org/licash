import { describe, expect, test } from "bun:test";
import { arrivedText } from "../src/arrivals";
import { netOf } from "../src/everyday";
import { doing } from "../src/home-logic";
import { BEARER_CLAIMED, FEE_KNOWN_AFTER_TRUST, NOT_TAKEABLE, NOT_WORTH_TAKING, attemptTake, makePlan, takePlan, takenFee, frameIndex, isWaiting, newestFirst, readFrame, readingWords, stateWords, verdictOf } from "../src/bearer-logic";
import { TAKE_BEARER, fileWay } from "../src/receive-logic";
import { sendSub } from "../src/send-logic";
import { depthOf } from "../src/motion";
import { parentOf, Router, type HistoryHost } from "../src/router";
import type { Activity, BearerItem, BearerScanned, BearerState } from "../src/types";

const item = (state: BearerState, over: Partial<BearerItem> = {}): BearerItem => ({
  id: `b-${state}`,
  made: true,
  hub: "https://hub.example",
  amount_msat: 1_000_000,
  state,
  text: state === "waiting" ? "LICASH-BEARER-TEXT" : null,
  created_at: 1_000,
  checked_at: null,
  settled_at: null,
  reason: null,
  ...over,
});

const received: Activity = { id: "p1", kind: "received", state: "done", amount_msat: 990_000, fee_msat: 0, detail: "", at: 1, memo: "Bearer note", from: null, code: null };

describe("where a bearer note stands, in words", () => {
  test("each state has its own", () => {
    expect(stateWords(item("making"))).toBe("Making");
    expect(stateWords(item("waiting"))).toBe("Waiting");
    expect(stateWords(item("taking"))).toBe("Taking");
    expect(stateWords(item("taken_back"))).toBe("Taken back");
    expect(stateWords(item("received"))).toBe("Received");
    expect(stateWords(item("claimed"))).toBe("Claimed by someone");
  });

  test("a failure says why, if it is known", () => {
    expect(stateWords(item("failed"))).toBe("Failed");
    expect(stateWords(item("failed", { reason: "the hub refused" }))).toBe("Failed: the hub refused");
    // A reason of a note that did not fail is not said.
    expect(stateWords(item("waiting", { reason: "old" }))).toBe("Waiting");
  });

  test("only a waiting note with its text is shown or taken back", () => {
    expect(isWaiting(item("waiting"))).toBe(true);
    expect(isWaiting(item("waiting", { text: null }))).toBe(false);
    expect(isWaiting(item("claimed"))).toBe(false);
  });

  test("the list is newest first, and the given list is left as it was", () => {
    const list = [item("claimed", { id: "old", created_at: 1 }), item("waiting", { id: "new", created_at: 3 }), item("received", { id: "mid", created_at: 2 })];
    expect(newestFirst(list).map((i) => i.id)).toEqual(["new", "mid", "old"]);
    expect(list.map((i) => i.id)).toEqual(["old", "new", "mid"]);
  });
});

describe("the frames of an animated code", () => {
  test("each shows in turn, round and round", () => {
    expect([0, 1, 2, 3, 4, 5, 6].map((t) => frameIndex(t, 3))).toEqual([0, 1, 2, 0, 1, 2, 0]);
  });

  test("a static code is its one frame, whatever the tick", () => {
    expect(frameIndex(0, 1)).toBe(0);
    expect(frameIndex(41, 1)).toBe(0);
    expect(frameIndex(5, 0)).toBe(0);
  });
});

describe("what the scanner does with a frame", () => {
  test("not a frame: the text as read, once, as before", () => {
    expect(verdictOf("bitcoin:bc1q", { type: "not_a_frame" })).toEqual({ keep: false, text: "bitcoin:bc1q" });
  });

  test("progress: keeps scanning and says how far", () => {
    expect(verdictOf("ur:x/1-3/aa", { type: "progress", percent: 34 })).toEqual({ keep: true, said: "Reading animated code, 34%" });
    expect(readingWords(0)).toBe("Reading animated code, 0%");
  });

  test("complete: the whole text, not the last frame", () => {
    expect(verdictOf("ur:x/3-3/cc", { type: "complete", text: "WHOLE" })).toEqual({ keep: false, text: "WHOLE" });
  });

  test("invalid: stops with the reason", () => {
    expect(verdictOf("ur:x/1-3/aa", { type: "invalid", reason: "not a bearer note" })).toEqual({ keep: false, problem: "not a bearer note" });
  });

  test("frames go to bearer_scan one by one until the text is whole", async () => {
    const frames = ["ur:x/1-3/aa", "ur:x/2-3/bb", "ur:x/3-3/cc"];
    const reads = [{ type: "progress", percent: 33 }, { type: "progress", percent: 66 }, { type: "complete", text: "WHOLE" }];
    const asked: unknown[] = [];
    const call = async (method: string, args: Record<string, unknown>) => (asked.push([method, args.text]), reads[asked.length - 1]);
    const verdicts = [];
    for (const frame of frames) verdicts.push(await readFrame(call, frame));
    expect(verdicts).toEqual([{ keep: true, said: "Reading animated code, 33%" }, { keep: true, said: "Reading animated code, 66%" }, { keep: false, text: "WHOLE" }]);
    expect(asked).toEqual(frames.map((f) => ["bearer_scan", f]));
  });

  test("a wallet that cannot read frames leaves the text to be read once", async () => {
    const call = async () => {
      throw { kind: "unavailable", message: "no" };
    };
    expect(await readFrame(call, "lnbc1...")).toEqual({ keep: false, text: "lnbc1..." });
  });
});

describe("taking a note, or taking it back", () => {
  test("a taken one gives its activity", async () => {
    expect(await attemptTake(async () => received)).toEqual({ type: "taken", activity: received });
  });

  test("someone having taken it first is told apart, plainly", async () => {
    const claimed = async (): Promise<Activity> => {
      throw { kind: "bearer_claimed", message: "someone already took this bearer note" };
    };
    expect(await attemptTake(claimed)).toEqual({ type: "claimed" });
    expect(BEARER_CLAIMED).toBe("Someone already took this bearer note");
  });

  test("any other failure is kept as it came", async () => {
    const refused = async (): Promise<Activity> => {
      throw { kind: "invalid", message: "worth less than its fee" };
    };
    expect(await attemptTake(refused)).toEqual({ type: "failed", failure: { kind: "invalid", message: "worth less than its fee" } });
    const plain = async (): Promise<Activity> => {
      throw new Error("offline");
    };
    const took = await attemptTake(plain);
    expect(took.type).toBe("failed");
  });
});

describe("the bearer notes pages in the router", () => {
  function fakeWindow(): HistoryHost {
    const entries: unknown[] = [null];
    let at = 0;
    const listeners = new Set<() => void>();
    return {
      history: {
        get state() {
          return entries[at];
        },
        pushState(state) {
          entries.splice(at + 1, entries.length, state);
          at++;
        },
        replaceState(state) {
          entries[at] = state;
        },
        back() {
          at--;
          for (const l of listeners) l();
        },
      },
      addEventListener: (_, l) => void listeners.add(l),
      removeEventListener: (_, l) => void listeners.delete(l),
    };
  }

  test("up from the list is Send, up from making one is the list", () => {
    expect(parentOf({ page: "bearer" })).toEqual({ page: "send" });
    expect(parentOf({ page: "bearer", sub: "make" })).toEqual({ page: "bearer" });
  });

  test("they are a page deeper than Home, and back leads where the person came from", () => {
    expect(depthOf({ page: "bearer" })).toBe(1);
    const router = new Router(fakeWindow());
    router.push({ page: "send" });
    router.push({ page: "bearer" });
    router.push({ page: "bearer", sub: "make" });
    expect(router.route).toEqual({ page: "bearer", sub: "make" });
    router.pop();
    expect(router.route).toEqual({ page: "bearer" });
    router.pop();
    expect(router.route).toEqual({ page: "send" });
  });

  test("Take a bearer note in Receive opens a plain Send, and back from it is Receive", () => {
    expect(TAKE_BEARER.label).toBe("Take a bearer note");
    expect(sendSub({})).toBeUndefined();
    const router = new Router(fakeWindow());
    router.push({ page: "receive" });
    router.push(TAKE_BEARER.route);
    expect(router.route).toEqual({ page: "send" });
    router.pop();
    expect(router.route).toEqual({ page: "receive" });
  });

  test("a reload on the list has Send above it", () => {
    const router = new Router(fakeWindow(), { page: "bearer" });
    router.pop();
    expect(router.route).toEqual({ page: "send" });
  });
});

describe("a file chosen in Receive", () => {
  test("a payment is taken there, a bearer note is shown by Send, anything else is not ours", () => {
    expect(fileWay("payment")).toBe("payment");
    expect(fileWay("bearer")).toBe("bearer");
    for (const other of ["code", "visit", "bitcoin", "invoice", "lnurl"] as const) expect(fileWay(other)).toBe("other");
  });
});

describe("taking a note: the face value stays, the cost is beside it", () => {
  const note = (over: Partial<Pick<BearerScanned, "amount_msat" | "fee_msat" | "trusted">> = {}) => ({ amount_msat: 22_000, fee_msat: 2_000, trusted: true, ...over });

  test("a known fee is a line and on the button", () => {
    expect(takePlan(note())).toEqual({ fee: "2 sat · 9.1%", button: "Take, 2 sat fee", hint: null, canTake: true });
    expect(takePlan(note(), true).button).toBe("Take back, 2 sat fee");
    expect(takePlan(note({ trusted: false })).button).toBe("Trust this hub and take it, 2 sat fee");
  });

  test("a fee of a part of a sat is said exactly", () => {
    expect(takePlan(note({ fee_msat: 2_173 })).button).toBe("Take, 2.173 sat fee");
    expect(takenFee({ amount_msat: 5_000_000, fee_msat: 2_173 })).toBe("Fee 2.173 sat · 0.043%");
  });

  test("no fee is plainly none", () => {
    expect(takePlan(note({ fee_msat: 0 }))).toEqual({ fee: "None", button: "Take", hint: null, canTake: true });
  });

  test("a hub not added has no fee yet: the button trusts and takes, and says when it is known", () => {
    expect(takePlan(note({ fee_msat: null, trusted: false }))).toEqual({ fee: null, button: "Trust this hub and take it", hint: FEE_KNOWN_AFTER_TRUST, canTake: true });
    expect(takePlan(note({ fee_msat: null }), true)).toEqual({ fee: null, button: "Take back", hint: null, canTake: true });
  });

  test("a fee as large as the note is not worth it, and cannot be tapped", () => {
    const plan = takePlan(note({ fee_msat: 22_000 }));
    expect(plan.hint).toBe(NOT_WORTH_TAKING);
    expect(plan.canTake).toBe(false);
  });

  test("the result says the fee beside the amount, none for none", () => {
    expect(takenFee({ amount_msat: 22_000, fee_msat: 2_000 })).toBe("Fee 2 sat · 9.1%");
    expect(takenFee({ amount_msat: 22_000, fee_msat: 0 })).toBeNull();
  });
});

describe("a received line says the note's amount; the balance rose by it less the fee", () => {
  const taken: Activity = { ...received, id: "p2", amount_msat: 22_000, fee_msat: 2_000 };

  test("netOf is amount less fee for a received line, the amount for any other", () => {
    expect(netOf(taken)).toBe(20_000);
    expect(netOf(received)).toBe(990_000);
    expect(netOf({ ...taken, fee_msat: 50_000 })).toBe(0);
    expect(netOf({ ...taken, kind: "invoice" })).toBe(22_000);
  });

  test("what arrived and what is being received count the net", () => {
    expect(arrivedText([taken])).toBe("Received 20 sat");
    expect(arrivedText([taken, { ...received, id: "p3", amount_msat: 5_000, fee_msat: 0 }])).toBe("Received 25 sat");
    expect(doing(taken, false)).toBe("Receiving 20 sat");
  });
});

describe("making a note: what taking it will cost", () => {
  test("21 sat with a take fee of 0.78 sat: said as the take screen says it, no warning", () => {
    expect(makePlan({ fee_msat: 100, take_fee_msat: 780 }, 21_000)).toEqual({ takeFee: "0.78 sat · 3.7%", warning: null });
  });

  test("a note whose take fee is as much as it holds is warned about, and still made", () => {
    expect(makePlan({ fee_msat: 0, take_fee_msat: 1_000 }, 1_000).warning).toBe(NOT_TAKEABLE);
    expect(makePlan({ fee_msat: 0, take_fee_msat: 1_500 }, 1_000).warning).toBe(NOT_TAKEABLE);
    expect(makePlan({ fee_msat: 0, take_fee_msat: 999 }, 1_000).warning).toBeNull();
  });

  test("no take fee is None", () => {
    expect(makePlan({ fee_msat: 0, take_fee_msat: 0 }, 5_000)).toEqual({ takeFee: "None", warning: null });
  });
});
