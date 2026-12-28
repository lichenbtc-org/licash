//! `contract setup upload`'s payment for a check, against a hub behind a
//! front that offers setups of her own and answers the payments posted as
//! each test scripts it, on BN254 and on BLS12-381.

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
use futures_util::StreamExt as _;
use licash::{address::Address, crypto::tagged_hash};
use licash_api::{Contracts, SpendFee};
use licash_contracts::setup::Part;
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
/// Paid for, and Phase 1 held: Phase 2, the smaller, is all there is to send.
const PHASE2_TO_SEND: Answer = Answer::Say(200, &[], r#"{"state":"uploading","parts":["phase1"]}"#);

/// A setup's curve, as the routes, the payment keys and the key file of it
/// have it.
#[derive(Clone, Copy)]
struct Curve {
    setups: &'static str,
    tag: &'static str,
    suite: lichen_babe::Suite,
    vk: &'static [u8],
}

fn bn254() -> Curve {
    Curve {
        setups: "/v1/contracts/setups",
        tag: "licash/setup/payment",
        suite: lichen_babe::Suite::Bn254,
        vk: &sp1_verifier::GROTH16_VK_BYTES,
    }
}

const BLS12_381: Curve = Curve {
    setups: "/v1/contracts/setups-bls12-381",
    tag: "licash/setup/payment/bls12-381",
    suite: lichen_babe::Suite::Bls12_381,
    vk: include_bytes!(
        "../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_groth16_vk.bin"
    ),
};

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
    /// Whether its info says it takes setups on BLS12-381.
    bls12_381: bool,
    /// Whether its next info is the last to say so.
    once: bool,
    /// Whether it answers 404 under `/v1/contracts/`.
    gone: bool,
    /// What its status says in place of unpaid.
    status: Option<&'static str>,
    /// The requests under `/v1/contracts/`, as `METHOD path`, and, before
    /// each payment posted, none other of it.
    asked: Vec<String>,
}

/// A hub as a wallet knows it: the service of a [`Server`], its info
/// offering a check of a setup at [`PRICE`], with the setup of one digest
/// and curve unpaid, its payments answered as scripted and its parts taken.
struct Front {
    url: String,
    script: Arc<Mutex<Script>>,
}

impl Front {
    fn start(hub: &Server, digest: &[u8; 32]) -> Self {
        Self::of(hub, bn254(), digest)
    }

