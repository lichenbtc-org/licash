//! Recovery words and restoring from them: `init --restore` makes a wallet
//! of the words' seed and brings back what the hubs keep of it, and
//! `backup hub restore` asks again (for a hub unreachable the first time).

use std::{
    io::{IsTerminal, Write},
    path::Path,
};

use anyhow::{bail, Context};
use bip39::{Language, Mnemonic};
use licash::spend::ChainProfile;
use licash_contracts::holder::backup::{import_restored, Brought};
use licash_nostr::{Role, Route};
use licash_transport::Http;
use licash_wallet::{Restored, Wallet};
use serde_json::{json, Value};

use crate::{backup::now, discovery_relays, encode, recommended_hubs_env, say, show};

/// The most bytes of recovery words read: 24 words are under 300.
const WORDS_MOST: u64 = 4096;

/// The most announced hubs asked.
const ANNOUNCED_MOST: usize = 64;

/// The recovery words of a seed: 24 words, as the phone shows them.
pub fn words_of(seed: &[u8; 32]) -> anyhow::Result<String> {
    Ok(Mnemonic::from_entropy_in(Language::English, seed)?.to_string())
}

/// The seed of recovery `words`, as the phone derives it: the 256 bits of
/// entropy the 24 words encode.
pub fn seed_of(words: &str) -> anyhow::Result<[u8; 32]> {
    let normalized = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let parsed = Mnemonic::parse_in_normalized(Language::English, &normalized)
        .context("not recovery words")?;
    parsed
        .to_entropy()
        .try_into()
        .map_err(|_| anyhow::anyhow!("a Licash phrase has 24 words"))
}

/// The words, from stdin: one line typed on a terminal, which is asked on
/// stderr and not shown, else all that is piped in. Never an argument,
/// which would stay in the shell's history.
fn read_words() -> anyhow::Result<String> {
    let stdin = std::io::stdin();
    if !(stdin.is_terminal() && std::io::stderr().is_terminal()) {
        return Ok(crate::read_limited(stdin, WORDS_MOST)?);
    }
    eprint!("Recovery words (24): ");
    std::io::stderr().flush()?;
    let hidden = Hidden::new();
    let mut line = String::new();
    let read = stdin.read_line(&mut line);
    drop(hidden);
    eprintln!();
    read?;
    Ok(line)
}

/// Terminal echo off while it lives.
#[cfg(unix)]
struct Hidden(libc::termios);

#[cfg(unix)]
impl Hidden {
    fn new() -> Option<Self> {
        // SAFETY: tcgetattr and tcsetattr read and write a termios of ours
        // on stdin's file descriptor, which stays open.
        unsafe {
            let mut now: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut now) != 0 {
                return None;
            }
            let before = now;
            now.c_lflag &= !libc::ECHO;
            (libc::tcsetattr(0, libc::TCSANOW, &now) == 0).then_some(Self(before))
        }
    }
}

