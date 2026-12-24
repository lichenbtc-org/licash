//! `contract setup upload`'s payment for a check, against a hub behind a
//! front that offers setups of her own and answers the payments posted as
//! each test scripts it.

#[allow(dead_code)]
mod support;

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Output,
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::Request,
    http::{header::CONTENT_TYPE, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use licash::{address::Address, crypto::tagged_hash};
use licash_api::{Contracts, SpendFee};
use licash_wallet::{Msat, Sent, State, Wallet};
use serde_json::Value;
use support::{wallet, Server};

const FEE: SpendFee = SpendFee {
    base: Msat::sats(1),
};

/// What the fronts ask for a check, in sat.
const PRICE: u64 = 40;

#[derive(Clone, Copy, Debug)]
enum Answer {
    /// A status, a `licash-spend` header of each value, and a body.
    Say(u16, &'static [&'static str], &'static str),
    /// A conflict marked `used` whose body is not text.
    Garbled,
    /// An answer whose connection is cut before its body.
    Cut,
}

const READY: Answer = Answer::Say(200, &[], r#"{"state":"ready"}"#);
const USED: Answer = Answer::Say(409, &["used"], "had");

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        match self {
            Answer::Say(code, spend, body) => {
                let mut response = (StatusCode::from_u16(code).unwrap(), body).into_response();
                for value in spend {
                    let value = HeaderValue::from_static(value);
                    response.headers_mut().append("licash-spend", value);
                }
                response
            }
            Answer::Garbled => {
                let used = [("licash-spend", "used")];
                (StatusCode::CONFLICT, used, &b"h\xffd"[..]).into_response()
            }
            Answer::Cut => {
                let cut = Err::<Bytes, _>(std::io::Error::other("cut"));
                Body::from_stream(futures_util::stream::iter([cut])).into_response()
            }
        }
    }
}

#[derive(Default)]
struct Script {
    /// Given in turn, the last of them from then on.
    answers: VecDeque<Answer>,
    posted: Vec<Vec<u8>>,
    /// Whether the next release asked of the hub is cut, the hub not asked.
    cut_release: bool,
}

/// A hub as a wallet knows it: the service of a [`Server`], its info
/// offering a check of a setup at [`PRICE`], with the setup of one digest
/// unpaid and its payments answered as scripted.
struct Front {
    url: String,
    script: Arc<Mutex<Script>>,
}

impl Front {
    fn start(hub: &Server, digest: &[u8; 32]) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let script = Arc::new(Mutex::new(Script::default()));
        let status = format!("/v1/contracts/setups/{}", hex::encode(digest));
        let (real, scripted) = (hub.url(), script.clone());
        let (bound, addr) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let client = reqwest::Client::builder().no_proxy().build().unwrap();
                let router = Router::new().fallback(move |request: Request| {
                    let (client, real) = (client.clone(), real.clone());
                    let (status, script) = (status.clone(), scripted.clone());
                    async move {
                        let path = request.uri().path().to_owned();
                        if path == status {
                            return r#"{"state":"unpaid"}"#.into_response();
                        }
                        if path == format!("{status}/paid") && request.method() == Method::POST {
                            let body = to_bytes(request.into_body(), usize::MAX).await.unwrap();
                            let mut script = script.lock().unwrap();
                            script.posted.push(body.to_vec());
                            let answer = match script.answers.len() {
                                0 | 1 => script.answers.front().copied(),
                                _ => script.answers.pop_front(),
                            };
                            return answer.expect("an answer scripted").into_response();
                        }
                        let cut = path == licash_api::RELEASE
                            && std::mem::take(&mut script.lock().unwrap().cut_release);
                        match cut {
                            true => Answer::Cut.into_response(),
                            false => relay(&client, &real, request).await,
                        }
                    }
                });
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                bound.send(listener.local_addr().unwrap()).unwrap();
                axum::serve(listener, router).await.unwrap();
            });
        });
        let url = format!("http://{}", addr.recv().unwrap());
        Self { url, script }
    }

    fn answer(&self, answers: &[Answer]) {
        self.script.lock().unwrap().answers = answers.iter().copied().collect();
    }

    fn cut_release(&self) {
        self.script.lock().unwrap().cut_release = true;
    }

    /// The bodies of the payments posted since last asked.
    fn posted(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.script.lock().unwrap().posted)
    }
}