    fn of(hub: &Server, curve: Curve, digest: &[u8; 32]) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let script = Arc::new(Mutex::new(Script::default()));
        let status = format!("{}/{}", curve.setups, hex::encode(digest));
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
                        if path.starts_with("/v1/contracts/") {
                            let asked = format!("{} {path}", request.method());
                            script.lock().unwrap().asked.push(asked);
                        }
                        if path.starts_with("/v1/contracts/") && script.lock().unwrap().gone {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        if path == status {
                            let said = script.lock().unwrap().status;
                            return said.unwrap_or(r#"{"state":"unpaid"}"#).into_response();
                        }
                        if request.method() == Method::PUT && path.starts_with(&status) {
                            let mut body = request.into_body().into_data_stream();
                            while let Some(chunk) = body.next().await {
                                chunk.unwrap();
                            }
                            return r#"{"state":"queued"}"#.into_response();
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
                        let bls12_381 = {
                            let mut script = script.lock().unwrap();
                            let says = script.bls12_381;
                            if path == "/v1/info" && std::mem::take(&mut script.once) {
                                script.bls12_381 = false;
                            }
                            says
                        };
                        match cut {
                            true => Answer::Cut.into_response(),
                            false => relay(&client, &real, request, bls12_381).await,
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

    fn says(&self, status: &'static str) {
        self.script.lock().unwrap().status = Some(status);
    }

    fn takes_bls12_381(&self) {
        let mut script = self.script.lock().unwrap();
        (script.bls12_381, script.once, script.gone) = (true, false, false);
    }

    /// Its next info says it takes setups on BLS12-381, those after not.
    fn takes_bls12_381_once(&self) {
        self.takes_bls12_381();
        self.script.lock().unwrap().once = true;
    }

    fn takes_bls12_381_no_more(&self) {
        let mut script = self.script.lock().unwrap();
        (script.bls12_381, script.once, script.gone) = (false, false, true);
    }

    /// The requests under `/v1/contracts/` since last asked.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.script.lock().unwrap().asked)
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
async fn relay(
    client: &reqwest::Client,
    real: &str,
    request: Request,
    bls12_381: bool,
) -> Response {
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
        let mut offered = offered();
        offered.range.own_setup_bls12_381 = bls12_381;
        info["contracts"] = serde_json::to_value(offered).unwrap();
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
    /// The tag of its payments' keys.
    tag: &'static str,
    /// What `--suite` is given, if anything.
    suite: Option<&'static str>,
    _dir: tempfile::TempDir,
}

impl Payer {
    fn new() -> Self {
        Self::of(bn254(), None)
    }

    fn of(curve: Curve, suite: Option<&'static str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("wallet.sqlite");
        let created: Value =
            serde_json::from_str(&ok(wallet(&file, &["--json", "init"], None))).unwrap();
        let address = hex::decode(created["address"].as_str().unwrap()).unwrap();
        let setup = dir.path().join("setup");
        std::fs::create_dir(&setup).unwrap();
        std::fs::write(setup.join("groth16_vk.bin"), curve.vk).unwrap();
        let key = lichen_babe::sp1::Key::from_verified_setup(curve.suite, curve.vk).unwrap();
        Self {
            wallet: file,
            address: Address::from_bytes(&address).unwrap(),
            setup,
            digest: key.digest(),
            tag: curve.tag,
            suite,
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
        self.command("upload", front, &[])
    }

    /// `contract setup <command>` of the setup at `front`, `more` first.
    fn command(&self, command: &str, front: &Front, more: &[&str]) -> Output {
        let setup: &Path = &self.setup;
        let mut args = more.to_vec();
        args.extend(["contract", "setup", command, &front.url]);
        args.push(setup.to_str().unwrap());
        if let Some(suite) = self.suite {
            args.extend(["--suite", suite]);
        }
        wallet(&self.wallet, &args, None)
    }

    /// A part's file of `length` bytes, holding nothing on disk.
    fn part(&self, part: Part, length: u64) {
        let file = std::fs::File::create(self.setup.join(part.file())).unwrap();
        file.set_len(length).unwrap();
    }

    fn opened(&self) -> Wallet<licash_transport::Http> {
        let transport = licash_transport::Http::new(None).unwrap();
        Wallet::open(&self.wallet, transport).unwrap()
    }

    /// The payment under the key of `attempt`, if one was made.
    fn keyed(&self, attempt: u8) -> Option<Sent> {
        let parts: [&[u8]; 2] = [&self.digest, &[attempt]];
        let key = tagged_hash(self.tag, &parts);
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

/// The least size of `part` on the curve `curve`.
fn size(curve: Curve, part: Part) -> u64 {
    *part.sizes(curve.suite).start()
}

/// What an upload from unpaid asks of a hub holding Phase 1 once paid, at
/// the routes of `curve`.
fn uploaded(curve: Curve, payer: &Payer) -> [String; 3] {
    let setup = format!("{}/{}", curve.setups, hex::encode(payer.digest));
    [
        format!("GET {setup}"),
        format!("POST {setup}/paid"),
        format!("PUT {setup}/phase2"),
    ]
}

/// A BN254 setup is paid for and uploaded alike without `--suite` and with
/// `--suite bn254`: the routes, the payment's key and what is said are
/// those of the release before the flag.
#[test]
fn a_bn254_setup_is_uploaded_alike_with_and_without_the_suite_flag() {
    for suite in [None, Some("bn254")] {
        let hub = Server::start(FEE);
        let payer = Payer::of(bn254(), suite);
        let front = Front::start(&hub, &payer.digest);
        payer.fund(&hub, &front);
        front.answer(&[PHASE2_TO_SEND]);
        let phase2 = size(bn254(), Part::Phase2);
        payer.part(Part::Phase2, phase2);

        let output = payer.upload(&front);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let digest = hex::encode(payer.digest);
        assert_eq!(
            ok(output),
            format!("setup {digest}: queued for its check\n")
        );
        assert_eq!(
            stderr,
            format!(
                "paying {} 40 sat for the check\nuploading phase2 ({phase2} bytes)\n",
                front.url
            )
        );
        assert_eq!(front.asked(), uploaded(bn254(), &payer));
        assert!(matches!(payer.payments(), [Some(_), None]));

        let said = ok(payer.command("status", &front, &[]));
        let unpaid = "not paid for: `setup upload` pays the hub, then uploads it";
        assert_eq!(said, format!("setup {digest}: {unpaid}\n"));
        assert_eq!(front.asked(), uploaded(bn254(), &payer)[..1]);
    }
}

/// A BLS12-381 setup is paid for and uploaded at that curve's routes, its
/// payment under a key of its own, the holder told first that no contract
/// opens under it: on stderr, `--json`'s answer as a BN254 setup's.
#[test]
fn a_bls12_381_setup_is_paid_for_and_uploaded_at_its_own_routes() {
    let hub = Server::start(FEE);
    let payer = Payer::of(BLS12_381, Some("bls12-381"));
    let front = Front::of(&hub, BLS12_381, &payer.digest);
    front.takes_bls12_381();
    payer.fund(&hub, &front);
    front.answer(&[PHASE2_TO_SEND]);
    payer.part(Part::Phase2, size(BLS12_381, Part::Phase2));
    let digest = hex::encode(payer.digest);
    let notice = format!(
        "{} opens no contract under a setup on BLS12-381 yet: the fee buys its check alone\n",
        front.url
    );

    let said = ok(payer.command("status", &front, &[]));
    let unpaid = "not paid for: `setup upload --suite bls12-381` pays the hub, then uploads it";
    assert_eq!(said, format!("setup {digest}: {unpaid}\n"));
    assert_eq!(front.asked(), uploaded(BLS12_381, &payer)[..1]);

    let output = payer.command("upload", &front, &["--json"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let answer: Value = serde_json::from_str(&ok(output)).unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"setup": digest, "status": {"state": "queued"}})
    );
    assert_eq!(stderr, notice);
    assert_eq!(front.asked(), uploaded(BLS12_381, &payer));
    let paid = payer.payments();
    assert!(matches!(paid, [Some(_), None]), "{paid:?}");
    assert_eq!(front.posted(), [payer.release(&paid[0])]);
}

/// A hub whose info does not say it takes setups on BLS12-381 is refused,
/// named, before anything of the setup is asked of it or paid.
#[test]
fn a_hub_that_does_not_say_it_takes_bls12_381_is_paid_nothing() {
    let hub = Server::start(FEE);
    let payer = Payer::of(BLS12_381, Some("bls12-381"));
    let front = Front::of(&hub, BLS12_381, &payer.digest);
    payer.fund(&hub, &front);

    let says = format!("{} takes no setup on BLS12-381: nothing is paid", front.url);
    failed(payer.upload(&front), &says);
    assert!(front.asked().is_empty());
    assert_eq!(payer.payments(), [None, None]);
}

/// On BLS12-381 too another payment is made only once the hub marks the
/// earlier one used up, the notice said before it is paid and posted.
#[test]
fn a_bls12_381_setup_check_is_paid_again_only_once_marked_used_up() {
    let hub = Server::start(FEE);
    let payer = Payer::of(BLS12_381, Some("bls12-381"));
    let front = Front::of(&hub, BLS12_381, &payer.digest);
    front.takes_bls12_381();
    payer.fund(&hub, &front);

    front.answer(&[Answer::Say(503, &[], "down")]);
    let stderr = failed(payer.upload(&front), "refused (503 ");
    let at = |says: &str| {
        stderr
            .find(says)
            .unwrap_or_else(|| panic!("{stderr:?} lacks {says:?}"))
    };
    assert!(at("opens no contract under a setup on BLS12-381") < at("paying "));
    let first = payer.payments();
    assert!(matches!(first, [Some(_), None]), "{first:?}");
    let body = payer.release(&first[0]);
    assert_eq!(front.posted(), std::slice::from_ref(&body));

    front.answer(&[Answer::Say(409, &[], "pay again")]);
    failed(payer.upload(&front), "no other is paid");
    assert_eq!(payer.payments(), first);
    assert_eq!(front.posted(), std::slice::from_ref(&body));

    front.answer(&[USED, READY]);
    ok(payer.upload(&front));
    let both = payer.payments();
    assert_eq!(both[0], first[0]);
    assert!(both[1].is_some());
    assert_eq!(front.posted(), [body, payer.release(&both[1])]);
}

/// A setup's files are read on the curve `--suite` names, BN254 without it:
/// a directory of the other curve fails before the hub is asked anything.
#[test]
fn a_setup_of_the_other_curve_fails_before_anything_is_asked_or_paid() {
    let hub = Server::start(FEE);
    let cases = [
        (bn254(), Some("bls12-381"), "no verifying key on BLS12-381"),
        (BLS12_381, None, "groth16_vk.bin: "),
    ];
    for (curve, suite, says) in cases {
        let payer = Payer::of(curve, suite);
        let front = Front::of(&hub, curve, &payer.digest);
        front.takes_bls12_381();
        payer.fund(&hub, &front);
        for command in ["upload", "status"] {
            failed(payer.command(command, &front, &[]), says);
        }
        assert!(front.asked().is_empty());
        assert_eq!(payer.payments(), [None, None]);
    }
}

/// A part of a size none on the curve asked for is, as of a transcript of
/// the other curve, whose Phase 2 the hub's sizes would take, is refused,
/// the file named, before anything is paid or sent.
#[test]
fn a_setup_part_of_the_other_curves_size_is_refused_before_anything_is_paid() {
    let hub = Server::start(FEE);
    let cases = [
        (
            bn254(),
            None,
            BLS12_381,
            "BN254: the size of a Phase 1 on BLS12-381 (--suite bls12-381)",
        ),
        (
            BLS12_381,
            Some("bls12-381"),
            bn254(),
            "BLS12-381: the size of a Phase 1 on BN254 (--suite bn254)",
        ),
    ];
    for (curve, suite, other, says) in cases {
        let payer = Payer::of(curve, suite);
        let front = Front::of(&hub, curve, &payer.digest);
        front.takes_bls12_381();
        payer.fund(&hub, &front);
        let phase1 = size(other, Part::Phase1);
        payer.part(Part::Phase1, phase1);
        payer.part(Part::Phase2, size(curve, Part::Phase2));
        let says = format!("phase1.bin: {phase1} bytes, no phase1 on {says}");
        failed(payer.upload(&front), &says);
        assert!(front.asked().is_empty());

        payer.part(Part::Phase1, size(curve, Part::Phase1));
        let short = size(curve, Part::Phase2) - 1;
        payer.part(Part::Phase2, short);
        failed(
            payer.upload(&front),
            &format!("phase2.bin: {short} bytes, no phase2 on "),
        );
        let asked = front.asked();
        assert!(
            matches!(&asked[..], [get] if get.starts_with("GET ")),
            "{asked:?}"
        );
        assert_eq!(payer.payments(), [None, None]);
    }
}

/// The capability is of the answer the fee is taken from: a hub that says
/// it takes setups on BLS12-381 when first asked, and not when asked its
/// fee, is paid nothing.
#[test]
fn a_hub_that_stops_taking_bls12_381_before_its_fee_is_asked_is_paid_nothing() {
    let hub = Server::start(FEE);
    let payer = Payer::of(BLS12_381, Some("bls12-381"));
    let front = Front::of(&hub, BLS12_381, &payer.digest);
    payer.fund(&hub, &front);
    front.takes_bls12_381_once();

    let says = format!("{} takes no setup on BLS12-381: nothing is paid", front.url);
    failed(payer.upload(&front), &says);
    let asked = front.asked();
    assert!(
        matches!(&asked[..], [get] if get.starts_with("GET ")),
        "{asked:?}"
    );
    assert!(front.posted().is_empty());
    assert_eq!(payer.payments(), [None, None]);
}

/// A BLS12-381 payment made and not yet posted is neither finished nor
/// posted while the hub takes that curve no more, and is the one posted
/// once it takes it again.
#[test]
fn a_bls12_381_payment_waits_for_its_hub_to_take_the_curve_again() {
    let hub = Server::start(FEE);
    let payer = Payer::of(BLS12_381, Some("bls12-381"));
    let front = Front::of(&hub, BLS12_381, &payer.digest);
    front.takes_bls12_381();
    payer.fund(&hub, &front);

    front.cut_release();
    let stopped = payer.upload(&front);
    let stderr = String::from_utf8_lossy(&stopped.stderr);
    assert_eq!(stopped.status.code(), Some(75), "{stderr}");
    let under_way = payer.keyed(0).expect("a payment under way");
    assert_eq!(under_way.state, State::Signed);
    let kept = || {
        let now = payer.keyed(0).expect("the payment kept");
        assert_eq!((now.id, now.state), (under_way.id.clone(), State::Signed));
        assert!(payer.keyed(1).is_none());
    };

    let says = format!("{} takes no setup on BLS12-381: nothing is paid", front.url);
    front.takes_bls12_381_no_more();
    failed(payer.upload(&front), &says);
    kept();
    front.takes_bls12_381_once();
    failed(payer.upload(&front), &says);
    kept();
    assert!(front.posted().is_empty());

    front.takes_bls12_381();
    front.answer(&[READY]);
    ok(payer.upload(&front));
    let paid = payer.payments();
    assert!(
        matches!(&paid, [Some((id, _)), None] if *id == under_way.id),
        "{paid:?}"
    );
    assert_eq!(front.posted(), [payer.release(&paid[0])]);
}

/// A part's file that is there and can't be looked at, as a link to itself,
/// is no file to leave to its sending: refused, named, before anything is
/// paid.
#[cfg(unix)]
#[test]
fn a_setup_part_that_cannot_be_looked_at_is_refused_before_anything_is_paid() {
    let hub = Server::start(FEE);
    for part in [Part::Phase1, Part::Phase2] {
        let payer = Payer::new();
        let front = Front::start(&hub, &payer.digest);
        payer.fund(&hub, &front);
        front.answer(&[READY]);
        std::os::unix::fs::symlink(part.file(), payer.setup.join(part.file())).unwrap();

        let says = format!("{}: Too many levels of symbolic links", part.file());
        failed(payer.upload(&front), &says);
        assert!(front.posted().is_empty());
        assert_eq!(payer.payments(), [None, None]);
    }
}

/// A Phase 2 within the sizes a hub takes and not its least and whole
/// points, as one whose copy stopped, is refused before anything is paid;
/// one a point past the least is paid for.
#[test]
fn a_setup_phase_2_of_no_whole_number_of_points_is_refused_before_anything_is_paid() {
    let hub = Server::start(FEE);
    let cases = [
        (bn254(), None, 32, "BN254"),
        (BLS12_381, Some("bls12-381"), 48, "BLS12-381"),
    ];
    for (curve, suite, point, name) in cases {
        let payer = Payer::of(curve, suite);
        let front = Front::of(&hub, curve, &payer.digest);
        front.takes_bls12_381();
        payer.fund(&hub, &front);
        front.answer(&[READY]);
        let least = size(curve, Part::Phase2);

        payer.part(Part::Phase2, least + 1);
        let says = format!(
            "phase2.bin: {} bytes, no phase2 on {name}: not a whole number of points past \
             its least (cut short?)",
            least + 1
        );
        failed(payer.upload(&front), &says);
        assert!(front.posted().is_empty());
        assert_eq!(payer.payments(), [None, None]);

        payer.part(Part::Phase2, least + point);
        ok(payer.upload(&front));
        let paid = payer.payments();
        assert!(matches!(paid, [Some(_), None]), "{paid:?}");
        assert_eq!(front.posted(), [payer.release(&paid[0])]);
    }
}

/// A `phase1.bin` of a wrong size is told so by `upload` though the hub
/// holds that part or the setup is ready, nothing paid; `status` looks at
/// no part.
#[test]
fn an_upload_refuses_a_wrong_phase_1_the_hub_holds_and_status_does_not_look() {
    let hub = Server::start(FEE);
    let payer = Payer::new();
    let front = Front::start(&hub, &payer.digest);
    payer.fund(&hub, &front);
    payer.part(Part::Phase1, 5);
    let digest = hex::encode(payer.digest);
    let cases = [
        (
            r#"{"state":"uploading","parts":["phase1"]}"#,
            "uploading: the hub holds phase1",
        ),
        (
            r#"{"state":"ready"}"#,
            "ready: contracts open under it (contract open --setup)",
        ),
    ];
    for (status, said) in cases {
        front.says(status);
        failed(
            payer.upload(&front),
            "phase1.bin: 5 bytes, no phase1 on BN254",
        );
        assert!(front.asked().is_empty());
        assert!(front.posted().is_empty());
        assert_eq!(payer.payments(), [None, None]);

        let answered = ok(payer.command("status", &front, &[]));
        assert_eq!(answered, format!("setup {digest}: {said}\n"));
        front.asked();
    }
}
