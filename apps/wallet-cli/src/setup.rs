//! A Groth16 setup of her own (docs/sp1.md, "A setup of her own"): made
//! with `licash-setup make`, paid for to a hub (the hub's fee for it, the
//! public fee of a spend of the wallet's notes), uploaded to it, then named
//! at `contract open --setup`.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context as _};
use clap::{Subcommand, ValueEnum};
use licash::Msat;
use licash_contracts::setup::{routes, Part, Status, SPEND, SPEND_USED};
use licash_transport::Http;
use licash_wallet::{State, Wallet};
use lichen_babe::sp1::Key;
use lichen_babe::Suite;
use serde_json::json;

use crate::show;

/// The curve a setup is on, as `--suite` names it.
#[derive(Clone, Copy, Default, ValueEnum)]
pub enum Curve {
    #[default]
    #[value(name = "bn254")]
    Bn254,
    #[value(name = "bls12-381")]
    Bls12381,
}

impl From<Curve> for Suite {
    fn from(curve: Curve) -> Self {
        match curve {
            Curve::Bn254 => Suite::Bn254,
            Curve::Bls12381 => Suite::Bls12_381,
        }
    }
}

#[derive(Subcommand)]
pub enum SetupCommand {
    /// Upload the setup at DIR (`licash-setup make`'s output) to HUB, a
    /// hub that opens contracts under a setup of hers (its info's
    /// `own_setup_fee`), after paying it that fee from the wallet's notes
    /// at HUB, as the public fee of a spend of them to the wallet itself,
    /// besides the hub's fee for the spend: it buys one check of the setup,
    /// which a transcript that does not verify uses up. Gigabytes:
    /// the parts the hub holds already are not sent again. The hub then
    /// checks it (hours) and tests it: `contract setup status` says how far
    /// it got.
    Upload {
        hub: String,
        dir: PathBuf,
        /// The curve of the setup: bls12-381 for `licash-setup-bls12-381
        /// make`'s output, to a hub that says it takes them. No contract
        /// opens under one yet: the fee buys its check alone.
        #[arg(long, value_enum, default_value_t)]
        suite: Curve,
    },
    /// How far the setup at DIR got at HUB: unpaid, absent (paid for),
    /// uploading, queued, verifying, testing, ready (contracts open under
    /// it) or failed.
    Status {
        hub: String,
        dir: PathBuf,
        /// The curve of the setup.
        #[arg(long, value_enum, default_value_t)]
        suite: Curve,
    },
}

/// The key of the setup at `dir` (its `groth16_vk.bin`), read on `suite`.
pub fn key_of(dir: &Path, suite: Suite) -> anyhow::Result<Arc<Key>> {
    let path = dir.join("groth16_vk.bin");
    let bytes = std::fs::read(&path).with_context(|| format!("{}: not read", path.display()))?;
    let key = licash_contracts::setup::key(suite, &bytes).with_context(|| match suite {
        Suite::Bn254 => format!("{}", path.display()),
        Suite::Bls12_381 => format!("{}: no verifying key on BLS12-381", path.display()),
    })?;
    Ok(Arc::new(key))
}

/// Refused if `part`'s file in `dir` is of a size no such part on `suite`
/// can be ([`Part::can_be`]). A hub takes any size in [`Part::sizes`], and
/// a transcript it checks and refuses uses up its payment: of Phase 2 the
/// curves' sizes overlap, and a file cut short is within them. A file not
/// found is left to its sending: the hub may hold it.
fn check_size(dir: &Path, part: Part, suite: Suite) -> anyhow::Result<()> {
    let path = dir.join(part.file());
    let length = match std::fs::metadata(&path) {
        Ok(metadata) => metadata.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("{}", path.display())),
    };
    if part.can_be(suite, length) {
        return Ok(());
    }
    let (asked, other, named) = match suite {
        Suite::Bn254 => ("BN254", Suite::Bls12_381, "BLS12-381 (--suite bls12-381)"),
        Suite::Bls12_381 => ("BLS12-381", Suite::Bn254, "BN254 (--suite bn254)"),
    };
    let why = if Part::Phase1.sizes(other).contains(&length) {
        format!(": the size of a Phase 1 on {named}")
    } else if part.sizes(suite).contains(&length) {
        ": not a whole number of points past its least (cut short?)".into()
    } else {
        String::new()
    };
    bail!(
        "{}: {length} bytes, no {} on {asked}{why}: nothing is paid or sent",
        path.display(),
        part.name()
    )
}

