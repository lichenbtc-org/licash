//! A Groth16 setup of her own (docs/sp1.md, "A setup of her own"): made
//! with `licash-setup make`, paid for to a hub (the hub's fee for it, a
//! payment of the wallet's notes), uploaded to it, then named at `contract
//! open --setup`.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context as _};
use clap::Subcommand;
use licash::Msat;
use licash_contracts::setup::{Part, Status, SETUP, SETUP_PAID, SETUP_PART};
use licash_transport::Http;
use licash_wallet::{State, Wallet};
use lichen_babe::sp1::Key;
use serde_json::json;

use crate::show;

#[derive(Subcommand)]
pub enum SetupCommand {
    /// Upload the setup at DIR (`licash-setup make`'s output) to HUB, a
    /// hub that opens contracts under a setup of hers (its info's
    /// `own_setup_fee`), after paying it that fee from the wallet's notes
    /// at HUB, besides the hub's fee for the payment: it buys one check of
    /// the setup, which a transcript that does not verify uses up. Gigabytes:
    /// the parts the hub holds already are not sent again. The hub then
    /// checks it (hours) and tests it: `contract setup status` says how far
    /// it got.
    Upload { hub: String, dir: PathBuf },
    /// How far the setup at DIR got at HUB: unpaid, absent (paid for),
    /// uploading, queued, verifying, testing, ready (contracts open under
    /// it) or failed.
    Status { hub: String, dir: PathBuf },
}

/// The key of the setup at `dir` (its `groth16_vk.bin`).
pub fn key_of(dir: &Path) -> anyhow::Result<Arc<Key>> {
    let path = dir.join("groth16_vk.bin");
    let bytes = std::fs::read(&path).with_context(|| format!("{}: not read", path.display()))?;
    let key = Key::from_verified_setup(&bytes).with_context(|| format!("{}", path.display()))?;
    Ok(Arc::new(key))
}

fn url(hub: &str, route: &str, digest: &[u8; 32], part: Option<Part>) -> String {
    let mut path = route.replace("{digest}", &hex::encode(digest));
    if let Some(part) = part {
        path = path.replace("{part}", part.name());
    }
    format!("{}{path}", hub.trim_end_matches('/'))
}

fn client(proxy: Option<&str>, timeout: Duration) -> anyhow::Result<reqwest::Client> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(timeout)
        // The hub is asked at its URL alone: a redirect, as to a private
        // host or plain HTTP, is answered as an error, never followed.
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if let Some(proxy) = proxy {
        client = client.proxy(reqwest::Proxy::all(proxy)?);
    }
    Ok(client.build()?)
}

async fn status(hub: &str, digest: &[u8; 32], proxy: Option<&str>) -> anyhow::Result<Status> {
    let url = url(hub, SETUP, digest, None);
    let answer = client(proxy, Duration::from_secs(90))?
        .get(&url)
        .send()
        .await?;
    let code = answer.status();
    let body = text(answer).await?;
    if !code.is_success() {
        bail!("{hub}: {code}: {body}");
    }
    Ok(serde_json::from_str(&body)?)
}

/// The most a hub's answer about a setup is read of, in bytes: a status,
/// or a refusal's reason, is far shorter.
const MAX_ANSWER: usize = 64 * 1024;

/// The body of `answer` as text, refused past [`MAX_ANSWER`] bytes: at
/// once if it says it is longer, else once as much arrived.
async fn text(mut answer: reqwest::Response) -> anyhow::Result<String> {
    let too_long = || anyhow::anyhow!("an answer of more than {MAX_ANSWER} bytes");
    if answer
        .content_length()
        .is_some_and(|n| n > MAX_ANSWER as u64)
    {
        return Err(too_long());
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(too_long());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// The file at `path` as a body, read on a thread of its own.
fn body(path: &Path) -> anyhow::Result<reqwest::Body> {
    let mut file = std::fs::File::open(path).with_context(|| format!("{}", path.display()))?;
    let (send, receive) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(8);
    std::thread::spawn(move || loop {
        let mut chunk = vec![0; 1 << 20];
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                chunk.truncate(n);
                if send.blocking_send(Ok(chunk)).is_err() {
                    break;
                }
            }
            Err(e) => {
                let _ = send.blocking_send(Err(e));
                break;
            }
        }
    });
    let stream = futures_util::stream::unfold(receive, |mut r| async move {
        r.recv().await.map(|chunk| (chunk, r))
    });
    Ok(reqwest::Body::wrap_stream(stream))
}

/// The spend `release` posted to `hub` as the payment for setup `digest`:
/// its status then, or why the hub refused it (a refusal is its answer, a
/// failure to ask is an error).
async fn post(
    hub: &str,
    digest: &[u8; 32],
    release: &licash_api::Release,
    proxy: Option<&str>,
) -> anyhow::Result<Result<Status, String>> {
    let answer = client(proxy, Duration::from_secs(90))?
        .post(url(hub, SETUP_PAID, digest, None))
        .json(release)
        .send()
        .await?;
    let code = answer.status();
    let body = text(answer).await?;
    match code.is_success() {
        true => Ok(Ok(serde_json::from_str(&body)?)),
        false => Ok(Err(format!("{code}: {body}"))),
    }
}

