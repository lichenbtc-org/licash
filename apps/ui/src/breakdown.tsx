// A whole split into its parts, as one bar and a legend of amounts, after
// Android's Breakdown.kt: what of an amount a fee
// is. One view of it, in place of a sentence of percentages.
// The parts are plain data (`Slice`), so they are tested without a screen.

import { sat } from "./format";
import { Value } from "./parts";

/** What a part is, which gives its color: a contract's, or a fee's by who gets it (hub, provider, network). */
export type Part = "fee" | "interest" | "reserve" | "balance" | "other" | "hub" | "provider" | "network";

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

/** Who gets a part of a fee, by its name, which gives it its color: the hub, a provider, the Bitcoin network; "fee" for any other (Breakdown.kt `feePart`). */
export function feePart(who: string): Part {
  if (who.startsWith("Hub")) return "hub";
  if (/provider/i.test(who)) return "provider";
  if (/network/i.test(who)) return "network";
  return "fee";
}

/** The parts of a fee as slices, by who gets them, each in the color of its party, `value` saying each amount. */
export const feeSlices = (parts: [string, number][], value: (amount: number) => string): Slice[] =>
  parts.filter(([, amount]) => amount > 0).map(([who, amount]) => ({ label: who, weight: amount, value: value(amount), part: feePart(who) }));

/** `slices` as one bar, each part as wide as its weight, then a row, a swatch of its color, of each in a legend. The bar is `whole` wide (the sum of the parts if none): of a larger one, the rest is left empty. */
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
          <span class="breakdown-value">
            <Value value={s.value} />
          </span>
        </div>
      ))}
    </div>
  );
}
