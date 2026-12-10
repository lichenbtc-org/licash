import { describe, expect, test } from "bun:test";
import { ALL, PENDING, bearerLineState, failedLineState, linesOf } from "../src/activity";
import { matching, recentContacts } from "../src/contacts";
import { keyOf } from "../src/everyday";
import type { Activity, Contact } from "../src/types";

const contact = (name: string): Contact => ({ name, code: `licash1${name}` });
const line = (id: string, kind: Activity["kind"] = "sent", state: Activity["state"] = "done"): Activity => ({
  id,
  kind,
  state,
  amount_msat: 1_000,
  fee_msat: 0,
  detail: "",
  at: null,
  memo: null,
  from: null,
  code: null,
});
const all = ["Ann", "Bob", "Cy", "Dee", "Eve"].map(contact);

describe("the contacts shown first on Send (Contacts.kt recentContacts)", () => {
  test("those paid last come first, then the rest in the order given", () => {
    const lines = [line("1"), line("2"), line("3")];
    const names = { [keyOf(lines[0]!)]: "Dee", [keyOf(lines[1]!)]: "Bob", [keyOf(lines[2]!)]: "Dee" };
    expect(recentContacts(all, lines, names).map((c) => c.name)).toEqual(["Dee", "Bob", "Ann"]);
  });

  test("a wallet that paid no one shows the first three as given", () => {
    expect(recentContacts(all, [], {}).map((c) => c.name)).toEqual(["Ann", "Bob", "Cy"]);
  });

  test("a payment received is not a payment: only what went out counts", () => {
    const lines = [line("1", "received")];
    expect(recentContacts(all, lines, { [keyOf(lines[0]!)]: "Eve" }).map((c) => c.name)).toEqual(["Ann", "Bob", "Cy"]);
  });

  test("the search matches part of a name, whatever its case", () => {
    expect(matching(all, " E").map((c) => c.name)).toEqual(["Dee", "Eve"]);
    expect(matching(all, "")).toEqual(all);
    expect(matching(all, "zz")).toEqual([]);
  });
});

describe("Activity's filter and its bearer note lines (History.kt)", () => {
  test("Pending lists everything pending, a bearer note waiting among it", () => {
    const lines = [line("a"), line("b", "bearer", "pending"), line("c", "lightning", "pending"), line("d", "bearer", "done")];
    expect([ALL, PENDING]).toEqual(["All", "Pending"]);
    expect(linesOf(lines, false).map((a) => a.id)).toEqual(["a", "b", "c", "d"]);
    expect(linesOf(lines, true).map((a) => a.id)).toEqual(["b", "c"]);
  });

  test("a failed move line says whether its coin came back", () => {
    expect(failedLineState({ kind: "moved", detail: "refunded in ab" })).toBe("Came back");
    expect(failedLineState({ kind: "moved", detail: "refund ab on its way" })).toBe("Coming back");
    expect(failedLineState({ kind: "moved", detail: "refund due: never told paid" })).toBe("Coming back");
    expect(failedLineState({ kind: "moved", detail: "never told paid" })).toBe("Failed");
    expect(failedLineState({ kind: "sent", detail: "refunded in ab" })).toBe("Failed");
  });

  test("a bearer note line says waiting, taken or taken back", () => {
    expect(bearerLineState("pending", "id")).toBe("Waiting");
    expect(bearerLineState("done", "id")).toBe("Taken");
    expect(bearerLineState("done", "taken back")).toBe("Taken back");
    expect(bearerLineState("failed", "why")).toBe("Failed");
  });
});