#[cfg(unix)]
impl Drop for Hidden {
    fn drop(&mut self) {
        // SAFETY: as in `new`.
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}

#[cfg(not(unix))]
struct Hidden;

#[cfg(not(unix))]
impl Hidden {
    fn new() -> Option<Self> {
        None
    }
}

/// Make a wallet of the seed of words read from stdin, and restore it from
/// the hubs asked: `given` or else the recommended ones, those announced on
/// Nostr if `discover`.
pub async fn init(
    path: &Path,
    network: ChainProfile,
    transport: Http,
    (route, given, discover): (Route, Vec<String>, bool),
    json: bool,
) -> anyhow::Result<()> {
    let words = read_words()?;
    let seed = seed_of(&words)?;
    drop(words);
    if given.is_empty() && !discover && recommended_hubs_env(network)?.is_empty() {
        bail!(
            "no hub to ask for backups: name one with --hub URL, or look on Nostr with --discover"
        );
    }
    crate::private_parent(path)?;
    let wallet = Wallet::create(path, &seed, network, transport)?;
    let urls = sources(&given, discover, &wallet, &route).await?;
    let restored = wallet.restore_from_hubs(&urls, now()).await?;
    let brought = import_restored(&wallet, &restored.records);
    let (told, said) = told(&restored, &brought);
    let address = encode(&wallet.address());
    show(
        json,
        json!({
            "wallet": path, "address": address, "network": network.name(), "restored": told,
        }),
        format!(
            "created {} for {network}\naddress {address}\n{said}",
            path.display()
        ),
    );
    Ok(())
}

/// The URLs of hubs to ask for backups: `given`, else the recommended hubs;
/// the wallet's own; and those announced on Nostr if `discover` (the first
/// URL of each, as restoring asks each hub itself whether it keeps backups
/// and proves who it is).
pub async fn sources(
    given: &[String],
    discover: bool,
    wallet: &Wallet<Http>,
    route: &Route,
) -> anyhow::Result<Vec<String>> {
    let network = wallet.network();
    let mut urls: Vec<String> = given.to_vec();
    if urls.is_empty() {
        let recommended = recommended_hubs_env(network)?;
        urls.extend(recommended.into_iter().map(|hub| hub.url));
    }
    urls.extend(wallet.hubs()?.into_iter().map(|(url, _)| url));
    if discover {
        let relays = discovery_relays(Vec::new(), Some(wallet), network, route)?;
        let found = licash_nostr::discover(&relays, route, Role::Hub, network.name()).await?;
        let onions = !matches!(route, Route::Direct);
        urls.extend(
            found
                .iter()
                .filter_map(|service| service.announcement.urls.first())
                .filter(|url| onions || !crate::is_onion(url))
                .take(ANNOUNCED_MOST)
                .cloned(),
        );
    }
    let mut seen = Vec::new();
    urls.retain(|url| {
        let same = url.trim().trim_end_matches('/').to_owned();
        let new = !seen.contains(&same);
        seen.push(same);
        new
    });
    if urls.is_empty() {
        bail!("no hub to ask for backups: name one with --hub URL");
    }
    Ok(urls)
}

/// What a restore found and did, with the contracts `brought` back, as JSON
/// and as text.
pub fn told(restored: &Restored, brought: &Brought) -> (Value, String) {
    let value = json!({
        "made_at": restored.made_at, "from": restored.from, "hubs": restored.hubs,
        "notes": restored.notes, "balance": say::json_sat(restored.balance),
        "unreachable": restored.unreachable, "problems": restored.problems,
        "contracts": brought.contracts, "recoveries": brought.recoveries,
        "contract_problems": brought.problems,
    });
    let mut lines = Vec::new();
    match (restored.made_at, &restored.from) {
        (Some(at), Some(from)) => {
            lines.push(format!(
                "restored from the backup of {} at {from}",
                say::when(i64::try_from(at).unwrap_or(i64::MAX))
            ));
            lines.push(format!(
                "{} hubs, {} notes taken, balance {}",
                restored.hubs,
                restored.notes,
                say::sat(restored.balance)
            ));
        }
        _ => lines.push("no hub asked keeps a backup of this wallet: nothing restored".into()),
    }
    if !restored.unreachable.is_empty() {
        lines.push(format!(
            "not reached: {} (`licash-wallet backup hub restore` asks again)",
            restored.unreachable.join(" ")
        ));
    }
    if brought.contracts > 0 {
        lines.push(format!(
            "{} {} brought back{}",
            brought.contracts,
            if brought.contracts == 1 {
                "contract"
            } else {
                "contracts"
            },
            if brought.contracts > brought.recoveries {
                ", held until you confirm this is the only copy in use (`--confirm-unused`)"
            } else {
                ""
            }
        ));
    }
    lines.extend(restored.problems.iter().map(|p| format!("problem: {p}")));
    lines.extend(brought.problems.iter().map(|p| format!("problem: {p}")));
    (value, lines.join("\n"))
}

#[cfg(test)]
mod vectors;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_seed_are_each_the_others_and_never_a_short_phrase() {
        let seed = [7; 32];
        let words = words_of(&seed).unwrap();
        assert_eq!(words.split(' ').count(), 24);
        assert_eq!(seed_of(&words).unwrap(), seed);
        assert_eq!(
            seed_of(&format!("  {}\n", words.replace(' ', "  "))).unwrap(),
            seed
        );
        let short = Mnemonic::from_entropy_in(Language::English, &[7; 16]).unwrap();
        assert!(seed_of(&short.to_string()).is_err());
        assert!(seed_of("not words at all").is_err());
    }

    #[test]
    fn contracts_brought_back_are_told_held_unless_all_have_their_recovery() {
        let restored = Restored::default();
        let brought = Brought {
            contracts: 2,
            recoveries: 1,
            problems: vec!["contract record 01020304: its body".into()],
        };
        let (value, said) = told(&restored, &brought);
        assert_eq!(value["contracts"], 2);
        assert_eq!(value["recoveries"], 1);
        assert_eq!(
            value["contract_problems"],
            serde_json::json!(["contract record 01020304: its body"])
        );
        assert!(
            said.contains("2 contracts brought back, held until you confirm"),
            "{said}"
        );
        assert!(
            said.contains("problem: contract record 01020304: its body"),
            "{said}"
        );
        let all = Brought {
            contracts: 1,
            recoveries: 1,
            problems: Vec::new(),
        };
        let (_, said) = told(&restored, &all);
        assert!(said.contains("1 contract brought back"), "{said}");
        assert!(!said.contains("held"), "{said}");
    }
}
