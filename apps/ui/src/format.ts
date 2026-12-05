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

export function msat(msat: number): string {
  return sat(satsOf(msat));
}

/** A fee's share of `of`: two significant digits, `<0.01%` below them, none for no fee. */
export function share(fee: number, of: number): string | null {
  if (fee <= 0 || of <= 0) return null;
  const percent = (fee / of) * 100;
  if (percent < 0.01) return "<0.01%";
  return `${Number(percent.toPrecision(2))}%`;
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

/** Parts per million as a percent: `0.1%`, `2%`, `1.5%`. */
export function percent(ppm: number): string {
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

/** `12,345.5 sat`: msat in sat with up to three decimals, as Android shows a fee or a note (Format.kt `msat`). */
export function msatExact(amount: number): string {
  const whole = Math.floor(amount / 1000);
  const rest = Math.round(amount % 1000);
  const decimals = rest === 0 ? "" : `.${String(rest).padStart(3, "0").replace(/0+$/, "")}`;
  return `${whole.toLocaleString("en-US")}${decimals} sat`;
}

/** A count with its digits grouped: `12,345`. */
export function digits(n: number): string {
  return Math.round(n).toLocaleString("en-US");
}
