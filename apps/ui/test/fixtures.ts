// Written by licash-desktop's tests (apps/desktop/host/tests/view.rs):
// what the host answers, typed as the view reads it. Not by hand.

import type {
  Activity,
  Balance,
  Code,
  Failure,
  FoundHub,
  HostState,
  InvoiceQuote,
  LightningInvoice,
  LnurlPay,
  Paid,
  PayoutQuote,
  PayQuote,
  Scanned,
} from "../src/types";

export const state: HostState = {
  "open": true,
  "network": "mutinynet",
  "chain": "esplora+https://mutinynet.example/api",
  "tor": false,
  "scan": {
    "from": 10,
    "next": 21,
    "height": 20,
    "tweaks": true,
    "found": 1,
    "found_value": 50000
  },
  "incoming": [
    {
      "id": "a1",
      "kind": "received",
      "state": "pending",
      "amount_msat": 21000,
      "fee_msat": 1000,
      "detail": "hub.example",
      "at": 1700000000,
      "memo": "coffee",
      "from": null,
      "code": null
    }
  ],
  "problem": "the mailbox: unreachable",
  "revision": 7
};
export const history: Activity[] = [
  {
    "id": "a1",
    "kind": "received",
    "state": "pending",
    "amount_msat": 21000,
    "fee_msat": 1000,
    "detail": "hub.example",
    "at": 1700000000,
    "memo": "coffee",
    "from": null,
    "code": null
  }
];
export const balance: Balance = {
  "notes_msat": 1000000,
  "notes_pending_msat": 0,
  "onchain": 50000,
  "moving": 0,
  "kept": 0,
  "opening": 0,
  "covered_msat": 0,
  "reserved": 0,
  "fees": 0
};
export const found: FoundHub[] = [
  {
    "name": "Hub",
    "hub": {
      "url": "https://hub.example",
      "fee_base_msat": 1000,
      "fee_ppm": 0,
      "fee_output_msat": 0,
      "deposits": {
        "min": 1000,
        "max": 4000
      },
      "silent": true,
      "mailbox": true,
      "lock_fee": {
        "base_msat": 1000,
        "ppm": 100
      },
      "refund_fee": {
        "base_msat": 1000,
        "ppm": 100
      },
      "deposit_fee": {
        "base_msat": 1000,
        "ppm": 100
      },
      "contracts": null
    }
  }
];
export const code: Code = {
  "text": "licash1...",
  "qr": "LICASH1...",
  "address": null,
  "silent": "sprt1..."
};
export const scanned: Scanned[] = [
  {
    "type": "code",
    "amount_msat": 1000,
    "notes": true
  },
  {
    "type": "visit",
    "amount_msat": null
  },
  {
    "type": "bitcoin",
    "address": "bcrt1q...",
    "amount": 1000
  },
  {
    "type": "payment"
  },
  {
    "type": "invoice",
    "amount_msat": 1000,
    "description": null
  },
  {
    "type": "lnurl",
    "payee": "someone@example.com"
  }
];
export const payQuote: PayQuote = {
  "hub": "https://hub.example",
  "amount_msat": 10000,
  "fee_msat": 1000,
  "swap_from": null,
  "swapped_msat": 0,
  "swap_fee_msat": 0,
  "trusted": true
};
export const paid: Paid = {
  "id": "p1",
  "amount_msat": 10000,
  "hub": "https://hub.example",
  "kept": true,
  "delivered": false,
  "handover": null,
  "undelivered": null
};
export const invoiceQuote: InvoiceQuote = {
  "hub": "https://hub.example",
  "amount_msat": 10000,
  "fee_msat": 2000,
  "description": "coffee",
  "provider": {
    "url": "https://swaps.example",
    "name": null,
    "fee_msat": 1000,
    "lock_fee_msat": 1000,
    "refund_blocks": 144
  }
};
export const invoice: LightningInvoice = {
  "hash": "0000000000000000000000000000000000000000000000000000000000000000",
  "hub": "https://hub.example",
  "amount_msat": 10000,
  "request": "lnbcrt...",
  "asks_msat": 10100,
  "state": "done",
  "reason": null
};
export const lnurl: LnurlPay = {
  "payee": "someone@example.com",
  "min_msat": 1000,
  "max_msat": 1000000,
  "description": null,
  "callback": "https://example.com/callback",
  "metadata": "[]"
};
export const payout: PayoutQuote = {
  "address": "bcrt1q...",
  "amount": 10000,
  "fee_msat": 300000,
  "provider_fee_msat": 100000,
  "claim_fee": 150,
  "lock_fee_msat": 1000,
  "hub": "https://hub.example",
  "provider": "https://swaps.example",
  "provider_name": "Swaps",
  "depth": 1
};
export const failures: Failure[] = [
  {
    "available_msat": 1000,
    "kind": "insufficient",
    "message": "2 sat needed, 1 sat available",
    "needed_msat": 2000
  },
  {
    "kind": "unknown_hub",
    "message": "a payment at hub https://hub.example, not trusted yet",
    "url": "https://hub.example"
  },
  {
    "kind": "needs_tor",
    "message": "an onion hub is reached through Tor: turn it on"
  }
];