/// Whether a hub saying `status` of a setup holds its `part`, or takes it
/// no more.
fn held(status: &Status, part: Part) -> bool {
    match status {
        Status::Absent | Status::Unpaid => false,
        Status::Uploading { parts } => parts.contains(&part),
        _ => true,
    }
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

async fn status(
    hub: &str,
    suite: Suite,
    digest: &[u8; 32],
    proxy: Option<&str>,
) -> anyhow::Result<Status> {
    let url = url(hub, routes(suite).status, digest, None);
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

/// The body of `answer`, refused past [`MAX_ANSWER`] bytes: at once if it
/// says it is longer, else once as much arrived.
async fn bytes(mut answer: reqwest::Response) -> anyhow::Result<Vec<u8>> {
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
    Ok(body)
}

/// The body of `answer` as text, as [`bytes`] reads it.
async fn text(answer: reqwest::Response) -> anyhow::Result<String> {
    Ok(String::from_utf8_lossy(&bytes(answer).await?).into_owned())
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

/// What was answered to a payment posted for a setup.
#[derive(Debug, PartialEq, Eq)]
enum Posted {
    /// Taken: the setup's status then.
    Taken(Status),
    /// The hub says its spend buys no check of the setup, nor ever will
    /// (409, its [`SPEND`] [`SPEND_USED`], its reason text as a hub's is),
    /// and why.
    Used(String),
    /// Refused otherwise, and why: by the hub, or by whatever answers on
    /// the way to it, which says nothing of the spend.
    Refused(String),
}

/// The spend `release` posted to `hub` as the payment for setup `digest`,
/// and what was answered, read whole (a refusal is an answer, a failure
/// to ask or to read one is an error).
async fn post(
    hub: &str,
    suite: Suite,
    digest: &[u8; 32],
    release: &licash_api::Release,
    proxy: Option<&str>,
) -> anyhow::Result<Posted> {
    let answer = client(proxy, Duration::from_secs(90))?
        .post(url(hub, routes(suite).paid, digest, None))
        .json(release)
        .send()
        .await?;
    let code = answer.status();
    let mut said = answer.headers().get_all(SPEND).iter();
    let marked = code == reqwest::StatusCode::CONFLICT
        && matches!((said.next(), said.next()), (Some(of_it), None) if of_it == SPEND_USED);
    let body = bytes(answer).await?;
    let used = marked && std::str::from_utf8(&body).is_ok();
    let why = format!("{code}: {}", String::from_utf8_lossy(&body));
    Ok(match (code.is_success(), used) {
        (true, _) => Posted::Taken(serde_json::from_slice(&body)?),
        (false, true) => Posted::Used(why),
        (false, false) => Posted::Refused(why),
    })
}

/// The payments tried for one setup: one more only if the hub gave the
/// last up for its fee, says that it is used up, or is another hub than
/// the one it was made at.
const ATTEMPTS: u8 = 2;

/// The key a payment for setup `digest` on `suite` is made under,
/// `attempt` of them.
fn payment_key(suite: Suite, digest: &[u8; 32], attempt: u8) -> [u8; 32] {
    let tag = match suite {
        Suite::Bn254 => "licash/setup/payment",
        Suite::Bls12_381 => "licash/setup/payment/bls12-381",
    };
    licash::crypto::tagged_hash(tag, &[digest, &[attempt]])
}

/// Refused unless `contracts`, as `hub` says it offers them, takes setups
/// on BLS12-381.
fn takes_bls12_381(hub: &str, contracts: Option<&licash_api::Contracts>) -> anyhow::Result<()> {
    anyhow::ensure!(
        contracts.is_some_and(|c| c.range.own_setup_bls12_381),
        "{hub} takes no setup on BLS12-381: nothing is paid"
    );
    Ok(())
}

/// Pay `hub` for the check of setup `digest`: its fee for it as the public
/// fee of a spend of the wallet's notes there ([`Wallet::pay_hub`]), then
/// the spend posted to it. A payment made there before (a stop before it
/// was posted, or before its answer came) is finished and posted first,
/// and another is paid only once the hub says that one is used up
/// ([`Posted::Used`]: it paid for a check that was had, or for another
/// setup). Refused otherwise, or not answered by the hub, it is kept to
/// post again and no other is paid, though a second one made here before is
/// posted all the same. One made at another hub is none of this one's, and
/// is not posted to it.
async fn pay(
    wallet: &Wallet<Http>,
    hub: &str,
    suite: Suite,
    digest: &[u8; 32],
    proxy: Option<&str>,
    json: bool,
) -> anyhow::Result<Status> {
    let info = wallet.hub_info(hub).await?;
    // Of the answer the fee is taken from: the hub may have stopped since
    // it was last asked.
    if suite == Suite::Bls12_381 {
        takes_bls12_381(hub, info.contracts.as_ref())?;
    }
    let fee = (info.contracts.as_ref()).and_then(|c| c.range.own_setup_fee);
    let fee = fee.with_context(|| format!("{hub} opens no contract under a setup of hers"))?;
    let price = Msat::sats(fee);
    // Whether the wallet made a payment at `hub`, by any URL it knows it
    // at: asked once the payment is read, as those URLs are only added to.
    let made_here = |sent: &licash_wallet::Sent| -> anyhow::Result<bool> {
        let here = wallet.hub_urls(hub)?;
        anyhow::ensure!(!here.is_empty(), "{hub} is no hub of this wallet");
        Ok(here.contains(&sent.hub))
    };
    if suite == Suite::Bls12_381 {
        eprintln!(
            "{hub} opens no contract under a setup on BLS12-381 yet: the fee buys its check alone"
        );
    }
    let mut refused_unmarked = None;
    for attempt in 0..ATTEMPTS {
        let key = payment_key(suite, digest, attempt);
        let (id, before) = match wallet.sent_by_key(&key)? {
            Some(sent) => match sent.state {
                State::Abandoned(_) => continue,
                _ if !made_here(&sent)? => continue,
                State::Done => (sent.id, true),
                _ => (wallet.finish_send(&sent.id).await?.id, true),
            },
            None if refused_unmarked.is_some() => break,
            None => {
                if !json {
                    eprintln!("paying {hub} {} for the check", crate::say::sat(price));
                }
                match wallet.pay_hub(hub, price, key).await {
                    Ok(paid) => (paid.id, false),
                    Err(licash_wallet::Error::Refused { problem, .. })
                        if problem.code == licash_api::Code::Fee =>
                    {
                        continue
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        if !before {
            crate::refresh(wallet).await;
        }
        let release = wallet.payment_release(&id)?;
        let posted = post(hub, suite, digest, &release, proxy).await;
        match posted.with_context(|| format!("payment {id} made, not posted: upload again"))? {
            Posted::Taken(status) => return Ok(status),
            Posted::Used(_) if before => continue,
            Posted::Refused(why) if before => {
                refused_unmarked = Some(anyhow::anyhow!(
                    "{hub}: payment {id}, made before, refused ({why}): no other is paid, as the \
                     answer does not mark it used up ({SPEND}: {SPEND_USED}; a hub of an earlier \
                     build marks none). Upload again once the hub takes it, or marks it"
                ));
            }
            Posted::Used(why) | Posted::Refused(why) => {
                bail!("{hub}: payment {id} refused ({why})")
            }
        }
    }
    Err(refused_unmarked
        .unwrap_or_else(|| anyhow::anyhow!("{hub}: no payment for the check was accepted")))
}

fn said(status: &Status, suite: Suite) -> String {
    match status {
        Status::Unpaid if suite == Suite::Bls12_381 => {
            "not paid for: `setup upload --suite bls12-381` pays the hub, then uploads it".into()
        }
        Status::Ready if suite == Suite::Bls12_381 => {
            "ready: checked and tested; no contract opens under a setup on BLS12-381 yet".into()
        }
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
        SetupCommand::Status { hub, dir, suite } => {
            let suite = Suite::from(suite);
            let digest = key_of(&dir, suite)?.digest();
            let status = status(&hub, suite, &digest, proxy).await?;
            let text = format!("setup {}: {}", hex::encode(digest), said(&status, suite));
            show(
                json,
                json!({ "setup": hex::encode(digest), "status": status }),
                text,
            );
        }
        SetupCommand::Upload { hub, dir, suite } => {
            let suite = Suite::from(suite);
            // Before the key is read: of a whole transcript of the other
            // curve, this names the flag to give.
            check_size(&dir, Part::Phase1, suite)?;
            let digest = key_of(&dir, suite)?.digest();
            // Before the status: a hub that takes none answers 404 there.
            if suite == Suite::Bls12_381 {
                let info = wallet.hub_info(&hub).await?;
                takes_bls12_381(&hub, info.contracts.as_ref())?;
            }
            let mut now = status(&hub, suite, &digest, proxy).await?;
            if !held(&now, Part::Phase2) {
                check_size(&dir, Part::Phase2, suite)?;
            }
            if now == Status::Unpaid {
                now = pay(wallet, &hub, suite, &digest, proxy, json).await?;
            }
            for part in Part::ALL {
                if held(&now, part) {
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
                    .put(url(&hub, routes(suite).part, &digest, Some(part)))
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
            let text = format!("setup {}: {}", hex::encode(digest), said(&now, suite));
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

    /// BN254's payment keys are those of the release before, by which a
    /// payment it made is found; BLS12-381's are others.
    #[test]
    fn a_payments_key_is_of_its_curve_and_its_setups_digest() {
        let key = |suite, attempt| hex::encode(payment_key(suite, &[7; 32], attempt));
        assert_eq!(
            [0, 1].map(|attempt| key(Suite::Bn254, attempt)),
            [
                "0b796bdcd1f826ebb5bc5cdb5186f1cc2fe9528d51bf1af4374297a1e117500c",
                "e3a3dc49d698e3c220667c5dd6ba169bef9c619f8cc649a33029df5c6e98f5d3"
            ]
        );
        assert_eq!(
            [0, 1].map(|attempt| key(Suite::Bls12_381, attempt)),
            [
                "c45ca24f256b8d71d90256f2376f62cb125490303290af256f81cd6aa96f1649",
                "ca7124dafe5fc9da6582456b2ad677b65b5293f0c49e3fb54d5326d9ec5d4d34"
            ]
        );
    }

    /// A hub answering every request with `head`, then, if `endless`,
    /// chunks without end.
    async fn answering(head: impl Into<Vec<u8>>, endless: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let head: Vec<u8> = head.into();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let head = head.clone();
                tokio::spawn(async move {
                    let _ = stream.read(&mut [0; 4096]).await;
                    stream.write_all(&head).await?;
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
            status(&redirecting, Suite::Bn254, &[0; 32], None)
                .await
                .unwrap_err()
        );
        assert!(why.contains("307"), "{why}");
        let endless = answering(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            true,
        )
        .await;
        let why = status(&endless, Suite::Bn254, &[0; 32], None).await;
        let why = format!("{:#}", why.unwrap_err());
        assert!(why.contains("more than 65536 bytes"), "{why}");
    }

    /// An answer of `status` to a request, each of `marks` a line of its
    /// head, `body` its body.
    fn answer(status: &str, marks: &[&str], body: &[u8]) -> Vec<u8> {
        let marks: String = marks.iter().map(|mark| format!("{mark}\r\n")).collect();
        let length = body.len();
        let head = format!("HTTP/1.1 {status}\r\n{marks}Content-Length: {length}\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    /// What a payment posted is read as, answered `head`.
    async fn posted(head: impl Into<Vec<u8>>, endless: bool) -> anyhow::Result<Posted> {
        let release = r#"{"keyset":"01","signed":"00","witness":"00"}"#;
        let release: licash_api::Release = serde_json::from_str(release).unwrap();
        let hub = answering(head, endless).await;
        post(&hub, Suite::Bn254, &[0; 32], &release, None).await
    }

    /// A payment is read as used up only of a 409 whose one `licash-spend`
    /// is `used`: of no other status with it, no other value of it, no
    /// conflict without it, none whose reason is no text, and no answer
    /// cut short or without end.
    #[tokio::test]
    async fn a_payment_is_used_up_only_as_a_conflict_marked_so_says() {
        const USED: &str = "Licash-Spend: used";
        let read = posted(answer("409 Conflict", &[USED], b"had"), false).await;
        assert_eq!(read.unwrap(), Posted::Used("409 Conflict: had".into()));
        let refused: [(&str, &[&str]); 12] = [
            ("409 Conflict", &[]),
            ("409 Conflict", &[USED, USED]),
            ("409 Conflict", &["Licash-Spend: used, used"]),
            ("409 Conflict", &["Licash-Spend: Used"]),
            ("409 Conflict", &["Licash-Spend: "]),
            ("409 Conflict", &["Licash-Spent: used"]),
            ("400 Bad Request", &[USED]),
            ("402 Payment Required", &[USED]),
            ("404 Not Found", &[USED]),
            ("410 Gone", &[USED]),
            ("502 Bad Gateway", &[USED]),
            ("503 Service Unavailable", &[USED]),
        ];
        for (status, marks) in refused {
            let read = posted(answer(status, marks, b"had"), false).await.unwrap();
            assert_eq!(read, Posted::Refused(format!("{status}: had")), "{marks:?}");
        }
        // Marked, its reason not text: no hub's answer.
        let read = posted(answer("409 Conflict", &[USED], b"h\xffd"), false).await;
        let unread = Posted::Refused("409 Conflict: h\u{fffd}d".into());
        assert_eq!(read.unwrap(), unread);
        // Not read whole, or taken and no status: an error, nothing said.
        let cut = "HTTP/1.1 409 Conflict\r\nLicash-Spend: used\r\nContent-Length: 9\r\n\r\nhad";
        assert!(posted(cut, false).await.is_err());
        let endless =
            "HTTP/1.1 409 Conflict\r\nLicash-Spend: used\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert!(posted(endless, true).await.is_err());
        for body in [
            &b"had"[..],
            br#"{"state":"paid"}"#,
            b"{\"state\":\"absent\xff\"}",
        ] {
            assert!(posted(answer("200 OK", &[], body), false).await.is_err());
        }
        // Taken, whatever else the answer carries.
        for marks in [&[][..], &[USED]] {
            let taken = answer("200 OK", marks, br#"{"state":"absent"}"#);
            let read = posted(taken, false).await.unwrap();
            assert_eq!(read, Posted::Taken(Status::Absent));
        }
    }
}
