import { describe, expect, test } from "bun:test";
import { ago, amountText, feeOf, host, middle, msat, msatOf, msatText, parseSats, sat, satsOf, share, shortHost } from "../src/format";

describe("amounts", () => {
  test("grouped, the unit said, msat rounded up as paid", () => {
    expect(sat(12345)).toBe("12,345 sat");
    expect(sat(0)).toBe("0 sat");
    expect(msat(1_000)).toBe("1 sat");
    expect(msat(1_001)).toBe("2 sat");
  });

  test("typed sats read with or without grouping, nothing else", () => {
    expect(parseSats("12,345")).toBe(12345);
    expect(parseSats(" 1 000 sat")).toBe(1000);
    expect(parseSats("0")).toBeNull();
    expect(parseSats("1.5")).toBeNull();
    expect(parseSats("-3")).toBeNull();
    expect(parseSats("")).toBeNull();
  });

  test("an amount typed as sat, to three decimals, in msat; anything else none (Format.kt msatOf)", () => {
    expect(msatOf("12.5")).toBe(12_500);
    expect(msatOf("12,345")).toBe(12_345_000);
    expect(msatOf(".5")).toBe(500);
    expect(msatOf("0.001")).toBe(1);
    expect(msatOf("1.2345")).toBeNull();
    expect(msatOf("1.2.3")).toBeNull();
    expect(msatOf("abc")).toBeNull();
    expect(msatOf("")).toBeNull();
    expect(msatOf(" 7 ")).toBe(7_000);
    expect(msatOf("9".repeat(15))).toBeNull();
  });

  test("an amount field takes up to three decimals, the whole sat grouped (Amount.kt amountText)", () => {
    expect(amountText("12.5")).toBe("12.5");
    expect(amountText("12345.5")).toBe("12,345.5");
    expect(amountText("12,345.5", "1")).toBe("12,345.5");
    expect(amountText("1.2345")).toBe("1.234");
    expect(amountText(".5")).toBe("0.5");
    expect(amountText(".25")).toBe("0.25");
    expect(amountText("007.5")).toBe("7.5");
    expect(amountText("0012")).toBe("12");
    expect(amountText("1.")).toBe("1.");
    expect(amountText("0.")).toBe("0.");
    expect(amountText("")).toBe("");
    expect(amountText("000")).toBe("");
    expect(amountText("1234567")).toBe("1,234,567");
    // A second point, or anything else, is not typed.
    expect(amountText("1.2.3")).toBe("1.23");
    expect(amountText("5 sat")).toBe("5");
    expect(amountText("12345678901234567")).toBe("123,456,789,012,345");
  });

  test("a comma typed right after the amount is its point, other commas its thousands", () => {
    expect(amountText("12,", "12")).toBe("12.");
    expect(amountText("12,345,", "12,345")).toBe("12,345.");
    expect(amountText(",", "")).toBe("0.");
    expect(amountText("12.5", "12.")).toBe("12.5");
    expect(amountText("12,345", "")).toBe("12,345");
  });

  test("msat as a field shows it, and rounded up to whole sat for Bitcoin", () => {
    expect(msatText(12_345_500)).toBe("12,345.5");
    expect(msatText(1)).toBe("0.001");
    expect(msatText(21_000)).toBe("21");
    expect(msatOf(msatText(12_345_500))).toBe(12_345_500);
    expect(satsOf(12_500)).toBe(13);
    expect(satsOf(12_000)).toBe(12);
    expect(satsOf(1)).toBe(1);
  });
});

describe("fees", () => {
  test("a share in two significant digits, <0.01% below, none for none", () => {
    expect(share(24, 10_000)).toBe("0.24%");
    expect(share(12, 1_000)).toBe("1.2%");
    expect(share(5, 100)).toBe("5%");
    expect(share(12, 100)).toBe("12%");
    expect(share(1, 1_000_000)).toBe("<0.01%");
    expect(share(0, 100)).toBeNull();
  });

  test("a fee says what it is of, or None", () => {
    expect(feeOf(12_000, 5_000_000)).toBe("12 sat · 0.24%");
    expect(feeOf(0, 5_000_000)).toBe("None");
  });
});

test("a hub by its host", () => {
  expect(host("https://hub.example/")).toBe("hub.example");
  expect(host("http://abc.onion:8338")).toBe("abc.onion:8338");
  expect(host("not a url")).toBe("not a url");
});

test("times as spans", () => {
  const now = 1_000_000;
  expect(ago(now - 10, now)).toBe("just now");
  expect(ago(now - 300, now)).toBe("5 min ago");
  expect(ago(now - 3600, now)).toBe("1 hour ago");
  expect(ago(now - 3 * 86400, now)).toBe("3 days ago");
});

describe("long text", () => {
  const onion = "qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion";
  test("an onion host by its first eight letters, its port kept", () => {
    expect(shortHost(`http://${onion}`)).toBe("qydin6is….onion");
    expect(shortHost(`http://${onion}:8080/`)).toBe("qydin6is….onion:8080");
  });
  test("other hosts whole, short onions too", () => {
    expect(shortHost("https://hub.mutinynet.example.org/api")).toBe("hub.mutinynet.example.org");
    expect(shortHost("http://abcdefgh.onion")).toBe("abcdefgh.onion");
    expect(shortHost("not a url")).toBe("not a url");
  });
  test("a code by its first 10 and last 8, short ones whole", () => {
    expect(middle("tb1ptq9yxmabcdefghijklmnopq2qk2cdej")).toBe("tb1ptq9yxm…2qk2cdej");
    expect(middle("0123456789ABCDEFGH")).toBe("0123456789ABCDEFGH");
    expect(middle("0123456789ABCDEFGHIJ")).toBe("0123456789…CDEFGHIJ");
  });
});

describe("exact amounts", () => {
  test("msatExact keeps up to three decimals, drops trailing zeros", async () => {
    const { msatExact, digits } = await import("../src/format");
    expect(msatExact(12_345_500)).toBe("12,345.5 sat");
    expect(msatExact(1_000)).toBe("1 sat");
    expect(msatExact(1)).toBe("0.001 sat");
    expect(msatExact(0)).toBe("0 sat");
    expect(digits(1234567)).toBe("1,234,567");
  });
});
