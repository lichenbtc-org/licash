import { describe, expect, test } from "bun:test";

describe("Activity is Android's flat list", () => {
  const source = Bun.file("src/activity.tsx").text();

  test("one list, no card or heading for a day, and a line's day said as Android says it", async () => {
    const page = await source;
    expect(page).not.toContain("groupByDay");
    expect(page).not.toContain("<Group");
    expect(page).toContain('<div class="activity-list">');
    expect(page).toContain("day(a.at, props.now ?? Date.now() / 1000)");
  });

  test("a line has a circle, its title, a line each for contact, memo, code and state, and no chevron", async () => {
    const page = await source;
    for (const part of ["activity-icon", "activity-title", "row-contact", "row-memo", "row-code", "activity-amount"]) expect(page).toContain(part);
    expect(page).not.toContain("chevron");
  });
});
