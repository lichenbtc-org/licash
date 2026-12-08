// A whole split into its parts, as one bar and a legend of amounts, after
// Android's Breakdown.kt: where a coin paying for a contract goes, or what of
// an amount a fee is. One view of it, in place of a sentence of percentages.
// The parts are plain data (`Slice`), so they are tested without a screen.

import { sat } from "./format";

/** What a part is, which gives its color. */
export type Part = "fee" | "interest" | "reserve" | "balance" | "other";

/** One part: `weight` its width of the bar, `value` as said in the legend, `testid` its row's. */
export interface Slice {
  label: string;
  weight: number;
  value: string;
  part: Part;
  testid?: string;
}

/** A part in sat, said as `value` is. */
export const satSlice = (label: string, amount: number, part: Part, testid?: string): Slice => ({ label, weight: amount, value: sat(amount), part, testid });

/**
 * Where a coin of `coin` sat paying for a contract goes: the opening `fee` and `interest` it pays, the `reserve` held in her balance until the contract ends, the `funded` part into her balance to spend, and what is left over (less than dust, as no change comes back) to the network's fee. Parts of nothing left out; they add up to the coin, unless it is short of them.
 */
export function coinSlices(coin: number, fee: number, interest: number, reserve: number, funded: number): Slice[] {
  const rest = Math.max(0, coin - (fee + interest + reserve + funded));
  return [
    satSlice("Opening fee", fee, "fee", "contract-opening-fee"),
    satSlice("Interest", interest, "interest", "contract-interest"),
    satSlice("Reserve, stays yours", reserve, "reserve", "contract-reserve"),
    satSlice("Into your balance", funded, "balance", "contract-funded"),
    satSlice("Network fee", rest, "other", "contract-network-fee"),
  ].filter((s) => s.weight > 0);
}

const ORDER: Part[] = ["fee", "interest", "reserve", "balance", "other"];

/** The parts of a fee as slices, by who gets them, colored in turn. */
export const feeSlices = (parts: [string, number][], value: (amount: number) => string): Slice[] =>
  parts.filter(([, amount]) => amount > 0).map(([who, amount], i) => ({ label: who, weight: amount, value: value(amount), part: ORDER[i % ORDER.length]! }));

/** `slices` as one bar, each part as wide as its weight, then a row of each in a legend. The bar is `whole` wide (the sum of the parts if none): of a larger one, the rest is left empty. */
export function Breakdown(props: { slices: Slice[]; whole?: number }) {
  const shown = props.slices.filter((s) => s.weight > 0);
  const total = Math.max(props.whole ?? 0, shown.reduce((sum, s) => sum + s.weight, 0));
  if (total === 0) return null;
  return (
    <div class="breakdown">
      <div class="breakdown-bar" data-testid="breakdown-bar" role="img" aria-label="Where it goes">
        {shown.map((s) => (
          <span key={s.label} class={`breakdown-${s.part}`} style={{ flex: s.weight / total }} />
        ))}
      </div>
      {shown.map((s) => (
        <div key={s.label} class="breakdown-row" data-testid={s.testid}>
          <span class={`breakdown-dot breakdown-${s.part}`} />
          <span class="breakdown-label">{s.label}</span>
          <span class="breakdown-value">{s.value}</span>
        </div>
      ))}
    </div>
  );
}
