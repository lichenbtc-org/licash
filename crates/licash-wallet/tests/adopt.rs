//! A wallet choosing its bridge ([`Wallet::adopt_bridge`]) among candidates
//! answered by stubs: which it keeps, finds again or picks, and what it
//! asks to know.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use licash::spend::ChainProfile;
use licash_api::{
    bridge::{self, Account, Info},
    Code, Fee, Problem,
};
use licash_wallet::{BridgeCandidate, Error, Msat, Response, Transport, Wallet};

/// A bridge stub: what it says of itself, and whether the wallet has an
/// account there.
struct Stub {
    info: Info,
    account: bool,
    down: bool,
    /// Whether it refuses a registration.
    full: bool,
}

#[derive(Clone, Default)]
struct Bridges {
    by_host: Arc<Mutex<HashMap<String, Stub>>>,
    /// Every path asked, by host, in order.
    asked: Arc<Mutex<Vec<(String, String)>>>,
}

impl Bridges {
    fn put(&self, host: &str, stub: Stub) {
        self.by_host.lock().unwrap().insert(host.to_owned(), stub);
    }

    fn asked(&self) -> Vec<(String, String)> {
        self.asked.lock().unwrap().clone()
    }

    fn has_account(&self, host: &str) -> bool {
        self.by_host.lock().unwrap()[host].account
    }
}

fn json(status: u16, body: &impl serde::Serialize) -> Response {
    Response {
        status,
        body: serde_json::to_vec(body).unwrap(),
    }
}

impl Transport for Bridges {
    fn request(
        &self,
        url: &str,
        _body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let rest = url.strip_prefix("https://").unwrap().to_owned();
        let (host, path) = rest.split_once('/').unwrap();
        let (host, path) = (host.to_owned(), format!("/{path}"));
        self.asked
            .lock()
            .unwrap()
            .push((host.clone(), path.clone()));
        let mut all = self.by_host.lock().unwrap();
        let stub = all.get_mut(&host).unwrap();
        let answer = if stub.down {
            Err("down".to_owned())
        } else if path == bridge::INFO {
            Ok(json(200, &stub.info))
        } else if path == bridge::REGISTER && stub.full {
            Ok(json(409, &Problem::new(Code::Declined, "full")))
        } else if path == bridge::REGISTER || (path == bridge::ACCOUNT && stub.account) {
            stub.account = true;
            Ok(json(200, &account()))
        } else if path == bridge::ACCOUNT {
            let none = Problem::new(Code::Declined, "unauthorized: no account of this key");
            Ok(json(409, &none))
        } else {
            panic!("asked {path}")
        };
        async move { answer }
    }
}

fn account() -> Account {
    Account {
        balance: 0,
        reserved: 0,
        connections: Vec::new(),
        activity: Vec::new(),
        lightning_address: None,
        zap_key: None,
        withdrawable: None,
        dust: None,
    }
}

fn stub(n: u8, fee_sat: u64) -> Stub {
    Stub {
        info: Info {
            name: None,
            network: "regtest".into(),
            hub: "https://hub.test".into(),
            nostr: hex::encode([n; 32]),
            relays: Vec::new(),
            open: true,
            max_balance: None,
            max_payment: None,
            receive_fee: Fee {
                base: Msat::sats(fee_sat),
                ppm: 0,
            },
            lightning_address: None,
        },
        account: false,
        down: false,
        full: false,
    }
}

fn candidate(host: &str, at_trusted_hub: bool) -> BridgeCandidate {
    BridgeCandidate {
        url: format!("https://{host}"),
        at_trusted_hub,
    }
}

fn wallet(bridges: &Bridges) -> (tempfile::TempDir, Wallet<Bridges>) {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[1; 32],
        ChainProfile::Core30DefaultRegtest,
        bridges.clone(),
    )
    .unwrap();
    (dir, wallet)
}

fn host(url: &str) -> &str {
    url.strip_prefix("https://").unwrap()
}

#[tokio::test]
async fn a_wallet_finds_its_account_again_before_the_cheapest_bridge() {
    let bridges = Bridges::default();
    bridges.put("a.test", stub(1, 1));
    bridges.put(
        "b.test",
        Stub {
            account: true,
            ..stub(2, 50)
        },
    );
    let (_dir, wallet) = wallet(&bridges);
    let both = [candidate("a.test", true), candidate("b.test", false)];
    let (added, account) = wallet.adopt_bridge(&both).await.unwrap();
    assert_eq!(host(&added.url), "b.test");
    assert!(account.is_some());
    assert!(!bridges.has_account("a.test"), "nothing made at A");
    assert!(!bridges
        .asked()
        .contains(&("a.test".to_owned(), bridge::REGISTER.to_owned())));
}