/// Pay `hub` for the check of setup `digest`, its fee for it from the
/// wallet's notes there. A payment made and not posted before (a stop
/// between) is posted first, not paid again: the hub refuses it if it paid
/// for another setup, or its check is had.
async fn pay(
    wallet: &Wallet<Http>,
    hub: &str,
    digest: &[u8; 32],
    proxy: Option<&str>,
    json: bool,
) -> anyhow::Result<Status> {
    let info = wallet.hub_info(hub).await?;
    let fee = (info.contracts.as_ref()).and_then(|c| c.range.own_setup_fee);
    let fee = fee.with_context(|| format!("{hub} opens no contract under a setup of hers"))?;
    let amount = Msat::sats(fee);
    let at = hub.trim_end_matches('/');
    let last = wallet.sends()?.into_iter().find(|s| {
        s.hub.trim_end_matches('/') == at && s.payee == info.address && s.amount == amount
    });
    if let Some(sent) = last.filter(|s| s.state == State::Done) {
        let release = wallet.payment(&sent.id)?.release;
        if let Ok(status) = post(hub, digest, &release, proxy).await? {
            return Ok(status);
        }
    }
    if !json {
        eprintln!("paying {hub} {} for the check", crate::say::sat(amount));
    }
    let paid = wallet.send(hub, &info.address, amount).await?;
    // Its change, linked to it until then.
    crate::unlink(wallet).await;
    let posted = post(hub, digest, &paid.payment.release, proxy).await;
    match posted.with_context(|| format!("payment {} made, not posted: upload again", paid.id))? {
        Ok(status) => Ok(status),
        Err(why) => bail!("{hub}: payment {} refused ({why})", paid.id),
    }
}

fn said(status: &Status) -> String {
    match status {
        Status::Unpaid => "not paid for: `setup upload` pays the hub, then uploads it".into(),
        Status::Absent => "paid for, not uploaded: upload it".into(),
        Status::Uploading { parts } => {
            let held: Vec<_> = parts.iter().map(|p| p.name()).collect();
            format!(
                "uploading: the hub holds {}",
                match held.is_empty() {
                    true => "none of it".into(),
                    false => held.join(" and "),
                }
            )
        }
        Status::Queued => "queued for its check".into(),
        Status::Verifying => "being checked (hours)".into(),
        Status::Testing => "checked, a test proof being made under it".into(),
        Status::Ready => "ready: contracts open under it (contract open --setup)".into(),
        Status::Failed { reason } => format!("refused: {reason}"),
    }
}

pub async fn run(
    wallet: &Wallet<Http>,
    command: SetupCommand,
    proxy: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    match command {
        SetupCommand::Status { hub, dir } => {
            let digest = key_of(&dir)?.digest();
            let status = status(&hub, &digest, proxy).await?;
            let text = format!("setup {}: {}", hex::encode(digest), said(&status));
            show(
                json,
                json!({ "setup": hex::encode(digest), "status": status }),
                text,
            );
        }
        SetupCommand::Upload { hub, dir } => {
            let digest = key_of(&dir)?.digest();
            let mut now = status(&hub, &digest, proxy).await?;
            if now == Status::Unpaid {
                now = pay(wallet, &hub, &digest, proxy, json).await?;
            }
            for part in Part::ALL {
                let held = match &now {
                    Status::Absent | Status::Unpaid => false,
                    Status::Uploading { parts } => parts.contains(&part),
                    _ => true,
                };
                if held {
                    continue;
                }
                let path = dir.join(part.file());
                let length = std::fs::metadata(&path)
                    .with_context(|| format!("{}", path.display()))?
                    .len();
                if !json {
                    eprintln!("uploading {} ({length} bytes)", part.name());
                }
                let answer = client(proxy, Duration::from_secs(24 * 3600))?
                    .put(url(&hub, SETUP_PART, &digest, Some(part)))
                    .header(reqwest::header::CONTENT_LENGTH, length)
                    .body(body(&path)?)
                    .send()
                    .await?;
                let code = answer.status();
                let text = text(answer).await?;
                if !code.is_success() {
                    bail!("{hub}: {} refused ({code}): {text}", part.name());
                }
                now = serde_json::from_str(&text)?;
            }
            let text = format!("setup {}: {}", hex::encode(digest), said(&now));
            show(
                json,
                json!({ "setup": hex::encode(digest), "status": now }),
                text,
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hub answering every request with `head`, then, if `endless`,
    /// chunks without end.
    async fn answering(head: &'static str, endless: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = stream.read(&mut [0; 4096]).await;
                    stream.write_all(head.as_bytes()).await?;
                    let chunk = [b"4000\r\n".to_vec(), vec![b'1'; 0x4000], b"\r\n".to_vec()];
                    if endless {
                        loop {
                            stream.write_all(&chunk.concat()).await?;
                        }
                    }
                    Ok::<_, std::io::Error>(())
                });
            }
        });
        format!("http://{address}")
    }

    /// A hub redirecting the status, as to a service on the wallet's
    /// network, is refused, not followed; one answering without end is
    /// refused once [`MAX_ANSWER`] arrived.
    #[tokio::test]
    async fn a_hub_redirecting_or_answering_without_end_is_refused() {
        let redirecting = answering(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n",
            false,
        )
        .await;
        let why = format!(
            "{:#}",
            status(&redirecting, &[0; 32], None).await.unwrap_err()
        );
        assert!(why.contains("307"), "{why}");
        let endless = answering(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            true,
        )
        .await;
        let why = format!("{:#}", status(&endless, &[0; 32], None).await.unwrap_err());
        assert!(why.contains("more than 65536 bytes"), "{why}");
    }
}
