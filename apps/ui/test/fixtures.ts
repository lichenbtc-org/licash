// Written by licash-desktop's tests (apps/desktop/host/tests/view.rs):
// what the host answers, typed as the view reads it. Not by hand.

import type {
  Activity,
  AppTerms,
  Balance,
  BalancePoint,
  BalanceSample,
  BackupFound,
  BackupStep,
  Bridge,
  BridgeAccount,
  BridgeTopUp,
  Code,
  ColdStorage,
  ConnectedApp,
  Contact,
  Contract,
  ContractExit,
  ContractFee,
  ContractFit,
  ContractInspection,
  ContractOffer,
  ContractQuote,
  ContractSafety,
  DonationAddress,
  ExitConsent,
  ExportedNotes,
  ExtraCode,
  Failure,
  FeesRaised,
  ForceCloseFees,
  FoundHub,
  FrozenHub,
  Holding,
  HostState,
  Hub,
  HubExport,
  HubKeys,
  HubWays,
  ImportedNotes,
  ImportSource,
  InvoiceQuote,
  LightningInvoice,
  LnurlPay,
  MoveQuote,
  NoteOptimization,
  Notes,
  Paid,
  PaidContract,
  PaidContractQuote,
  PayoutQuote,
  PayQuote,
  PreparedBackup,
  Recovery,
  RecoveredClose,
  Scanned,
  StateBundle,
  Stats,
  Storage,
  TorStatus,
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
  "exits": [],
  "problem": "the mailbox: unreachable",
  "connections": [
    {
      "kind": "bitcoin",
      "name": "Bitcoin",
      "state": "trying",
      "detail": "Catching up: block 21 of 20",
      "ms": null,
      "url": null
    },
    {
      "kind": "hub",
      "name": "hub.example",
      "state": "ok",
      "detail": "Reached",
      "ms": 241,
      "url": "https://hub.example"
    },
    {
      "kind": "relays",
      "name": "Mailbox relays",
      "state": "down",
      "detail": "None reached: payments to you wait there until one is",
      "ms": null,
      "url": null
    },
    {
      "kind": "tor",
      "name": "Tor",
      "state": "down",
      "detail": "Stuck: no route",
      "ms": null,
      "url": null
    }
  ],
  "checking": false,
  "revision": 7,
  "backup": null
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
  "fees": 0,
  "opening_coins": 0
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
export const hubWays: HubWays = {
  "amount_msat": 100000000,
  "into": {
    "providers": 3,
    "most_msat": 2000000000,
    "fee_msat": 250000
  },
  "out": {
    "providers": 2,
    "most_msat": 500000000,
    "fee_msat": 400000
  },
  "into_by": {
    "licash": {
      "providers": 1,
      "most_msat": 1000000000,
      "fee_msat": 250000
    },
    "onchain": {
      "providers": 2,
      "most_msat": 2000000000,
      "fee_msat": 300000
    },
    "lightning": {
      "providers": 0
    }
  },
  "out_by": {
    "licash": {
      "providers": 0
    },
    "onchain": {
      "providers": 2,
      "most_msat": 500000000,
      "fee_msat": 400000
    },
    "lightning": {
      "providers": 1,
      "most_msat": 100000000,
      "fee_msat": 0
    }
  }
};
export const noWays: HubWays = {
  "amount_msat": 100000000,
  "into": {
    "providers": 1,
    "most_msat": 300000000,
    "fee_msat": 500000
  },
  "out": {
    "providers": 0
  },
  "into_by": {
    "licash": {
      "providers": 0
    },
    "onchain": {
      "providers": 1,
      "most_msat": 300000000,
      "fee_msat": 500000
    },
    "lightning": {
      "providers": 0
    }
  },
  "out_by": {
    "licash": {
      "providers": 0
    },
    "onchain": {
      "providers": 0
    },
    "lightning": {
      "providers": 0
    }
  }
};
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
export const contacts: Contact[] = [
  {
    "code": "licash1...",
    "name": "Alice"
  }
];
export const holdings: Holding[] = [
  {
    "available_msat": 5000,
    "hub": "https://hub.example",
    "pending_msat": 0
  }
];
export const notes: Notes[] = [
  {
    "count": 5,
    "denomination_msat": 1000,
    "hub": "https://hub.example"
  }
];
export const stats: Stats = {
  "events": [
    {
      "amount_msat": 1000,
      "at": 1700000000,
      "fee_msat": 10,
      "flow": "sent",
      "hub_fee_msat": 5,
      "id": "e1",
      "network_fee_msat": null,
      "provider_fee_msat": null,
      "state": "done",
      "took": 2,
      "way": "licash"
    }
  ],
  "unlinks": [
    {
      "amount_msat": 1000,
      "at": 1700000000,
      "waited": 60
    }
  ]
};
export const balancePoints: BalancePoint[] = [
  {
    "at": 1700000000,
    "bitcoin_msat": 1000,
    "hubs": [
      {
        "amount_msat": 5000,
        "hub": "https://hub.example"
      }
    ],
    "licash_msat": 5000
  }
];
export const balanceSamples: BalanceSample[] = [
  {
    "at": 1700000000,
    "balance": {
      "covered_msat": 0,
      "fees": 0,
      "kept": 0,
      "moving": 0,
      "notes_msat": 0,
      "notes_pending_msat": 0,
      "onchain": 0,
      "opening": 0,
      "opening_coins": 0,
      "reserved": 0
    }
  }
];
export const feesRaised: FeesRaised[] = [
  {
    "agreed": {
      "lock": {
        "base_msat": 1000,
        "ppm": 100
      },
      "output_msat": 0,
      "refund": {
        "base_msat": 1000,
        "ppm": 100
      },
      "spend": {
        "base_msat": 1000,
        "ppm": 100
      }
    },
    "charged": {
      "lock": {
        "base_msat": 1000,
        "ppm": 100
      },
      "output_msat": 0,
      "refund": {
        "base_msat": 1000,
        "ppm": 100
      },
      "spend": {
        "base_msat": 1000,
        "ppm": 100
      }
    },
    "hub": "https://hub.example"
  }
];
export const optimization: NoteOptimization = {
  "fee_msat": 20,
  "hub": "https://hub.example",
  "id": null,
  "notes_after": 3,
  "notes_before": 9,
  "value_msat": 5000
};
export const extraCodes: ExtraCode[] = [
  {
    "code": null,
    "created_at": 1700000000,
    "fees_msat": 4,
    "index": 1,
    "label": "Shop",
    "payments": 2,
    "received_msat": 2000
  }
];
export const donation: DonationAddress = {
  "address": "me@example.com",
  "fee_base_msat": 1000,
  "fee_ppm": 100,
  "lnurl": "lnurl1...",
  "max_msat": 1000000,
  "min_msat": 1000,
  "name": null,
  "name_fee_msat": 0,
  "provider": "https://swaps.example",
  "reachable": true,
  "stocked": true
};
export const moveQuote: MoveQuote[] = [
  {
    "amount_msat": 5000,
    "fee_msat": 30,
    "from": "https://a.example",
    "lock_fee_msat": 1,
    "margin": 6,
    "provider": "https://swaps.example",
    "provider_name": null,
    "to": "https://b.example"
  }
];
export const torStatus: TorStatus | null = {
  "blocked": null,
  "percent": 100,
  "ready": true,
  "summary": "ready"
};
export const storage: Storage = {
  "logs": 100000,
  "tor": 4000000,
  "total": 5300000,
  "wallet": 1200000
};
export const logLines: string[] = [
  "2026-12-05T10:00:00.000000Z  INFO licash_desktop: opened a wallet of mutinynet"
];
export const frozen: FrozenHub[] = [
  {
    "frozen_at": 1700000000,
    "hub": "https://hub.example",
    "pairing": "pair"
  }
];
export const hubExport: HubExport = {
  "amount_msat": 3000,
  "export": "notes...",
  "hub": "https://hub.example",
  "locked_msat": 0,
  "locks": 0,
  "notes": 3
};
export const hubKeys: HubKeys[] = [
  {
    "address": "bcrt1q...",
    "close_root": null,
    "url": "https://hub.example"
  }
];
export const contract: Contract = {
  "cap": 100000,
  "closes_at": 901000,
  "covers_msat": 100000000,
  "created_at": 1700000000,
  "funded": 0,
  "funded_received": false,
  "funding": null,
  "hub": "https://hub.example",
  "id": "c1",
  "mock": false,
  "paid_from": 0,
  "price": 900,
  "progress": 20,
  "protects_until": 900000,
  "renew_by": 899000,
  "reserve": 1000,
  "seconds_left": 900,
  "state": {
    "type": "protecting"
  },
  "step": {
    "seconds": 4,
    "type": "preparing"
  },
  "transfer": {
    "bytes": 10,
    "expected": 100,
    "expected_known": true,
    "seconds": 2
  }
};
export const contractQuote: ContractQuote = {
  "after_assert": 144,
  "blocks": 4320,
  "cap": 100000,
  "coin": 120000,
  "coins": [
    {
      "outpoint": "0000000000000000000000000000000000000000000000000000000000000000:0",
      "value": 100000
    }
  ],
  "costly": [],
  "denominations": [
    1,
    2,
    4
  ],
  "download": 1000000,
  "dust": 330,
  "exit_blocks": 2016,
  "funded_notes": 3,
  "hub": "https://hub.example",
  "lost_blocks": 600,
  "mock": false,
  "price": 900,
  "protects_for": 4000,
  "range": {
    "fee": 500,
    "max_blocks": 52560,
    "max_cap": 1000000,
    "min_blocks": 144,
    "min_cap": 10000,
    "per_coin": 10,
    "ppm_year": 20000,
    "ppm_year_funded": 10000,
    "reserve": 1000,
    "year_blocks": 52560
  },
  "suggested_blocks": 4320,
  "suggested_cap": 100000
};
export const hubWithVaults: Hub = {
  "contracts": {
    "blocks": 144,
    "cap": 10000,
    "exit_blocks": 2016,
    "full": false,
    "funds": 500000,
    "mock": false,
    "price": 1500,
    "range": {
      "fee": 500,
      "max_blocks": 52560,
      "max_cap": 1000000,
      "min_blocks": 144,
      "min_cap": 10000,
      "per_coin": 10,
      "ppm_year": 20000,
      "ppm_year_funded": 10000,
      "reserve": 1000,
      "year_blocks": 52560
    }
  },
  "deposit_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "deposits": {
    "max": 4000,
    "min": 1000
  },
  "fee_base_msat": 1000,
  "fee_output_msat": 0,
  "fee_ppm": 0,
  "lock_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "mailbox": true,
  "refund_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "silent": true,
  "url": "https://hub.example"
};
export const hubWithFixedVault: Hub = {
  "contracts": {
    "blocks": 144,
    "cap": 10000,
    "exit_blocks": null,
    "full": false,
    "funds": null,
    "mock": false,
    "price": 1500,
    "range": null
  },
  "deposit_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "deposits": {
    "max": 4000,
    "min": 1000
  },
  "fee_base_msat": 1000,
  "fee_output_msat": 0,
  "fee_ppm": 0,
  "lock_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "mailbox": true,
  "refund_fee": {
    "base_msat": 1000,
    "ppm": 100
  },
  "silent": true,
  "url": "https://hub.example"
};
export const contractFee: ContractFee = {
  "interest": 82,
  "interest_funded": 41,
  "opening": 500
};
export const contractFit: ContractFit = {
  "cap": 298255,
  "funded": 298255
};
export const contractOffers: ContractOffer[] = [
  {
    "quote": {
      "after_assert": 144,
      "blocks": 4320,
      "cap": 100000,
      "coin": 120000,
      "coins": [
        {
          "outpoint": "0000000000000000000000000000000000000000000000000000000000000000:0",
          "value": 100000
        }
      ],
      "costly": [],
      "denominations": [
        1,
        2,
        4
      ],
      "download": 1000000,
      "dust": 330,
      "exit_blocks": 2016,
      "funded_notes": 3,
      "hub": "https://hub.example",
      "lost_blocks": 600,
      "mock": false,
      "price": 900,
      "protects_for": 4000,
      "range": {
        "fee": 500,
        "max_blocks": 52560,
        "max_cap": 1000000,
        "min_blocks": 144,
        "min_cap": 10000,
        "per_coin": 10,
        "ppm_year": 20000,
        "ppm_year_funded": 10000,
        "reserve": 1000,
        "year_blocks": 52560
      },
      "suggested_blocks": 4320,
      "suggested_cap": 100000
    },
    "type": "quoted"
  },
  {
    "type": "not_offered",
    "why": {
      "closing": false,
      "hub": "https://hub.example",
      "type": "busy"
    }
  }
];
export const inspection: ContractInspection = {
  "address": "bcrt1p...",
  "claim_limit": 10,
  "denominations": [
    1,
    2
  ],
  "denominations_msat": [
    125,
    250,
    500,
    1000,
    2000
  ],
  "extra_output": 0,
  "graph_version": 1,
  "holder_reserve": 1000,
  "hub_reserve": 1000,
  "keyset": "ks",
  "locked": 100000,
  "note_limit": 100,
  "payout_pool": 0,
  "payout_unit": 1,
  "program": "p",
  "smallest_output": 512
};
export const paidQuote: PaidContractQuote = {
  "blocks": 4320,
  "cap": 100000,
  "funded": 50000,
  "hub": "https://hub.example",
  "least": null,
  "payout": {
    "address": "bcrt1q...",
    "amount": 10000,
    "claim_fee": 150,
    "depth": 1,
    "fee_msat": 300000,
    "hub": "https://hub.example",
    "lock_fee_msat": 1000,
    "provider": "https://swaps.example",
    "provider_fee_msat": 100000,
    "provider_name": "Swaps"
  },
  "price": 900,
  "value": 50000
};
export const paidContracts: PaidContract[] = [
  {
    "hub": "https://hub.example",
    "ticket": "t1",
    "value": 50000
  }
];
export const forceFees: ForceCloseFees = {
  "challenge": "tight",
  "challenge_rate": 4.0,
  "challenge_shortfall": null,
  "hour_rate": 5.0,
  "minimum_rate": 1.0,
  "publication": "enough",
  "publication_rate": 4.0
};
export const recovery: Recovery = {
  "assertion": null,
  "claimed": 5000,
  "corrected": null,
  "deadline": null,
  "error": null,
  "fee_capped": false,
  "fold": null,
  "id": "r1",
  "irrevocable": false,
  "next_at": 100,
  "notes": 3,
  "payout": null,
  "proved": false,
  "publication": null,
  "received": null,
  "request": null,
  "response": null,
  "stage": "claimed",
  "steps": [
    {
      "amount": 5000,
      "by": null,
      "height": null,
      "kind": "claimed",
      "mark": "done",
      "txid": null
    },
    {
      "amount": null,
      "by": 100,
      "height": null,
      "kind": "request",
      "mark": "now",
      "txid": null
    },
    {
      "amount": null,
      "by": null,
      "height": null,
      "kind": "publication",
      "mark": "next",
      "txid": null
    },
    {
      "amount": null,
      "by": null,
      "height": null,
      "kind": "sweep",
      "mark": "next",
      "txid": null
    }
  ],
  "sweep": null,
  "timeout": null
};
export const recoveredClose: RecoveredClose[] = [
  {
    "attempt": 0,
    "coin": "c",
    "height": 10,
    "outpoint": "00:0",
    "refund": null,
    "refundable_after": 20,
    "spent_by": null,
    "value": 1000
  }
];
export const safety: ContractSafety = {
  "assert_height": 90,
  "challenge_window": 144,
  "exit_blocks": 2016,
  "exit_margin": 2016,
  "request_by": 100,
  "response_window": 10,
  "timeout_slack": 6
};
export const exitConsent: ExitConsent = {
  "address": "bcrt1q...",
  "exit_margin": 2016,
  "given_at": 1700000000
};
export const exits: ContractExit[] = [
  {
    "cash_at": 10,
    "error": null,
    "force_at": 20,
    "hub": "https://hub.example",
    "id": "c1",
    "owed": 0,
    "step": "needs_consent",
    "uncovered": 5
  }
];
export const cold: ColdStorage = {
  "balance": 0,
  "birthday": 1,
  "coins": 0,
  "keep": 0,
  "key": "tpubD6NzVbkrYhZ4Wzu6QJLBsF4BhbTfrCWQdM2hL8hiP4Y5P1gio1EABncX6ztc5BZpWUoZBqZb6iwFJKyndpeBSboSCV1kbxtbnZxzyS75SPU",
  "max_fee_percent": 1.0,
  "next": "bcrt1pmkmsmhwdsyecs637gz3ncutymgrdtu48uyg0s04wvtfnwfns7k0shz0lur",
  "pending": null,
  "scanned": null,
  "script": "tr",
  "threshold": 50000
};
export const backupStep: BackupStep = {
  "run": {
    "delete": [],
    "folder": "f",
    "generation": 3,
    "write": [
      "a.blob"
    ]
  },
  "type": "write"
};
export const backupFound: BackupFound = {
  "generation": 3,
  "made_at": 1700000000,
  "newer_unusable": 0,
  "writers": 1
};
export const preparedBackup: PreparedBackup = {
  "files": [
    {
      "base64": "AAAA",
      "name": "a.blob"
    }
  ],
  "step": {
    "type": "unchanged"
  }
};
export const stateBundle: StateBundle = {
  "base64": "AAAA",
  "name": "licash-state-regtest.bundle"
};
export const bridges: Bridge[] = [
  {
    "addresses": true,
    "created_at": 1700000000,
    "hub": "https://hub.example",
    "max_balance_msat": null,
    "max_payment_msat": 1000000,
    "name": "Bridge",
    "open": true,
    "rules": {
      "below_msat": 1000,
      "daily_msat": 10000,
      "max_fee_msat": null,
      "up_to_msat": 5000
    },
    "url": "https://bridge.example"
  }
];
export const bridgeAccount: BridgeAccount = {
  "activity": [
    {
      "amount_msat": 1000,
      "app": null,
      "created_at": 1700000000,
      "description": "top up",
      "fee_msat": 0,
      "incoming": true,
      "settled_at": null,
      "state": "done"
    }
  ],
  "apps": [
    {
      "budget_msat": 10000000,
      "created_at": 1700000000,
      "expires_at": null,
      "key": "abababababababababababababababababababababababababababababababab",
      "max_payment_msat": 1000000,
      "name": "Wallet app",
      "pay": true,
      "period": "monthly",
      "receive": true,
      "revoked": false,
      "spent_msat": 5000
    }
  ],
  "balance_msat": 5000,
  "lightning_address": "me@bridge.example",
  "reserved_msat": 0
};
export const appTerms: AppTerms = {
  "budget_msat": 10000000,
  "expires_at": null,
  "max_payment_msat": null,
  "name": "Wallet app",
  "pay": true,
  "period": "monthly",
  "receive": true
};
export const connectedApp: ConnectedApp = {
  "app": {
    "budget_msat": 10000000,
    "created_at": 1700000000,
    "expires_at": null,
    "key": "abababababababababababababababababababababababababababababababab",
    "max_payment_msat": 1000000,
    "name": "Wallet app",
    "pay": true,
    "period": "monthly",
    "receive": true,
    "revoked": false,
    "spent_msat": 5000
  },
  "uri": "nostr+walletconnect://..."
};
export const bridgeTopUps: BridgeTopUp[] = [
  {
    "credits_msat": 1000,
    "error": null,
    "url": "https://bridge.example"
  }
];
export const exportedNotes: ExportedNotes = {
  "export": "notes...",
  "imported": {
    "added": 3,
    "amount_msat": 7000,
    "known": 1,
    "locked_msat": 0,
    "locks": 0,
    "source": "bridge",
    "unknown": 0
  }
};
export const importedNotes: ImportedNotes = {
  "added": 3,
  "amount_msat": 7000,
  "known": 1,
  "locked_msat": 0,
  "locks": 0,
  "source": "bridge",
  "unknown": 0
};
export const importSources: ImportSource[] = [
  {
    "amount_msat": 7000,
    "claimed": 0,
    "dropped": 0,
    "locked_msat": 0,
    "locks": 0,
    "notes": 3,
    "source": "bridge"
  }
];
