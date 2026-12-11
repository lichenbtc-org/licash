// U35: the notes of a line of the history, drawn (Flow.kt): what is drawn, said and measured.

import { describe, expect, test } from "bun:test";
import { bits, barLength, fit, flowOf, from, inAndOut, shortTo, sizeOf, spentHeading } from "../src/notes-flow";
import type { NoteLine, NotesOf } from "../src/types";

const note = (amount_msat: number): NoteLine => ({ id: `n${amount_msat}`, hub: "https://h", amount_msat, made_by: "x", made_by_itself: true, spent_by: null, known_to_hub: false, gone: false, added_at: 0 });
const paid = (to: NotesOf["paid"][number]["to"], notes_msat: number[]): NotesOf["paid"][number] => ({ to, hub: "https://h", amount_msat: notes_msat.reduce((s, n) => s + n, 0) });

describe("bits", () => {
  test("1 msat is 1, 1 sat is 10, 4,096 msat is 13", () => {
    expect(bits(1)).toBe(1);
    expect(bits(1000)).toBe(10);
    expect(bits(4096)).toBe(13);
    expect(bits(0)).toBe(0);
  });
});

describe("what is drawn", () => {
  test("nothing spent nor made: nothing", () => expect(flowOf({ spent: [], made: [], paid: [] })).toBeNull());
  test("the parts paid, payee first, those of no amount left", () => {
    const flow = flowOf({ spent: [note(8000)], made: [], paid: [paid("kept", [1000]), paid("hub", []), paid("payee", [4000, 2000]), paid("itself", [500])] })!;
    expect(flow.out.map((b) => b.to)).toEqual(["payee", "itself", "kept"]);
    expect(flow.spent).toEqual([8000]);
  });
  test("none paid, as received: the notes made are the wallet's, as one part", () => {
    const flow = flowOf({ spent: [], made: [note(2000), note(1000)], paid: [] })!;
    expect(flow.out).toEqual([{ to: null, amount: 3000, notes: [2000, 1000] }]);
  });
  test("the hub's fee is one bar, not notes, and no note out", () => {
    const flow = flowOf({ spent: [note(8000)], made: [note(1977)], paid: [paid("payee", [6000]), paid("hub", [23]), paid("kept", [1977])] })!;
    expect(flow.out[1]).toEqual({ to: "hub", amount: 23, notes: [] });
    expect(inAndOut(flow)).toBe("1 note in, 2 out (1 kept).");
  });
  test("a payment to itself draws its note once, not again as kept", () => {
    const flow = flowOf({
      spent: [note(164_870_600)],
      made: [note(164_767_499), note(101_101)],
      paid: [paid("itself", [101_101]), paid("hub", [2000]), paid("kept", [164_767_499])],
    })!;
    expect(flow.out.map((b) => b.notes)).toEqual([[101_101], [], [164_767_499]]);
    expect(inAndOut(flow)).toBe("1 note in, 2 out (1 kept).");
  });
  test("spent and none made yet is drawn", () => expect(flowOf({ spent: [note(1000)], made: [], paid: [] })).toEqual({ spent: [1000], out: [] }));
});

describe("what is said", () => {
  test("in and out, with those kept", () => {
    const flow = flowOf({ spent: [note(8000), note(1000)], made: [note(2000), note(1000)], paid: [paid("payee", [4000]), paid("kept", [2000, 1000]), paid("itself", [500])] })!;
    expect(inAndOut(flow)).toBe("2 notes in, 4 out (2 kept).");
  });
  test("none kept, one in", () => expect(inAndOut(flowOf({ spent: [note(8000)], made: [], paid: [paid("payee", [8000])] })!)).toBe("1 note in, 1 out."));
  test("none spent: made", () => {
    expect(inAndOut(flowOf({ spent: [], made: [note(2000)], paid: [] })!)).toBe("1 note made.");
    expect(inAndOut(flowOf({ spent: [], made: [note(2000), note(1000)], paid: [] })!)).toBe("2 notes made.");
  });
  test("whom a part went to, by the kind of the line", () => {
    expect(shortTo("lightning", "payee")).toBe("Invoice");
    expect(shortTo("payout", "payee")).toBe("Provider");
    expect(shortTo("swap", "payee")).toBe("Provider");
    expect(shortTo("sent", "payee")).toBe("Payee");
    expect(shortTo("sent", "itself")).toBe("This wallet");
    expect(shortTo("sent", "hub")).toBe("Hub fee");
    expect(shortTo("sent", "kept")).toBe("Kept");
    expect(shortTo("received", null)).toBe("Yours");
  });
  test("where none spent came from", () => {
    expect(from("onchain")).toBe("From onchain");
    expect(from("invoice")).toBe("Over Lightning");
    expect(from("swap")).toBe("From the provider");
    expect(from("received")).toBe("From the payer");
    expect(spentHeading({ spent: [], out: [] }, "invoice")).toBe("Over Lightning");
    expect(spentHeading({ spent: [1000, 2000], out: [] }, "sent")).toStartWith("Spent");
  });
});

describe("what is measured", () => {
  test("a note twice as large is a step longer, the largest fills", () => {
    expect(barLength(4096, 13, 100)).toBe(100);
    expect(barLength(2048, 13, 100)).toBeLessThan(barLength(4096, 13, 100));
    expect(barLength(0, 13, 100)).toBeGreaterThan(0);
  });
  test("tall enough for the longer side", () => {
    const one = sizeOf({ spent: [1000], out: [{ to: "payee", amount: 1000, notes: [1000] }] });
    const many = sizeOf({ spent: [1000], out: [{ to: "payee", amount: 5000, notes: [1000, 1000, 1000, 1000, 1000] }] });
    expect(many.height).toBeGreaterThan(one.height);
    expect(many.right).toBe(5);
  });
  test("a text is cut to its room, none where there is none", () => {
    expect(fit("short", 100)).toBe("short");
    expect(fit("a very long heading indeed", 40).endsWith("…")).toBe(true);
    expect(fit("x", 0)).toBe("");
  });
});
