//! A Groth16 setup of her own (docs/sp1.md, "A setup of her own"): made
//! with `licash-setup make`, uploaded to a hub, signed for with a coin of
//! the wallet's, then named at `contract open --setup`.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context as _};
use clap::Subcommand;
use licash_contracts::setup::{
    upload_digest, Part, Status, COIN_HEADER, SETUP, SETUP_PART, SIG_HEADER,
};
use licash_transport::Http;
use licash_wallet::Wallet;
use lichen_babe::sp1::Key;
use serde_json::json;

use crate::show;

#[derive(Subcommand)]
pub enum SetupCommand {
    /// Upload the setup at DIR (`licash-setup make`'s output) to HUB, a
    /// hub that opens contracts under a setup of hers (its info's
    /// `own_setup_fee`), signed for with COIN, a confirmed coin of the
    /// wallet's worth that fee at least: not spent, but the hub takes one
    /// setup per coin, ever. Gigabytes: the parts the hub holds already
    /// are not sent again. The hub then checks it (hours) and tests it:
    /// `contract setup status` says how far it got.
    Upload {
        hub: String,
        dir: PathBuf,
        /// The coin that signs for it, as TXID:VOUT.
        #[arg(long)]
        coin: bitcoin::OutPoint,
    },
    /// How far the setup at DIR got at HUB: absent, uploading, queued,
    /// verifying, testing, ready (contracts open under it) or failed.
    Status { hub: String, dir: PathBuf },
}

/// The key of the setup at `dir` (its `groth16_vk.bin`).
pub fn key_of(dir: &Path) -> anyhow::Result<Arc<Key>> {
    let path = dir.join("groth16_vk.bin");
    let bytes = std::fs::read(&path).with_context(|| format!("{}: not read", path.display()))?;
    let key = Key::from_gnark(&bytes).with_context(|| format!("{}", path.display()))?;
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

fn said(status: &Status) -> String {
    match status {
        Status::Absent => "absent: upload it".into(),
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
        SetupCommand::Upload { hub, dir, coin } => {
            let digest = key_of(&dir)?.digest();
            let signature =
                wallet.sign_with_coin(&coin, upload_digest(&digest, &coin.txid, coin.vout))?;
            let mut now = status(&hub, &digest, proxy).await?;
            for part in Part::ALL {
                let held = match &now {
                    Status::Absent => false,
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
                    .header(COIN_HEADER, coin.to_string())
                    .header(SIG_HEADER, hex::encode(signature))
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
