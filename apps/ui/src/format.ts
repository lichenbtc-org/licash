// How amounts, fees, hubs and times read (apps/DESIGN.md): `12,345 sat`,
// digits grouped and the unit always said; a fee with its share of what
// it is charged on; a hub by its host.

/** Whole sats of `msat`, rounded up as a payer pays them. */
export function satsOf(msat: number): number {
  return Math.ceil(msat / 1000);
}

export function sat(sats: number): string {
  return `${Math.round(sats).toLocaleString("en-US")} sat`;
}

/** `12,345.5` or `21`: `amount` msat in sat, up to three decimals for a part of one, trailing zeros dropped (Format.kt `msatDigits`). */
export function msatDigits(amount: number): string {
  const whole = Math.floor(amount / 1000);
  const rest = Math.round(amount % 1000);
  const head = whole.toLocaleString("en-US");
  return rest === 0 ? head : `${head}.${String(rest).padStart(3, "0").replace(/0+$/, "")}`;
}

/**
 * `amounts` in msat, said to be compared (the parts of a fee, the rows of a card): all with three decimals when any has a fraction, so their lengths compare (`12.500`, `2.000`); as `msat` says them when none has (Format.kt `msatGroup`). A lone amount is `msat`.
 */
export function msatGroup(amounts: number[]): string[] {
  if (amounts.every((a) => Math.round(a) % 1000 === 0)) return amounts.map(msat);
  return amounts.map((a) => `${Math.floor(a / 1000).toLocaleString("en-US")}.${String(Math.round(a % 1000)).padStart(3, "0")} sat`);
}

/**
 * An amount alone in a value slot, split into its whole part, its decimals and what follows: `12,345.5 sat` as `12,345`, `.5`, ` sat`. Null for anything else (a sentence, a rate, a whole amount), which stays plain (Fraction.kt `withFraction`).
 */
export function splitFraction(value: string): [string, string, string] | null {
  const match = /^([+\u2212-]?\d[\d,]*)(\.\d+)( sat)?$/.exec(value);
  return match ? [match[1]!, match[2]!, match[3] ?? ""] : null;
}

/** `12,345.5 sat`: msat in sat with up to three decimals, exact (Format.kt `msat`). */
export function msat(amount: number): string {
  return `${msatDigits(amount)} sat`;
}

/**
 * A fee's share of `of`: two significant digits, ppm below 0.01% as every rate
 * says it (`3 ppm`, `<1 ppm`), whole numbers from 10%, none for no fee; 100%
 * only for all of it (Format.kt `share`).
 */
export function share(fee: number, of: number): string | null {
  if (fee <= 0 || of <= 0) return null;
  const percent = (fee / of) * 100;
  const millionths = Math.round((fee / of) * 1_000_000);
  if (millionths < 100) return millionths === 0 ? "<1 ppm" : `${millionths} ppm`;
  if (percent < 10) return `${Number(percent.toPrecision(2))}%`;
  const whole = Math.round(percent);
  return whole >= 100 && fee < of ? "99%" : `${digits(whole)}%`;
}

/** `12 sat · 0.24%`, or `None` for no fee. */
export function feeOf(feeMsat: number, ofMsat: number): string {
  if (feeMsat <= 0) return "None";
  const part = share(feeMsat, ofMsat);
  return part ? `${msat(feeMsat)} · ${part}` : msat(feeMsat);
}