/// `request` asked of the hub at `real`, its info offering setups.
async fn relay(client: &reqwest::Client, real: &str, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().unwrap().as_str();
    let mut asked = client.request(parts.method.clone(), format!("{real}{path}"));
    if let Some(kind) = parts.headers.get(CONTENT_TYPE) {
        asked = asked.header(CONTENT_TYPE, kind);
    }
    let body = to_bytes(body, usize::MAX).await.unwrap();
    let answer = asked.body(body).send().await.unwrap();
    let code = answer.status();
    let kind = answer.headers().get(CONTENT_TYPE).cloned();
    let mut body = answer.bytes().await.unwrap().to_vec();
    if parts.uri.path() == "/v1/info" {
        let mut info: Value = serde_json::from_slice(&body).unwrap();
        info["contracts"] = serde_json::to_value(offered()).unwrap();
        body = serde_json::to_vec(&info).unwrap();
    }
    let mut response = (code, body).into_response();
    if let Some(kind) = kind {
        response.headers_mut().insert(CONTENT_TYPE, kind);
    }
    response
}

fn offered() -> Contracts {
    Contracts {
        mock: true,
        range: licash_api::ContractRange {
            min_cap: 131_071,
            max_cap: 1_048_575,
            min_blocks: 300,
            max_blocks: 52_560,
            per_coin: 4,
            reserve: 20_000,
            fee: 3_000,
            ppm_year: 20_000,
            ppm_year_funded: 5_000,
            year_blocks: licash_api::YEAR_BLOCKS,
            own_setup_fee: Some(PRICE),
            own_setup_bls12_381: false,
        },
        funds: None,
        full: false,
        windows: None,
    }
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The stderr of a command that failed, saying `says`.
fn failed(output: Output, says: &str) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(says), "{stderr:?} lacks {says:?}");
    stderr
}

/// The id of a payment for the check, and the URL of its hub.
type Paid = Option<(String, String)>;

/// A new wallet, and a setup of hers to pay checks of.
struct Payer {
    wallet: PathBuf,
    address: Address,
    setup: PathBuf,
    digest: [u8; 32],
    _dir: tempfile::TempDir,
}

impl Payer {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("wallet.sqlite");
        let created: Value =
            serde_json::from_str(&ok(wallet(&file, &["--json", "init"], None))).unwrap();
        let address = hex::decode(created["address"].as_str().unwrap()).unwrap();
        let setup = dir.path().join("setup");
        std::fs::create_dir(&setup).unwrap();
        let bytes: &[u8] = &sp1_verifier::GROTH16_VK_BYTES;
        std::fs::write(setup.join("groth16_vk.bin"), bytes).unwrap();
        let key = lichen_babe::sp1::Key::from_verified_setup(lichen_babe::Suite::Bn254, bytes).unwrap();
        Self {
            wallet: file,
            address: Address::from_bytes(&address).unwrap(),
            setup,
            digest: key.digest(),
            _dir: dir,
        }
    }

    /// Trust `hub` as `front` shows it, and hold 200 sat there.
    fn fund(&self, hub: &Server, front: &Front) {
        ok(wallet(&self.wallet, &["hub", "add", &front.url], None));
        let mut payment = hub.pay(&self.address, 200);
        payment.hub = front.url.clone();
        let funds = serde_json::to_string(&payment).unwrap();
        ok(wallet(&self.wallet, &["receive", "-"], Some(&funds)));
    }

    fn upload(&self, front: &Front) -> Output {
        let setup: &Path = &self.setup;
        let args = [
            "contract",
            "setup",
            "upload",
            &front.url,
            setup.to_str().unwrap(),
        ];
        wallet(&self.wallet, &args, None)
    }

    fn opened(&self) -> Wallet<licash_transport::Http> {
        let transport = licash_transport::Http::new(None).unwrap();
        Wallet::open(&self.wallet, transport).unwrap()
    }

    /// The payment under the key of `attempt`, if one was made.
    fn keyed(&self, attempt: u8) -> Option<Sent> {
        let parts: [&[u8]; 2] = [&self.digest, &[attempt]];
        let key = tagged_hash("licash/setup/payment", &parts);
        self.opened().sent_by_key(&key).unwrap()
    }

    /// The payments under the key of each attempt: all the wallet made a
    /// hub for a service, each released and of the price at least.
    fn payments(&self) -> [Paid; 2] {
        let keyed = [0, 1].map(|attempt| {
            self.keyed(attempt).map(|sent| {
                assert_eq!(sent.state, State::Done);
                assert!(sent.fee >= Msat::sats(PRICE), "{:?}", sent.fee);
                (sent.id, sent.hub)
            })
        });
        let sends = self.opened().sends().unwrap().into_iter();
        let mut paid: Vec<_> = sends.filter(|s| s.paid_hub).map(|s| s.id).collect();
        let mut ids: Vec<_> = keyed.iter().flatten().map(|(id, _)| id.clone()).collect();
        paid.sort();
        ids.sort();
        assert_eq!(paid, ids);
        keyed
    }

    /// The body that posts the payment `paid`.
    fn release(&self, paid: &Paid) -> Vec<u8> {
        let (id, _) = paid.as_ref().expect("a payment");
        serde_json::to_vec(&self.opened().payment_release(id).unwrap()).unwrap()
    }
}

