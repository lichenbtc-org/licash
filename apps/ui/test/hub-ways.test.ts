import { describe, expect, test } from "bun:test";
import { outLine, wayRow, wayRows } from "../src/hub-ways-logic";
import { foundAbout } from "../src/settings-hubs";
import { found, hubWays, noWays } from "./fixtures";

describe("how money moves at a hub", () => {
  test("says how far out a found hub goes, or that it goes nowhere", () => {
    expect(outLine(hubWays)).toBe("Out up to 500,000 sat");
    expect(outLine(noWays)).toBe("No way out now");
    expect(outLine({ ...hubWays, out: { providers: 2, most_msat: 0 } })).toBe("No way out now");
  });

  test("adds it to the line of a found hub only when its ways are known", () => {
    const hub = found[0]!;
    expect(foundAbout({ ...hub, ways: hubWays })).toBe("Fee 1 sat · Out up to 500,000 sat");
    expect(foundAbout({ ...hub, ways: noWays })).toBe("Fee 1 sat · No way out now");
    expect(foundAbout(hub)).toBe("Fee 1 sat");
    expect(foundAbout({ ...hub, ways: null })).toBe("Fee 1 sat");
  });

  test("a way is its most, its fee with its share and its providers", () => {
    expect(wayRow("In", hubWays.into, hubWays.amount_msat)).toEqual({ title: "In", value: "Up to 2,000,000 sat", sub: "Fee 250 sat · 0.25% · 3 providers" });
    expect(wayRow("Out", { providers: 1, most_msat: 1_000_000 }, 1000)).toEqual({ title: "Out", value: "Up to 1,000 sat", sub: "1 provider" });
    expect(wayRow("Out", { providers: 1, most_msat: 1_000_000, fee_msat: 0 }, 1000).sub).toBe("No fee · 1 provider");
  });

  test("a way nobody moves is none now", () => {
    expect(wayRow("Out", noWays.out, noWays.amount_msat)).toEqual({ title: "Out", value: "None now", sub: null });
    expect(wayRow("Out", { providers: 1 }, 1000).value).toBe("None now");
  });

  test("shows one row in and one out, each rail only in advanced mode", () => {
    expect(wayRows(hubWays, false).map((r) => r.title)).toEqual(["In", "Out"]);
    const rows = wayRows(hubWays, true);
    expect(rows.map((r) => r.title)).toEqual(["In", "Out", "In · Licash", "In · onchain", "In · over Lightning", "Out · Licash", "Out · onchain", "Out · over Lightning"]);
    expect(rows.find((r) => r.title === "In · over Lightning")!.value).toBe("None now");
    expect(rows.find((r) => r.title === "Out · onchain")!.sub).toBe("Fee 400 sat · 0.4% · 2 providers");
  });
});
