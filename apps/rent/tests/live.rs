//! One machine rented, reached and released on a real market: costs a few
//! cents. Run by hand, with the market's API key in a file:
//!
//! ```sh
//! LICASH_RENT_CLORE_KEY_FILE=/path/to/key cargo test -p licash-rent --test live -- --ignored --nocapture
//! LICASH_RENT_VAST_KEY_FILE=/path/to/key cargo test -p licash-rent --test live -- --ignored --nocapture
//! ```
//!
//! It runs a generic SSH server (the prover's image needs a GPU's
//! drivers and is tested by `apps/hub/prover-worker/test-image.sh`), and
//! checks only that its port answers as SSH, then that the machine is
//! released and listed no more.

use std::time::Duration;

use licash_rent::{Clore, Fleet, Market, Need, Policy, Vast};

/// The most a machine may cost, USD an hour.
const USD_HOUR: f64 = 0.3;

fn key(var: &str) -> Option<String> {
    let path = std::env::var(var).ok()?;
    let key = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    Some(key.trim().to_string())
}

fn policy() -> Policy {
    let need = Need {
        gpus: vec![],
        gpu_ram_gb: 8.0,
        ram_gb: 8.0,
        cpus: 4,
        disk_gb: 10,
        usd_hour: USD_HOUR,
    };
    let mut p = Policy::new(need, "ghcr.io/linuxserver/openssh-server:latest".into(), 1);
    p.port = 2222;
    p.lease_hours = 1;
    p.up_within = Duration::from_secs(10 * 60);
    p
}

/// `market` and `check` are clients of the same market and account.
async fn rent_reach_release(market: Box<dyn Market>, check: Box<dyn Market>) {
    let name = market.name().to_string();
    let dir = tempfile::tempdir().unwrap();
    let f = Fleet::open(dir.path(), vec![market], policy()).unwrap();
    let env = [
        ("USER_NAME".to_string(), "prover".to_string()),
        ("PASSWORD_ACCESS".to_string(), "false".to_string()),
    ];
    let m = f.rent(&env).await.unwrap();
    eprintln!("{name}: rented {m:?}");
    let up = f.wait_up(&m).await;
    eprintln!("{name}: up: {up:?}");
    // Released whatever happened; a release that failed is tried again
    // by reconcile, until its market lists it no more.
    if let Err(e) = f.release(&m.tag, "live test over").await {
        eprintln!("{name}: release: {e}");
    }
    let mut listed = true;
    for _ in 0..30 {
        listed = check.rentals().await.unwrap().iter().any(|r| r.id == m.id);
        if !listed {
            break;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        f.reconcile().await.unwrap();
    }
    assert!(!listed, "{name}: {} still listed, release it by hand", m.id);
    let (host, port) = up.unwrap();
    eprintln!("{name}: SSH answered at {host}:{port}, released");
}

#[tokio::test]
#[ignore = "rents a machine on clore.ai: LICASH_RENT_CLORE_KEY_FILE"]
async fn clore() {
    let Some(key) = key("LICASH_RENT_CLORE_KEY_FILE") else {
        eprintln!("no LICASH_RENT_CLORE_KEY_FILE");
        return;
    };
    rent_reach_release(Box::new(Clore::new(key.clone())), Box::new(Clore::new(key))).await;
}

#[tokio::test]
#[ignore = "rents a machine on vast.ai: LICASH_RENT_VAST_KEY_FILE"]
async fn vast() {
    let Some(key) = key("LICASH_RENT_VAST_KEY_FILE") else {
        eprintln!("no LICASH_RENT_VAST_KEY_FILE");
        return;
    };
    rent_reach_release(Box::new(Vast::new(key.clone())), Box::new(Vast::new(key))).await;
}
