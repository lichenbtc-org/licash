// Where the money of a contract goes, drawn as two columns and the curves
// between them, after Android's ContractFlow.kt: what is put in on the left
// (what she sends and, when the hub's part is known, what it adds), what it
// becomes on the right. The hub's reserve is not known before a contract
// opens, so it is never drawn. The picture is plain data (`ContractFlow`) and
// its geometry (`layout`), so they are tested without a screen.

import { sat } from "./format";
import type { DepositSplit } from "./vault-logic";
import { SPLIT_INTEREST } from "./vault-logic";

/** What an end of the picture is, which gives its color and its test id. */
export type FlowEnd = "you" | "hub" | "spend" | "reserve" | "fee" | "network" | "room";

/** One end: its `label`, its `amount` in sat. */
export interface FlowNode {
  end: FlowEnd;
  label: string;
  amount: number;
}

/** `amount` sat going from one end to another. */
export interface FlowLink {
  from: FlowEnd;
  to: FlowEnd;
  amount: number;
}

/** What goes in (`from`) and where it goes (`to`), as `links`. `note` is said under it when the amounts are not the whole truth. */
export interface ContractFlow {
  from: FlowNode[];
  to: FlowNode[];
  links: FlowLink[];
  note?: string;
}

export const FLOW_YOU = "You send";
export const FLOW_HUB = "The hub adds";
export const FLOW_SPEND = "To spend now";
export const FLOW_RESERVE = "Back when it ends";
export const FLOW_FEE = "Hub fee";
export const FLOW_NETWORK = "Network fee";
export const FLOW_ROOM = "Room to receive";

const some = (n: { amount: number }) => n.amount > 0;

/**
 * What a contract's offer does with a coin of `coin` sat: the hub's `fee` (opening and interest), the `reserve` held for her until it ends, the `funded` part to spend now, and what is left over (less than dust, as no change comes back) to the network's fee. The hub adds `hubPart`, which is her room to receive. Ends of nothing are left out.
 */
export function offerFlow(coin: number, fee: number, reserve: number, funded: number, hubPart: number): ContractFlow {
  const rest = Math.max(0, coin - (fee + reserve + funded));
  const to = ([
    { end: "spend", label: FLOW_SPEND, amount: funded },
    { end: "reserve", label: FLOW_RESERVE, amount: reserve },
    { end: "fee", label: FLOW_FEE, amount: fee },
    { end: "network", label: FLOW_NETWORK, amount: rest },
    { end: "room", label: FLOW_ROOM, amount: hubPart },
  ] as FlowNode[]).filter(some);
  const from = ([
    { end: "you", label: FLOW_YOU, amount: coin },
    { end: "hub", label: FLOW_HUB, amount: hubPart },
  ] as FlowNode[]).filter(some);
  return { from, to, links: to.map((n) => ({ from: n.end === "room" ? "hub" : "you", to: n.end, amount: n.amount })) };
}

/** What a contract of fixed terms does with the coin of `coin` sat that pays it whole: the `price` is the `reserve` held for her (as the hub's terms say, 0 if not known) and the hub's fee, the rest of the coin her part, issued back as notes to spend, and the hub adds the rest of its `cap` as room to receive. */
export function quoteFlow(coin: number, price: number, cap: number, reserve: number): ContractFlow {
  const part = Math.max(0, coin - price);
  const cost = Math.min(coin, price);
  const held = Math.min(reserve, cost);
  return offerFlow(coin, cost - held, held, part, Math.max(0, cap - part));
}

/** What a first deposit of `deposit` sat does at a hub, `split` as its terms say now: her side only, as the hub's part is not known before it opens. When the hub takes interest, it comes off what she can spend: said so, not drawn. */
export function depositFlow(deposit: number, split: DepositSplit): ContractFlow {
  const to = ([
    { end: "spend", label: FLOW_SPEND, amount: split.spend },
    { end: "reserve", label: FLOW_RESERVE, amount: split.reserve },
    { end: "fee", label: FLOW_FEE, amount: split.fee },
  ] as FlowNode[]).filter(some);
  return {
    from: [{ end: "you", label: FLOW_YOU, amount: deposit }],
    to,
    links: to.map((n) => ({ from: "you", to: n.end, amount: n.amount })),
    note: split.interest ? SPLIT_INTEREST : undefined,
  };
}

/** An end placed in a column, in px from the top: its slot, and its bar of `bar` height, `barTop` from the top, centered in the slot. */
export interface Placed {
  node: FlowNode;
  top: number;
  height: number;
  barTop: number;
  bar: number;
}

/** A curve of `width`, from `fromY` on the left column's bar to `toY` on the right's, in the color of its `end`. */
export interface Ribbon {
  end: FlowEnd;
  fromY: number;
  toY: number;
  width: number;
}

export interface FlowLayout {
  height: number;
  left: Placed[];
  right: Placed[];
  ribbons: Ribbon[];
}

