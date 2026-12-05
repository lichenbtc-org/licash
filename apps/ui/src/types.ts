// What the wallet answers, as its Rust types serialize (licash-mobile's
// records and enums, and licash-desktop's State): snake_case fields,
// enums as snake_case strings, data enums tagged by `type`. Checked
// against JSON the Rust side writes (test/fixtures).

export type Network = "bitcoin" | "signet" | "mutinynet" | "regtest";

export type Kind =
  | "sent"
  | "received"
  | "moved"
  | "onchain"
  | "lightning"
  | "invoice"
  | "payout"
  | "contract"
  | "swap"
  | "optimized"
  | "funded"
  | "closed";

export type Stage = "done" | "pending" | "failed";

export interface Scan {
  from: number;
  next: number;
  height: number;
  tweaks: boolean;
  found: number;
  found_value: number;
}

export interface Activity {
  id: string;
  kind: Kind;
  state: Stage;
  amount_msat: number;
  fee_msat: number;
  detail: string;
  at: number | null;
  memo: string | null;
  from: string | null;
  code: string | null;
}

/** What the host or the web worker says of itself, pushed as it changes. */
export interface HostState {
  open: boolean;
  stored?: "none" | "locked" | "partial" | "open";
  network: Network | null;
  chain: string | null;
  tor: boolean;
  scan: Scan | null;
  incoming: Activity[];
  problem: string | null;
  revision: number;
}

export interface Balance {
  notes_msat: number;
  notes_pending_msat: number;
  onchain: number;
  moving: number;
  kept: number;
  opening: number;
  covered_msat: number;
  reserved: number;
  fees: number;
}

export interface Rate {
  base_msat: number;
  ppm: number;
}

export interface Hub {
  url: string;
  fee_base_msat: number;
  fee_ppm: number;
  fee_output_msat: number;
  deposits: { min: number; max: number } | null;
  silent: boolean;
  mailbox: boolean;
  lock_fee: Rate;
  refund_fee: Rate;
  deposit_fee: Rate | null;
  contracts: unknown;
}

export interface FoundHub {
  name: string | null;
  hub: Hub;
}

export interface Code {
  text: string;
  qr: string;
  address: string | null;
  silent: string | null;
}

export type Scanned =
  | { type: "code"; amount_msat: number | null; notes: boolean }
  | { type: "visit"; amount_msat: number | null }
  | { type: "bitcoin"; address: string; amount: number | null }
  | { type: "payment" }
  | { type: "invoice"; amount_msat: number; description: string | null }
  | { type: "lnurl"; payee: string };

export interface PayQuote {
  hub: string;
  amount_msat: number;
  fee_msat: number;
  swap_from: string | null;
  swapped_msat: number;
  swap_fee_msat: number;
  trusted: boolean;
}

export interface Paid {
  id: string;
  amount_msat: number;
  hub: string;
  kept: boolean;
  delivered: boolean;
  handover: string | null;
  undelivered: string | null;
}

export interface ViaProvider {
  url: string;
  name: string | null;
  fee_msat: number;
  lock_fee_msat: number;
  refund_blocks: number;
}

export interface InvoiceQuote {
  hub: string;
  amount_msat: number;
  fee_msat: number;
  description: string | null;
  provider: ViaProvider;
}

export interface LightningInvoice {
  hash: string;
  hub: string;
  amount_msat: number;
  request: string | null;
  asks_msat: number | null;
  state: Stage;
  reason: string | null;
}

export interface LnurlPay {
  payee: string;
  min_msat: number;
  max_msat: number;
  description: string | null;
  callback: string;
  metadata: string;
}

export interface PayoutQuote {
  address: string;
  amount: number;
  fee_msat: number;
  provider_fee_msat: number;
  claim_fee: number;
  lock_fee_msat: number;
  hub: string;
  provider: string;
  provider_name: string | null;
  depth: number;
}

/** A call refused or failed: the wallet's error, tagged by kind. */
export interface Failure {
  kind: string;
  message: string;
  [field: string]: unknown;
}