#[tokio::test]
async fn without_an_account_a_trusted_hub_then_the_lower_fee_decides() {
    let market = || {
        let bridges = Bridges::default();
        bridges.put("cheap.test", stub(1, 1));
        bridges.put("dear.test", stub(2, 9));
        bridges.put("trusted.test", stub(3, 20));
        bridges
    };
    let (bridges, all) = (
        market(),
        [
            candidate("cheap.test", false),
            candidate("dear.test", false),
            candidate("trusted.test", true),
        ],
    );
    let (_dir, wallet) = wallet(&bridges);
    let (added, _) = wallet.adopt_bridge(&all).await.unwrap();
    assert_eq!(host(&added.url), "trusted.test");

    let (_dir, wallet) = self::wallet(&market());
    let (added, _) = wallet.adopt_bridge(&all[..2]).await.unwrap();
    assert_eq!(host(&added.url), "cheap.test");
}

#[tokio::test]
async fn equal_bridges_are_told_apart_at_random() {
    let both = [candidate("a.test", false), candidate("b.test", false)];
    let mut chosen = std::collections::HashSet::new();
    for _ in 0..64 {
        let bridges = Bridges::default();
        bridges.put("a.test", stub(1, 1));
        bridges.put("b.test", stub(2, 1));
        let (_dir, wallet) = wallet(&bridges);
        let (added, _) = wallet.adopt_bridge(&both).await.unwrap();
        chosen.insert(added.url);
    }
    assert_eq!(chosen.len(), 2, "{chosen:?}");
}

#[tokio::test]
async fn a_wallet_keeping_a_bridge_asks_nothing() {
    let bridges = Bridges::default();
    bridges.put("a.test", stub(1, 5));
    bridges.put("b.test", stub(2, 1));
    let (_dir, wallet) = wallet(&bridges);
    wallet
        .add_bridge("https://a.test", None, false)
        .await
        .unwrap();
    let before = bridges.asked().len();
    let (kept, account) = wallet
        .adopt_bridge(&[candidate("b.test", true)])
        .await
        .unwrap();
    assert_eq!(host(&kept.url), "a.test");
    assert!(account.is_none());
    assert_eq!(bridges.asked().len(), before, "no request made");
    assert_eq!(wallet.bridges().unwrap().len(), 1);
}

#[tokio::test]
async fn bridges_unfit_or_down_are_passed_over() {
    let bridges = Bridges::default();
    let mut other = stub(1, 1);
    other.info.network = "bitcoin".into();
    bridges.put("other-network.test", other);
    let mut closed = stub(2, 1);
    closed.info.open = false;
    bridges.put("closed.test", closed);
    bridges.put(
        "down.test",
        Stub {
            down: true,
            ..stub(3, 1)
        },
    );
    bridges.put(
        "full.test",
        Stub {
            full: true,
            ..stub(4, 1)
        },
    );
    bridges.put("good.test", stub(5, 40));
    let (_dir, wallet) = wallet(&bridges);
    let all = [
        candidate("other-network.test", true),
        candidate("closed.test", true),
        candidate("down.test", true),
        candidate("full.test", true),
        candidate("good.test", false),
    ];
    let (added, _) = wallet.adopt_bridge(&all).await.unwrap();
    assert_eq!(host(&added.url), "good.test");
    // Plain HTTP across a network is never chosen.
    let plain = BridgeCandidate {
        url: "http://good.test".into(),
        at_trusted_hub: true,
    };
    let (_dir, wallet) = self::wallet(&bridges);
    let refused = wallet.adopt_bridge(&[plain]).await;
    assert!(
        matches!(refused, Err(Error::NoBridge { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn no_qualifying_candidate_is_a_clear_error() {
    let bridges = Bridges::default();
    bridges.put(
        "down.test",
        Stub {
            down: true,
            ..stub(1, 1)
        },
    );
    let (_dir, wallet) = wallet(&bridges);
    for candidates in [vec![], vec![candidate("down.test", true)]] {
        let refused = wallet.adopt_bridge(&candidates).await;
        let Err(Error::NoBridge { network, found }) = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!((network.as_str(), *found), ("regtest", candidates.len()));
        assert!(
            refused.unwrap_err().to_string().contains("no open bridge"),
            "the CLI's words"
        );
    }
    assert!(wallet.bridges().unwrap().is_empty());
}

#[tokio::test]
async fn only_the_first_candidates_are_asked() {
    let bridges = Bridges::default();
    let mut all = Vec::new();
    for n in 0..12 {
        let host = format!("b{n}.test");
        bridges.put(&host, stub(n + 1, 1));
        all.push(candidate(&host, false));
    }
    let (_dir, wallet) = wallet(&bridges);
    wallet.adopt_bridge(&all).await.unwrap();
    let hosts: std::collections::HashSet<_> = bridges.asked().into_iter().map(|(h, _)| h).collect();
    assert!(hosts.len() <= licash_wallet::MOST_CANDIDATES, "{hosts:?}");
}