/** What the layout is made of, in px: the tallest column's bars share `span`, none thinner than `minBar`, each end at least `minSlot` tall, `gap` apart. */
export interface FlowSizes {
  span: number;
  minBar: number;
  minSlot: number;
  gap: number;
}

export const FLOW_SIZES: FlowSizes = { span: 120, minBar: 4, minSlot: 44, gap: 6 };

function column(nodes: FlowNode[], scale: number, sizes: FlowSizes, offset: number): Placed[] {
  let top = offset;
  return nodes.map((node) => {
    const bar = Math.max(node.amount * scale, sizes.minBar);
    const height = Math.max(bar, sizes.minSlot);
    const placed = { node, top, height, barTop: top + (height - bar) / 2, bar };
    top += height + sizes.gap;
    return placed;
  });
}

const heightOf = (nodes: FlowNode[], scale: number, sizes: FlowSizes) => {
  const last = column(nodes, scale, sizes, 0).at(-1);
  return last ? last.top + last.height : 0;
};

/**
 * `flow` placed: bars as tall as their amounts (the same scale on both sides, so what goes in is as tall as what comes out) but never thinner than `minBar`, the shorter column centered against the taller. Each curve leaves its source's bar in turn, as wide as its amount, and arrives at the middle of its end's bar.
 */
export function layout(flow: ContractFlow, sizes: FlowSizes = FLOW_SIZES): FlowLayout {
  const sum = (nodes: FlowNode[]) => nodes.reduce((n, x) => n + x.amount, 0);
  const most = Math.max(sum(flow.from), sum(flow.to));
  const scale = most > 0 ? sizes.span / most : 0;
  const fromHeight = heightOf(flow.from, scale, sizes);
  const toHeight = heightOf(flow.to, scale, sizes);
  const height = Math.max(fromHeight, toHeight);
  const left = column(flow.from, scale, sizes, (height - fromHeight) / 2);
  const right = column(flow.to, scale, sizes, (height - toHeight) / 2);
  const used = new Map<FlowEnd, number>();
  const ribbons: Ribbon[] = [];
  for (const link of flow.links) {
    const source = left.find((p) => p.node.end === link.from);
    const target = right.find((p) => p.node.end === link.to);
    if (!source || !target) continue;
    const width = Math.max(link.amount * scale, 2);
    const before = used.get(link.from) ?? 0;
    used.set(link.from, before + width);
    ribbons.push({ end: link.to, fromY: source.barTop + before + width / 2, toY: target.barTop + target.bar / 2, width });
  }
  return { height, left, right, ribbons };
}

/** `flow` drawn: ends as bars with their label and amount (`data-testid` `flow-` and the end), curves between. Said under it, its note. */
export function ContractFlowPicture(props: { flow: ContractFlow; testid?: string }) {
  const { flow } = props;
  if (flow.to.length === 0) return null;
  const placed = layout(flow);
  const said = [...flow.from, ...flow.to].map((n) => `${n.label} ${sat(n.amount)}`).join(", ");
  return (
    <div class="flow" data-testid={props.testid ?? "contract-flow"}>
      <div class="flow-picture" style={{ height: `${placed.height}px` }} role="img" aria-label={said}>
        <div class="flow-column flow-left">
          {placed.left.map((p) => (
            <FlowEndView key={p.node.end} p={p} />
          ))}
        </div>
        <svg class="flow-curves" viewBox={`0 0 100 ${placed.height}`} preserveAspectRatio="none" aria-hidden="true">
          {placed.ribbons.map((r) => (
            <path
              key={r.end}
              class={`flow-ribbon flow-${r.end}`}
              d={`M 0 ${r.fromY} C 50 ${r.fromY}, 50 ${r.toY}, 100 ${r.toY}`}
              stroke-width={r.width}
              vector-effect="non-scaling-stroke"
              fill="none"
            />
          ))}
        </svg>
        <div class="flow-column flow-right">
          {placed.right.map((p) => (
            <FlowEndView key={p.node.end} p={p} />
          ))}
        </div>
      </div>
      {flow.note ? (
        <p class="hint" data-testid="flow-note">
          {flow.note}
        </p>
      ) : null}
    </div>
  );
}

/** An end: its bar on the column's inner edge, its label and amount beside it. */
function FlowEndView(props: { p: Placed }) {
  const { p } = props;
  return (
    <div class="flow-end" style={{ top: `${p.top}px`, height: `${p.height}px` }}>
      <span class={`flow-bar flow-${p.node.end}`} style={{ top: `${p.barTop - p.top}px`, height: `${p.bar}px` }} />
      <span class="flow-label">{p.node.label}</span>
      <span class="flow-amount" data-testid={`flow-${p.node.end}`}>
        {sat(p.node.amount)}
      </span>
    </div>
  );
}
