// What the mock host answers to the core's pricing calls (`contract_price`,
// `contract_fee`, `contract_fit`, `contract_cap_at_least`, `contract_max_cap`):
// a simple stand-in, so the shots show a sheet choosing a vault's terms. It is
// not the core's arithmetic (no payout rounding of a cap, no notes a part is
// made of): that is the core's, tested in apps/desktop/host/tests/view.rs. So
// the numbers of a shot are plausible, not the ones a hub would quote.

import type { ContractFee, ContractFit, ContractRange } from "../../src/types";

const rate = (ppm: number, cap: number, blocks: number, year: number): number => Math.floor((ppm * cap * blocks) / (1_000_000 * Math.max(year, 1)));

export function fee(r: ContractRange, cap: number, blocks: number, funded: number): ContractFee {
  const f = Math.min(funded, cap);
  return { opening: r.fee, interest: rate(r.ppm_year, cap - f, blocks, r.year_blocks), interest_funded: rate(r.ppm_year_funded, f, blocks, r.year_blocks) };
}

export const price = (r: ContractRange, cap: number, blocks: number, funded: number): number => {
  const f = fee(r, cap, blocks, funded);
  return r.reserve + f.opening + f.interest + f.interest_funded;
};

export const capAtLeast = (r: ContractRange, sat: number): number | null => (Math.max(sat, r.min_cap) <= r.max_cap ? Math.max(sat, r.min_cap) : null);

export const maxCap = (r: ContractRange, coin: number): number | null => {
  const most = Math.min(coin * r.per_coin, r.max_cap);
  return most >= r.min_cap ? most : null;
};

/** The most of her part a coin pays beside the price, the cap of her part or the least asked. */
export function fit(r: ContractRange, blocks: number, coin: number, least: number): ContractFit | null {
  const cap = (funded: number) => capAtLeast(r, Math.max(funded, least));
  const pays = (funded: number): number => {
    const c = cap(funded);
    return c === null ? Infinity : funded + price(r, c, blocks, funded);
  };
  if (pays(1) > coin) return null;
  let [low, high] = [1, coin];
  while (low < high) {
    const mid = low + Math.ceil((high - low) / 2);
    if (pays(mid) <= coin) low = mid;
    else high = mid - 1;
  }
  return { cap: cap(low)!, funded: low };
}

/** The mock host's answers, by call name. */
export const pricing = {
  contract_price: (a: Record<string, unknown>) => price(a.range as ContractRange, a.cap as number, a.blocks as number, a.funded as number),
  contract_fee: (a: Record<string, unknown>) => fee(a.range as ContractRange, a.cap as number, a.blocks as number, a.funded as number),
  contract_cap_at_least: (a: Record<string, unknown>) => capAtLeast(a.range as ContractRange, a.sat as number),
  contract_max_cap: (a: Record<string, unknown>) => maxCap(a.range as ContractRange, a.coin as number),
  contract_fit: (a: Record<string, unknown>) => fit(a.range as ContractRange, a.blocks as number, a.coin as number, a.least_cap as number),
};
