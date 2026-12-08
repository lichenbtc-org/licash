// A fee in a row that opens what it is made of, after Android's FeeLine and
// FeeSheet (Fees.kt): its amount and share on the row, its parts by who
// gets them in the sheet, and what is known and not said plainly.

import { useState } from "preact/hooks";
import { rateLines, breakdown, type FeeBreakdown } from "./fees";
import { msat, share } from "./format";
import { Breakdown, feeSlices } from "./breakdown";
import { Line, More, Say, Sheet } from "./parts";

/** The fee `fee` of `amount` (msat) as a row: `value` if not its amount; a tap opens `parts`. */
export function FeeLine(props: { label: string; fee: number; amount: number; value?: string; parts?: FeeBreakdown; testid?: string }) {
  const [showing, setShowing] = useState(false);
  const value = props.value ?? (props.fee === 0 ? "None" : msat(props.fee));
  return (
    <>
      <button class="line fee-line" onClick={() => setShowing(true)} data-testid={props.testid ?? "fee"} aria-haspopup="dialog">
        <span class="label">{props.label}</span>
        <span class="value">
          {value}
          {share(props.fee, props.amount) ? <span class="quiet-part"> · {share(props.fee, props.amount)}</span> : null}
        </span>
      </button>
      {showing ? <FeeSheet fee={props.parts ?? breakdown(props.amount, props.fee)} close={() => setShowing(false)} /> : null}
    </>
  );
}

/** What a fee is made of, as one bar of its parts against the amount it is of, and a row of each; the rate it was figured by is for those who want it, under More. */
export function FeeSheet(props: { fee: FeeBreakdown; close: () => void }) {
  const { fee } = props;
  const rate = rateLines(fee);
  const parts: [string, number][] = fee.components.length ? fee.components : [[fee.totalLabel, fee.fee]];
  return (
    <Sheet title={fee.title} close={props.close}>
      <div data-testid="fee-sheet">
        <Line label={fee.amountLabel} value={msat(fee.amount)} />
        <Breakdown slices={feeSlices(parts, msat)} whole={fee.amount} />
        <Line label={fee.totalLabel} value={msat(fee.fee)} />
        <Say text={fee.explanation} />
        {rate.length ? (
          <More>
            {rate.map(([label, value]) => (
              <Line key={label} label={label} value={value} />
            ))}
            <Say text="The relative fee is rounded up to a whole millisatoshi." />
          </More>
        ) : null}
      </div>
    </Sheet>
  );
}