/// A payment stopped before its hub released it is finished on the next
/// upload, not made again, and one whose answer was cut off is kept, and
/// posted as it was on the next: taken then, nothing more is paid.
#[test]
fn a_setup_check_payment_cut_off_is_posted_again_and_completes_once() {
    let hub = Server::start(FEE);
    let payer = Payer::new();
    let front = Front::start(&hub, &payer.digest);
    payer.fund(&hub, &front);

    front.answer(&[Answer::Cut]);
    front.cut_release();
    let stopped = payer.upload(&front);
    let stderr = String::from_utf8_lossy(&stopped.stderr);
    assert_eq!(stopped.status.code(), Some(75), "{stderr}");
    assert!(stderr.contains("is pending"), "{stderr}");
    let under_way = payer.keyed(0).expect("a payment under way");
    assert_eq!(under_way.state, State::Signed);
    assert!(payer.keyed(1).is_none());
    assert!(front.posted().is_empty());

    failed(payer.upload(&front), "made, not posted: upload again");
    let paid = payer.payments();
    assert!(
        matches!(&paid, [Some((id, _)), None] if *id == under_way.id),
        "{paid:?}"
    );
    let posted = front.posted();
    assert_eq!(posted, [payer.release(&paid[0])]);

    front.answer(&[READY]);
    ok(payer.upload(&front));
    assert_eq!(payer.payments(), paid);
    assert_eq!(front.posted(), posted);
}

/// A payment made before and refused, or not answered, is kept and no
/// other paid: only a conflict marking its spend used up buys one more,
/// and no more than that one.
#[test]
fn a_setup_check_is_paid_again_only_once_its_payment_is_marked_used_up_and_only_once() {
    let hub = Server::start(FEE);
    let payer = Payer::new();
    let front = Front::start(&hub, &payer.digest);
    payer.fund(&hub, &front);

    front.answer(&[Answer::Say(503, &[], "down")]);
    let stderr = failed(payer.upload(&front), "refused (503 ");
    assert!(!stderr.contains("no other is paid"), "{stderr}");
    let first = payer.payments();
    assert!(matches!(&first, [Some(_), None]), "{first:?}");
    let body = payer.release(&first[0]);
    assert_eq!(front.posted(), std::slice::from_ref(&body));

    let older = "this spend paid for this setup's check, had: pay again";
    let answers = [
        Answer::Say(404, &[], "not found"),
        Answer::Say(502, &[], "bad gateway"),
        Answer::Say(503, &[], "down"),
        Answer::Say(400, &[], "bad request"),
        Answer::Say(402, &[], "too little"),
        Answer::Say(409, &[], older),
        Answer::Say(409, &["used", "used"], "had"),
        Answer::Say(409, &["spent"], "had"),
        Answer::Say(503, &["used"], "had"),
        Answer::Garbled,
        Answer::Say(200, &[], "not a status"),
        Answer::Cut,
    ];
    for answer in answers {
        front.answer(&[answer]);
        let output = payer.upload(&front);
        match answer {
            Answer::Say(code @ 400.., _, why) => {
                let stderr = failed(output, "no other is paid");
                assert!(stderr.contains(&format!("({code} ")), "{stderr}");
                assert!(stderr.contains(why), "{stderr}");
            }
            Answer::Garbled => {
                failed(output, "no other is paid");
            }
            _ => {
                failed(output, "made, not posted: upload again");
            }
        }
        assert_eq!(payer.payments(), first, "{answer:?}");
        assert_eq!(front.posted(), std::slice::from_ref(&body), "{answer:?}");
    }

    front.answer(&[USED, READY]);
    ok(payer.upload(&front));
    let both = payer.payments();
    assert_eq!(both[0], first[0]);
    assert!(both[1].is_some());
    let second = payer.release(&both[1]);
    assert_ne!(second, body);
    let bodies = [body, second];
    assert_eq!(front.posted(), bodies);

    front.answer(&[USED]);
    for _ in 0..2 {
        failed(
            payer.upload(&front),
            "no payment for the check was accepted",
        );
        assert_eq!(payer.payments(), both);
        assert_eq!(front.posted(), bodies);
    }
}

