import { describe, expect, test } from "bun:test";
import { amountsSaid } from "../src/activity";
import { msatGroup } from "../src/format";
import type { Activity } from "../src/types";

const line = (kind: Activity["kind"], amount_msat: number): Activity => ({ id: "a", kind, state: "done", amount_msat, fee_msat: 0, detail: "", at: null }) as Activity;

describe("amounts listed together say their decimals alike (History.kt amountsSaid)", () => {
  test("they are said as msatGroup says them", () => {
    expect(amountsSaid([line("sent", 1_000), line("received", 2_000)])).toEqual(msatGroup([1_000, 2_000]));
  });

  test("one fraction gives all three decimals, even .000", () => {
    expect(amountsSaid([line("sent", 1_500), line("received", 2_000), line("received", 1)])).toEqual(["1.500 sat", "2.000 sat", "0.001 sat"]);
  });

  test("a line that says its cost only is no amount of the list", () => {
    expect(amountsSaid([line("refreshed", 500), line("sent", 2_000)])).toEqual(msatGroup([0, 2_000]));
    expect(amountsSaid([line("hub_backup", 500), line("sent", 2_000)])).toEqual(msatGroup([0, 2_000]));
    expect(amountsSaid([line("sent_to_self", 500), line("sent", 2_500)])).toEqual(msatGroup([0, 2_500]));
  });
});

describe("the slots that said an amount plain now split its decimals", () => {
  for (const [file, part] of [
    ["notes", "<Value value={said[i]!} />"],
    ["move", "<Value value={props.value} />"],
    ["bearer", '<Value value={msat(found.amount_msat)} />'],
    ["receive", "<Value value={asking} />"],
    ["activity", "props.said ?? msat(a.amount_msat)"],
  ] as const) {
    test(`${file}.tsx`, async () => {
      expect(await Bun.file(`src/${file}.tsx`).text()).toContain(part);
    });
  }
});
