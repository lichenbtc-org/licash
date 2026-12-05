//! The JSON the host answers, as the shared view's types read it: one
//! value of each, written as TypeScript to `apps/ui/test/fixtures.ts`,
//! which the view's type check then reads against `apps/ui/src/types.ts`.
//! Changed here, the file is written again with `LICASH_BLESS=1`.

use licash_desktop::{failure, State};
use licash_mobile::{
    Activity, Balance, Code, FoundHub, Hub, InvoiceQuote, Kind, LicashError, LightningInvoice,
    LnurlPay, Network, Paid, PayQuote, PayoutQuote, Range, Rate, Scan, Scanned, State as Stage,
    ViaProvider,
};
use serde::Serialize;

fn activity() -> Activity {
    Activity {
        id: "a1".into(),
        kind: Kind::Received,
        state: Stage::Pending,
        amount_msat: 21_000,
        fee_msat: 1_000,
        detail: "hub.example".into(),
        at: Some(1_700_000_000),
        memo: Some("coffee".into()),
        from: None,
        code: None,
    }
}

fn hub() -> Hub {
    let rate = Rate {
        base_msat: 1_000,
        ppm: 100,
    };
    Hub {
        url: "https://hub.example".into(),
        fee_base_msat: 1_000,
        fee_ppm: 0,
        fee_output_msat: 0,
        deposits: Some(Range {
            min: 1_000,
            max: 4_000,
        }),
        silent: true,
        mailbox: true,
        lock_fee: rate,
        refund_fee: rate,
        deposit_fee: Some(rate),
        contracts: None,
    }
}

fn payout() -> PayoutQuote {
    PayoutQuote {
        address: "bcrt1q...".into(),
        amount: 10_000,
        fee_msat: 300_000,
        provider_fee_msat: 100_000,
        claim_fee: 150,
        lock_fee_msat: 1_000,
        hub: "https://hub.example".into(),
        provider: "https://swaps.example".into(),
        provider_name: Some("Swaps".into()),
        depth: 1,
    }
}

/// `export const name: Type = json;`, a line of the fixtures.
fn constant(name: &str, ty: &str, value: impl Serialize) -> String {
    let json = serde_json::to_string_pretty(&value).unwrap();
    format!("export const {name}: {ty} = {json};\n")
}

#[test]
fn the_view_reads_what_the_host_answers() {
    let state = State {
        open: true,
        network: Some(Network::Mutinynet),
        chain: Some("esplora+https://mutinynet.example/api".into()),
        tor: false,
        scan: Some(Scan {
            from: 10,
            next: 21,
            height: 20,
            tweaks: true,
            found: 1,
            found_value: 50_000,
        }),
        incoming: vec![activity()],
        problem: Some("the mailbox: unreachable".into()),
        revision: 7,
    };
    let scanned = [
        Scanned::Code {
            amount_msat: Some(1_000),
            notes: true,
        },
        Scanned::Visit { amount_msat: None },
        Scanned::Bitcoin {
            address: "bcrt1q...".into(),
            amount: Some(1_000),
        },
        Scanned::Payment,
        Scanned::Invoice {
            amount_msat: 1_000,
            description: None,
        },
        Scanned::Lnurl {
            payee: "someone@example.com".into(),
        },
    ];
    let failures = [
        failure(LicashError::Insufficient {
            needed_msat: 2_000,
            available_msat: 1_000,
        }),
        failure(LicashError::UnknownHub {
            url: "https://hub.example".into(),
        }),
        failure(LicashError::NeedsTor),
    ];
    let mut fixtures = String::from(
        "// Written by licash-desktop's tests (apps/desktop/host/tests/view.rs):\n\
         // what the host answers, typed as the view reads it. Not by hand.\n\n\
         import type {\n  Activity,\n  Balance,\n  Code,\n  Failure,\n  FoundHub,\n  HostState,\n  \
         InvoiceQuote,\n  LightningInvoice,\n  LnurlPay,\n  Paid,\n  PayoutQuote,\n  PayQuote,\n  \
         Scanned,\n} from \"../src/types\";\n\n",
    );
    fixtures += &constant("state", "HostState", &state);
    fixtures += &constant("history", "Activity[]", [activity()]);
    fixtures += &constant(
        "balance",
        "Balance",
        Balance {
            notes_msat: 1_000_000,
            notes_pending_msat: 0,
            onchain: 50_000,
            moving: 0,
            kept: 0,
            opening: 0,
            covered_msat: 0,
            reserved: 0,
            fees: 0,
        },
    );
    fixtures += &constant(
        "found",
        "FoundHub[]",
        [FoundHub {
            name: Some("Hub".into()),
            hub: hub(),
        }],
    );
    fixtures += &constant(
        "code",
        "Code",
        Code {
            text: "licash1...".into(),
            qr: "LICASH1...".into(),
            address: None,
            silent: Some("sprt1...".into()),
        },
    );
    fixtures += &constant("scanned", "Scanned[]", scanned);
    fixtures += &constant(
        "payQuote",
        "PayQuote",
        PayQuote {
            hub: "https://hub.example".into(),
            amount_msat: 10_000,
            fee_msat: 1_000,
            swap_from: None,
            swapped_msat: 0,
            swap_fee_msat: 0,
            trusted: true,
        },
    );
    fixtures += &constant(
        "paid",
        "Paid",
        Paid {
            id: "p1".into(),
            amount_msat: 10_000,
            hub: "https://hub.example".into(),
            kept: true,
            delivered: false,
            handover: None,
            undelivered: None,
        },
    );
    fixtures += &constant(
        "invoiceQuote",
        "InvoiceQuote",
        InvoiceQuote {
            hub: "https://hub.example".into(),
            amount_msat: 10_000,
            fee_msat: 2_000,
            description: Some("coffee".into()),
            provider: ViaProvider {
                url: "https://swaps.example".into(),
                name: None,
                fee_msat: 1_000,
                lock_fee_msat: 1_000,
                refund_blocks: 144,
            },
        },
    );
    fixtures += &constant(
        "invoice",
        "LightningInvoice",
        LightningInvoice {
            hash: "00".repeat(32),
            hub: "https://hub.example".into(),
            amount_msat: 10_000,
            request: Some("lnbcrt...".into()),
            asks_msat: Some(10_100),
            state: Stage::Done,
            reason: None,
        },
    );
    fixtures += &constant(
        "lnurl",
        "LnurlPay",
        LnurlPay {
            payee: "someone@example.com".into(),
            min_msat: 1_000,
            max_msat: 1_000_000,
            description: None,
            callback: "https://example.com/callback".into(),
            metadata: "[]".into(),
        },
    );
    fixtures += &constant("payout", "PayoutQuote", payout());
    fixtures += &constant("failures", "Failure[]", failures);

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/test/fixtures.ts");
    if std::env::var_os("LICASH_BLESS").is_some() {
        std::fs::write(path, &fixtures).unwrap();
    }
    let written = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        written == fixtures,
        "{path} is not what the host answers: write it again with LICASH_BLESS=1"
    );
}
