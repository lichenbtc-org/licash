// U18: the first hub (Hubs.kt `recommendedHubs`, `noRoom`, `pick`) and a line
// of the history exported as JSON (Details.kt `exportName`, the core's `activity_json`).

import { describe, expect, test } from "bun:test";
import { activityJson, exportName } from "../src/details-export";
import { noRoomWhy, pick, recommendedHubs } from "../src/first-hub-logic";
import { parseRecommended } from "../src/recommended-hubs";
import type { NotesOf } from "../src/types";
import { history } from "./fixtures";

const notesOf: NotesOf = { spent: [], made: [], paid: [] };

const EXAMPLE = { url: "https://hub.example.org", name: "hub.example.org" };

describe("the hubs recommended to start with", () => {
  test("those a build names for the network, none where it names none", () => {
    const config = { mutinynet: [EXAMPLE] };
    expect(recommendedHubs("mutinynet", config)).toEqual([EXAMPLE]);
    expect(recommendedHubs("bitcoin", config)).toEqual([]);
    expect(recommendedHubs(null, config)).toEqual([]);
    expect(recommendedHubs("mutinynet", {})).toEqual([]);
  });
  test("none in a build that was given none", () => {
    expect(recommendedHubs("mutinynet")).toEqual([]);
  });
  test("the first not known to have no room, none if all have none", () => {
    const a = { url: "https://a", name: "a" };
    const b = { url: "https://b", name: "b" };
    expect(pick([a, b], {})).toBe(a);
    expect(pick([a, b], { "https://a": "No room for new contracts right now." })).toBe(b);
    expect(pick([a, b], { "https://a": "x", "https://b": "y" })).toBeNull();
    expect(pick([], {})).toBeNull();
  });
  test("why not to start at a hub, in Android's words", () => {
    expect(noRoomWhy(false, null)).toBe("It opens no contracts.");
    expect(noRoomWhy(true, "full")).toBe("No room for new contracts right now.");
    expect(noRoomWhy(true, "unfunded")).toBe("It can't fund new contracts right now.");
    expect(noRoomWhy(true, "open")).toBeNull();
    expect(noRoomWhy(true, null)).toBeNull();
  });
});

describe("a line of the history exported as JSON", () => {
  const line = history[0]!;
  test("named for its kind and the first of its id, letters and digits only", () => {
    expect(exportName({ kind: "sent", id: "1a2b-3c4d5e6f" })).toBe("licash-sent-1a2b3c4d.json");
    expect(exportName(line)).toMatch(/^licash-[a-z]+-[0-9a-z]{1,8}\.json$/);
  });
  test("as the core writes it: the line, its details and its notes, null where not known", () => {
    const json = JSON.parse(activityJson(line, null, null));
    expect(Object.keys(json)).toEqual(["activity", "details", "notes"]);
    expect(json).toEqual({ activity: line, details: null, notes: null });
    expect(activityJson(line, null, notesOf)).toContain('"notes": {');
    expect(activityJson(line, null, null)).toContain('\n  "activity": {');
  });
});

describe("the env naming them (LICASH_RECOMMENDED_HUBS)", () => {
  test("unset or empty is none", () => {
    expect(parseRecommended(undefined)).toEqual({});
    expect(parseRecommended("")).toEqual({});
    expect(parseRecommended("  ")).toEqual({});
    expect(parseRecommended("{}")).toEqual({});
  });
  test("hubs by network, their names trimmed", () => {
    expect(parseRecommended(JSON.stringify({ mutinynet: [{ url: "https://hub.example.org", name: " hub.example.org " }], regtest: [] }))).toEqual({ mutinynet: [EXAMPLE], regtest: [] });
  });
  test("a malformed value fails, saying what is wrong", () => {
    expect(() => parseRecommended("{nope")).toThrow("not JSON");
    expect(() => parseRecommended("[]")).toThrow("an object");
    expect(() => parseRecommended('"x"')).toThrow("an object");
    expect(() => parseRecommended('{"testnet":[]}')).toThrow('no network "testnet"');
    expect(() => parseRecommended('{"mutinynet":{}}')).toThrow("a list of hubs");
    expect(() => parseRecommended('{"mutinynet":[{"name":"x"}]}')).toThrow('needs a "url"');
    expect(() => parseRecommended('{"mutinynet":[{"url":"ftp://hub.example.org","name":"x"}]}')).toThrow('needs a "url"');
    expect(() => parseRecommended('{"mutinynet":[{"url":"https://hub.example.org"}]}')).toThrow('needs a "name"');
    expect(() => parseRecommended('{"mutinynet":[null]}')).toThrow('needs a "url"');
  });
});