/** A hub, or any service, by its host. */
export function host(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/**
 * A hub or provider by its host, an onion service's by its first letters
 * (the rest tells nobody anything), as the Android app says it
 * (Words.kt `name`): `qydin6is….onion:8080`. The whole host stays in a
 * tooltip and in Copy.
 */
export function shortHost(url: string): string {
  const full = host(url);
  const name = full.replace(/:\d+$/, "");
  const port = full.slice(name.length);
  const onion = name.replace(/\.onion$/i, "");
  return name.toLowerCase().endsWith(".onion") && onion.length > 12 ? `${onion.slice(0, 8)}….onion${port}` : full;
}

/** A long code or invoice as it is shown: its first 10 characters and last 8 (Android's). */
export function middle(text: string, head = 10, tail = 8): string {
  return text.length <= head + tail + 1 ? text : `${text.slice(0, head)}…${text.slice(-tail)}`;
}

/** A span from now to `seconds` since 1970, past: `just now`, `5 min ago`, `3 days ago`. */
export function ago(seconds: number, now = Date.now() / 1000): string {
  const span = Math.max(0, now - seconds);
  if (span < 60) return "just now";
  if (span < 3600) return `${Math.floor(span / 60)} min ago`;
  if (span < 86400) {
    const hours = Math.floor(span / 3600);
    return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  }
  const days = Math.floor(span / 86400);
  return `${days} day${days === 1 ? "" : "s"} ago`;
}

/** Sats typed by a person: digits, grouped or not; null if not that. */
export function parseSats(text: string): number | null {
  const digits = text.replace(/[\s,_]/g, "").replace(/sats?$/i, "");
  if (!/^\d{1,15}$/.test(digits)) return null;
  const sats = Number(digits);
  return sats > 0 ? sats : null;
}

/** `12.5` or `12,345` typed as sat, in msat: at most three decimals, else null, as is anything but an amount (Format.kt `msatOf`). */
export function msatOf(typed: string): number | null {
  const text = typed.trim().replace(/,/g, "");
  const [whole = "", decimals = ""] = text.split(".");
  if (text.split(".").length > 2 || (whole === "" && decimals === "")) return null;
  if (decimals.length > 3 || !/^\d*$/.test(whole + decimals)) return null;
  const sats = whole === "" ? 0 : Number(whole);
  if (!Number.isSafeInteger(sats * 1000)) return null;
  return sats * 1000 + Number(decimals.padEnd(3, "0"));
}

/** The most digits of whole sat an amount field takes. */
const MOST_DIGITS = 15;

/** The most decimals of a sat typed: a millisatoshi is the thousandth. */
const MOST_DECIMALS = 3;

/** Digits grouped by thousands: `12345` as `12,345`. */
const grouped = (digits: string): string => digits.replace(/\B(?=(\d{3})+$)/g, ",");

/**
 * What is typed in an amount field, as the field shows it: sat with up to
 * three decimals after a point, whole sat grouped (`12,345.5`, `0.25`), no
 * leading zeros but the one before the point (after Amount.kt `amountText`).
 * `was`, the text the field showed before: a comma typed right after it is
 * the point (keyboards of some languages have it), other commas are thousands,
 * dropped.
 */
export function amountText(typed: string, was = ""): string {
  const text = typed === `${was},` ? `${was.replace(/,/g, "")}.` : typed.replace(/,/g, "");
  const point = text.indexOf(".");
  const digits = (point < 0 ? text : text.slice(0, point)).replace(/\D/g, "").replace(/^0+/, "").slice(0, MOST_DIGITS);
  if (point < 0) return grouped(digits);
  const decimals = text.slice(point + 1).replace(/\D/g, "").slice(0, MOST_DECIMALS);
  return `${grouped(digits) || "0"}.${decimals}`;
}

/** Parts per million as a rate, the one way every screen says one: a percent to two significant digits (`0.1%`, `2%`, `1.5%`), ppm below 0.01% (`3 ppm`) (Format.kt `percent`). */
export function percent(ppm: number): string {
  if (ppm >= 1 && ppm < 100) return `${ppm} ppm`;
  return `${Number((ppm / 10_000).toPrecision(2))}%`;
}

/** What a rate charges, as Android words it (Words.kt `charge`): `None`, `1 sat`, `0.1%`, `1 sat + 0.1%`. */
export function charge(rate: { base_msat: number; ppm: number }): string {
  if (rate.base_msat === 0 && rate.ppm === 0) return "None";
  if (rate.ppm === 0) return msat(rate.base_msat);
  if (rate.base_msat === 0) return percent(rate.ppm);
  return `${msat(rate.base_msat)} + ${percent(rate.ppm)}`;
}

/** What a hub charges a payment in Licash: its rate, and a fee for each note it makes. */
export function paying(hub: { fee_base_msat: number; fee_ppm: number; fee_output_msat: number }): string {
  const rate = charge({ base_msat: hub.fee_base_msat, ppm: hub.fee_ppm });
  if (hub.fee_output_msat === 0) return rate;
  const each = msat(hub.fee_output_msat);
  return rate === "None" ? `${each} a note` : `${rate} + ${each} a note`;
}

/** A span of milliseconds as the largest unit it fills: `45 s`, `12 min`, `3 hours`, `2 days`. */
export function span(ms: number): string {
  const seconds = Math.round(ms / 1000);
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) return `${Math.round(seconds / 60)} min`;
  if (seconds < 86_400) {
    const hours = Math.round(seconds / 3600);
    return `${hours} hour${hours === 1 ? "" : "s"}`;
  }
  const days = Math.round(seconds / 86_400);
  return `${days} day${days === 1 ? "" : "s"}`;
}

/** A count with its digits grouped: `12,345`. */
export function digits(n: number): string {
  return Math.round(n).toLocaleString("en-US");
}
