// What a hub's neighbours offer for moving money: how many swap providers
// move it in and out, up to how much and for what fee (the cores' `ways`).

import { feeOf, sat } from "./format";
import type { HubWays, HubWay } from "./types";

export interface WayRow {
  title: string;
  value: string;
  sub: string | null;
}

const providers = (n: number): string => (n === 1 ? "1 provider" : `${n} providers`);

/** Whether the way moves anything now: a provider that names a limit above nothing. */
export const isOpen = (way: HubWay): boolean => way.providers > 0 && (way.most_msat ?? 0) > 0;

/** `Out up to 50,000 sat`, or `No way out now`: the line a found hub adds to its sub. */
export function outLine(ways: HubWays): string {
  return isOpen(ways.out) ? `Out up to ${sat(Math.floor(ways.out.most_msat! / 1000))}` : "No way out now";
}

/** One way as a row: its most, then its fee at `amount_msat` and its providers, or `None now`. */
export function wayRow(title: string, way: HubWay, amount_msat: number): WayRow {
  if (!isOpen(way)) return { title, value: "None now", sub: null };
  const parts: string[] = [];
  if (way.fee_msat !== undefined) parts.push(way.fee_msat <= 0 ? "No fee" : `Fee ${feeOf(way.fee_msat, amount_msat)}`);
  parts.push(providers(way.providers));
  return { title, value: `Up to ${sat(Math.floor(way.most_msat! / 1000))}`, sub: parts.join(" · ") };
}

const RAILS: [string, keyof HubWays["into_by"]][] = [
  ["Licash", "licash"],
  ["onchain", "onchain"],
  ["over Lightning", "lightning"],
];

/** The rows of "Moving money": one in, one out; in advanced mode each rail of each too. */
export function wayRows(ways: HubWays, advanced: boolean): WayRow[] {
  const rows = [wayRow("In", ways.into, ways.amount_msat), wayRow("Out", ways.out, ways.amount_msat)];
  if (!advanced) return rows;
  for (const [side, by] of [["In", ways.into_by], ["Out", ways.out_by]] as const) {
    for (const [rail, key] of RAILS) rows.push(wayRow(`${side} · ${rail}`, by[key], ways.amount_msat));
  }
  return rows;
}