/// A second payment made already is posted though the first is refused
/// without the mark: nothing new is paid, and it is not left unposted.
#[test]
fn a_setup_check_second_payment_made_before_is_posted_though_the_first_is_refused() {
    let hub = Server::start(FEE);
    let payer = Payer::new();
    let front = Front::start(&hub, &payer.digest);
    payer.fund(&hub, &front);

    front.answer(&[Answer::Say(503, &[], "down")]);
    failed(payer.upload(&front), "refused (503 ");
    front.answer(&[USED]);
    front.cut_release();
    assert_eq!(payer.upload(&front).status.code(), Some(75));
    let first = front.posted().pop().expect("the first posted");
    let under_way = payer.keyed(1).expect("a second payment under way");
    assert_eq!(under_way.state, State::Signed);

    front.answer(&[Answer::Say(503, &[], "down"), READY]);
    ok(payer.upload(&front));
    let both = payer.payments();
    assert!(
        matches!(&both[1], Some((id, _)) if *id == under_way.id),
        "{both:?}"
    );
    assert_eq!(payer.release(&both[0]), first);
    assert_eq!(front.posted(), [first, payer.release(&both[1])]);
}

/// A payment taken by one hub is none of another's: the other is paid its
/// own, under the next key, and never posted the first.
#[test]
fn a_setup_check_paid_to_one_hub_is_paid_afresh_to_another() {
    let (a, b) = (Server::start(FEE), Server::start(FEE));
    let payer = Payer::new();
    let at_a = Front::start(&a, &payer.digest);
    let at_b = Front::start(&b, &payer.digest);
    payer.fund(&a, &at_a);
    payer.fund(&b, &at_b);

    at_a.answer(&[READY]);
    ok(payer.upload(&at_a));
    let first = payer.payments();
    assert!(
        matches!(&first, [Some((_, hub)), None] if *hub == at_a.url),
        "{first:?}"
    );
    let posted_a = at_a.posted();
    assert_eq!(posted_a, [payer.release(&first[0])]);

    at_b.answer(&[READY]);
    ok(payer.upload(&at_b));
    let both = payer.payments();
    assert_eq!(both[0], first[0]);
    assert!(
        matches!(&both[1], Some((_, hub)) if *hub == at_b.url),
        "{both:?}"
    );
    let posted_b = at_b.posted();
    assert_eq!(posted_b, [payer.release(&both[1])]);
    assert_ne!(posted_b, posted_a);
    assert!(at_a.posted().is_empty());
}

/// A payment made at a hub is that hub's at whatever URL the wallet reaches
/// it since: posted there again, not taken for another hub's and paid anew.
#[test]
fn a_setup_check_paid_to_a_hub_is_its_payment_at_another_url_of_it() {
    let hub = Server::start(FEE);
    let payer = Payer::new();
    let front = Front::start(&hub, &payer.digest);
    payer.fund(&hub, &front);

    front.answer(&[Answer::Say(503, &[], "down")]);
    failed(payer.upload(&front), "refused (503 ");
    let paid = payer.payments();
    assert!(
        matches!(&paid, [Some((_, at)), None] if *at == front.url),
        "{paid:?}"
    );
    let posted = front.posted();
    assert_eq!(posted, [payer.release(&paid[0])]);

    // As the wallet keeps a hub it finds over HTTPS: reached there from
    // then on, and known still at the URL it was added by.
    let elsewhere = "https://127.0.0.1:1";
    let db = rusqlite::Connection::open(&payer.wallet).unwrap();
    let urls = [elsewhere, front.url.as_str()];
    db.execute("UPDATE hub_urls SET url = ?1 WHERE url = ?2", urls)
        .unwrap();
    let known = "INSERT INTO hub_urls (url, hub) SELECT ?2, hub FROM hub_urls WHERE url = ?1";
    db.execute(known, urls).unwrap();
    drop(db);

    front.answer(&[READY]);
    ok(payer.upload(&front));
    let [Some((id, at)), None] = payer.payments() else {
        panic!("not the one payment");
    };
    assert_eq!(
        (Some(id), at.as_str()),
        (paid[0].clone().map(|p| p.0), elsewhere)
    );
    assert_eq!(front.posted(), posted);
}
