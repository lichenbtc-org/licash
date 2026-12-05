//! A one-shot inbox check that can outlive the foreground command.

use std::{
    env,
    fs::{File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{bail, Context};
use licash_wallet::{Msat, Wallet};

use crate::{collection_warnings, route, say, transport_at, Cli};

const WARNING_BYTES: u64 = 4096;

pub struct Collection {
    wallet: PathBuf,
    tor: bool,
    proxy: Option<String>,
    renew_ppm: u32,
    collect_min: Msat,
}

impl Collection {
    pub fn new(wallet: PathBuf, cli: &Cli) -> Self {
        Self {
            wallet,
            tor: cli.tor,
            proxy: cli.proxy.clone(),
            renew_ppm: cli.renew_ppm,
            collect_min: cli.collect_min,
        }
    }

    /// The worker has its own process and never inherits a pipe from the caller.
    pub fn start(self) {
        if let Err(e) = self.spawn() {
            warn(&format!("could not start background collection ({e:#})"));
        }
    }

    fn spawn(self) -> anyhow::Result<()> {
        if self.lock(true)?.is_none() {
            return Ok(());
        }
        let mut child = Command::new(env::current_exe()?);
        child
            .arg("--wallet")
            .arg(&self.wallet)
            .arg("collect-background")
            .env("LICASH_WALLET_TOR", if self.tor { "true" } else { "false" })
            .env_remove("LICASH_WALLET_PROXY")
            .env("LICASH_WALLET_RENEW_PPM", self.renew_ppm.to_string())
            .env(
                "LICASH_WALLET_COLLECT_MIN",
                self.collect_min.to_string().trim_end_matches(" sat"),
            )
            .env_remove("LICASH_WALLET_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(proxy) = &self.proxy {
            child.env("LICASH_WALLET_PROXY", proxy);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            child.process_group(0);
        }
        child.spawn()?;
        Ok(())
    }

    pub fn report(&self) {
        if let Err(e) = self.report_saved() {
            warn(&format!(
                "could not read background collection warnings ({e:#})"
            ));
        }
    }

    fn report_saved(&self) -> anyhow::Result<()> {
        if let Some(mut file) = self.lock(false)? {
            let mut text = Vec::new();
            (&mut file).take(WARNING_BYTES).read_to_end(&mut text)?;
            if !text.is_empty() {
                let text = String::from_utf8_lossy(&text);
                for line in reportable(&text, &self.route()) {
                    warn(&line);
                }
                file.set_len(0)?;
            }
        }
        Ok(())
    }

    /// How this invocation reaches hubs, as saved warnings tell theirs.
    fn route(&self) -> String {
        route_name(self.tor, self.proxy.as_deref())
    }

    /// Explicit collection waits for any pass that already has the wallet.
    /// Watch releases this guard between passes.
    pub async fn wait_for_turn(&self) -> Option<File> {
        let mut waiting = false;
        loop {
            match self.lock(true) {
                Ok(Some(file)) => return Some(file),
                Ok(None) => {
                    if !waiting {
                        eprintln!("Waiting for another collection pass to finish…");
                        waiting = true;
                    }
                }
                Err(e) => {
                    warn(&format!("could not coordinate collection ({e:#})"));
                    return None;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn work(&self) -> anyhow::Result<()> {
        let Some(mut file) = self.lock(true)? else {
            return Ok(());
        };
        let mut warnings = String::new();
        let collect = async {
            let (http, tor) = transport_at(&self.wallet, self.tor, self.proxy.as_deref())?;
            let wallet = Wallet::open(&self.wallet, http)?;
            wallet.set_renew_limit(self.renew_ppm);
            wallet.set_collect_minimum(self.collect_min);
            if !wallet.hubs()?.is_empty() {
                let route = route(tor, self.proxy.as_deref())?;
                let collected = licash_nostr::wallet::collect(&wallet, &route).await?;
                collection_warnings(&collected, |warning| {
                    if warnings.len() < WARNING_BYTES as usize {
                        warnings.push_str(&warning.replace(['\r', '\n', '\t'], " "));
                        warnings.push('\n');
                    }
                });
                if !collected.received.is_empty() {
                    wallet.unlink().await.context("unlink collected notes")?;
                }
            }
            anyhow::Ok(())
        };
        let result = tokio::time::timeout(Duration::from_secs(120), collect).await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => warnings.push_str(&format!("background collection failed ({e:#})\n")),
            Err(_) => warnings.push_str("background collection timed out\n"),
        }
        if !warnings.is_empty() {
            // Keep a previous failure through successful runs, and replace it
            // with the latest failure if it has not been reported yet.
            file.set_len(0)?;
            let saved = format!("{ROUTE_MARK}{}\n{warnings}", self.route());
            let end = saved.floor_char_boundary(WARNING_BYTES as usize);
            file.write_all(&saved.as_bytes()[..end])?;
        }
        Ok(())
    }

    fn lock(&self, create: bool) -> anyhow::Result<Option<File>> {
        let path = status_path(&self.wallet)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(create);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = match options.open(path) {
            Ok(file) => file,
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        if !meta.is_file() {
            bail!("background collection status is not a regular file");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid reads the process identity and takes no arguments.
            if meta.uid() != unsafe { libc::geteuid() }
                || meta.nlink() != 1
                || meta.mode() & 0o077 != 0
            {
                bail!("background collection status must be private to the wallet owner");
            }
        }
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

/// Starts the first line of a saved warning file: the route of the pass that
/// wrote it. Files of earlier versions have none, their first line a warning.
const ROUTE_MARK: &str = "#route ";

/// Prefixes a warning saved without a route, which may come from any.
const EARLIER: &str = "from an earlier check: ";

/// The route a pass reaches hubs by: `tor` (which `--tor` prefers over
/// `--proxy`, as `transport_at` does), the proxy by its URL without
/// credentials, or `direct`.
fn route_name(tor: bool, proxy: Option<&str>) -> String {
    match (tor, proxy) {
        (true, _) => "tor".to_owned(),
        (false, Some(proxy)) => format!("proxy {}", without_credentials(proxy)),
        (false, None) => "direct".to_owned(),
    }
}

/// `url` but for the `user:password@` of its authority, if any.
fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.trim().to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{}://{host}{path}", scheme.to_ascii_lowercase())
        .trim_end_matches('/')
        .to_owned()
}

/// The warnings a file's `text` has to tell a pass over `route`: those of a
/// pass over the same route, as they are; none of another's, which this
/// one does not know to hold, and the next of theirs looks again; those
/// of a file without a route, of an earlier version, so said.
fn reportable(text: &str, route: &str) -> Vec<String> {
    let Some(rest) = text.strip_prefix(ROUTE_MARK) else {
        return text
            .lines()
            .map(|line| format!("{EARLIER}{line}"))
            .collect();
    };
    let (saved, warnings) = rest.split_once('\n').unwrap_or((rest, ""));
    match saved == route {
        true => warnings.lines().map(str::to_owned).collect(),
        false => Vec::new(),
    }
}

fn status_path(wallet: &Path) -> anyhow::Result<PathBuf> {
    let mut path = wallet
        .canonicalize()
        .context("locate the wallet")?
        .into_os_string();
    path.push(".collect");
    Ok(path.into())
}

fn warn(message: &str) {
    eprintln!("warning: {}", say::terminal(message));
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONION_WARNING: &str = "the payments kept at http://example.onion not looked through (hub unavailable): looked through again next time";

    #[test]
    fn a_route_is_tor_a_proxy_without_credentials_or_direct() {
        assert_eq!(route_name(false, None), "direct");
        assert_eq!(route_name(true, None), "tor");
        // As `transport_at` does, Tor before a proxy.
        assert_eq!(route_name(true, Some("socks5h://127.0.0.1:9050")), "tor");
        for (proxy, named) in [
            ("socks5h://127.0.0.1:9050", "proxy socks5h://127.0.0.1:9050"),
            (
                "SOCKS5H://user:pw@127.0.0.1:9050/",
                "proxy socks5h://127.0.0.1:9050",
            ),
            ("socks5h://u@h:1", "proxy socks5h://h:1"),
            ("http://u:p@w@h:3128/x?y", "proxy http://h:3128/x?y"),
        ] {
            let route = route_name(false, Some(proxy));
            assert_eq!(route, named, "{proxy}");
            assert!(!route.contains("pw") && !route.contains("u:p"), "{route}");
        }
    }

    /// What a pass of each route saves, and what each route then reports.
    fn saved(route: &str) -> String {
        format!("{ROUTE_MARK}{route}\n{ONION_WARNING}\nsecond\n")
    }

    #[test]
    fn a_saved_warning_is_reported_by_the_route_that_saved_it_only() {
        let text = saved("direct");
        assert_eq!(reportable(&text, "direct"), [ONION_WARNING, "second"]);
        for other in ["tor", "proxy socks5h://127.0.0.1:9050"] {
            assert!(reportable(&text, other).is_empty(), "{other}");
        }
        let text = saved("proxy socks5h://127.0.0.1:9050");
        assert_eq!(reportable(&text, "proxy socks5h://127.0.0.1:9050").len(), 2);
        assert!(reportable(&text, "proxy socks5h://127.0.0.1:9051").is_empty());
        assert!(reportable(&text, "direct").is_empty());
    }

    /// A file of the previous version has no route: its warnings are told
    /// on any, as from an earlier check, never failing.
    #[test]
    fn a_saved_warning_of_no_route_is_reported_as_from_an_earlier_check() {
        let old = format!("{ONION_WARNING}\nsecond\n");
        for route in ["direct", "tor", "proxy socks5h://127.0.0.1:9050"] {
            assert_eq!(
                reportable(&old, route),
                [
                    format!("from an earlier check: {ONION_WARNING}"),
                    "from an earlier check: second".to_owned()
                ],
                "{route}"
            );
        }
    }

    /// Whatever else a file holds, as garbage, a cut-off route line or
    /// bytes that are not text, is told or dropped, never a failure.
    #[test]
    fn a_corrupt_saved_file_is_told_or_dropped_never_failing() {
        assert!(reportable("", "direct").is_empty());
        assert!(reportable(&saved("direct")[..ROUTE_MARK.len()], "direct").is_empty());
        assert!(reportable("#route dir", "direct").is_empty());
        assert!(reportable("#route direct", "direct").is_empty());
        assert_eq!(
            reportable("\u{fffd}\u{fffd}garbage", "direct"),
            ["from an earlier check: \u{fffd}\u{fffd}garbage"]
        );
    }
}
