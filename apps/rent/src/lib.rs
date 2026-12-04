//! Machines a hub rents on GPU marketplaces, for as long as its proofs
//! need them.
//!
//! A [`Market`] is one platform behind one account: its offers, renting
//! one, the rentals on the account, extending and releasing one, and the
//! account's balance. [`Clore`] and [`Vast`] are two; another is one more
//! implementation of the trait. A [`Fleet`] rents through those the
//! operator configured, cheapest offer first, and keeps every rental in a
//! ledger of its own (`rentals.sqlite`), written before a market is asked:
//! it releases only what it rented, never another order on the account,
//! and finds a rental whose market did not answer when it reconciles.
//!
//! Renting is on demand only: a rental runs until released, or until the
//! lease the market keeps for it ends (clore's `rental_hours`), whichever
//! comes first. What a machine runs (an image, its environment, the port
//! it serves) is the caller's: here a machine is rented, reached and let
//! go, nothing more.

use std::time::Duration;

use async_trait::async_trait;

mod clore;
mod fleet;
mod image;
mod ledger;
mod vast;

pub use clore::Clore;
pub use fleet::{Fleet, Machine, Policy, Problem};
pub use image::{pullable, Pull};
pub use ledger::Ledger;
pub use vast::Vast;

/// What a machine must have, and the most it may cost. Set by the
/// operator.
#[derive(Clone, Debug)]
pub struct Need {
    /// GPU models accepted, as parts of their names (`RTX 3090`), any of
    /// them; none: any model.
    pub gpus: Vec<String>,
    /// Memory of its GPU, GB.
    pub gpu_ram_gb: f64,
    /// Its memory, GB.
    pub ram_gb: f64,
    /// Its CPU threads.
    pub cpus: u32,
    /// Disk for the image and its work, GB.
    pub disk_gb: u32,
    /// The most a machine may cost, USD an hour.
    pub usd_hour: f64,
}

impl Need {
    /// Whether an offer has what is needed, by what it lists. A market
    /// filters what it can before; this is the rule for all.
    pub fn fits(&self, o: &Offer) -> bool {
        let gpu = o.gpu.to_ascii_lowercase();
        (self.gpus.is_empty()
            || self
                .gpus
                .iter()
                .any(|g| gpu.contains(&g.to_ascii_lowercase())))
            // Within 5%: a 64 GB machine may list 62.7, as GiB, less what
            // its system keeps.
            && o.gpu_ram_gb >= self.gpu_ram_gb * 0.95
            && o.ram_gb >= self.ram_gb * 0.95
            && o.cpus >= self.cpus
            && o.usd_hour > 0.0
            && o.usd_hour <= self.usd_hour
    }
}

/// A machine a market offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The market's id for the offer.
    pub id: String,
    /// The machine's, which a market may offer again under another id:
    /// what a machine that failed is avoided by.
    pub host: String,
    pub gpu: String,
    pub gpu_ram_gb: f64,
    pub ram_gb: f64,
    pub cpus: u32,
    pub usd_hour: f64,
}

/// What a rented machine runs.
#[derive(Clone, Debug)]
pub struct Launch {
    /// The Docker image, its own entrypoint run.
    pub image: String,
    /// Its environment: names of letters, digits and `_`, values on one
    /// line (vast drops one with a line break), and none a market keeps
    /// for itself (`PUBLIC_KEY` on vast, `NVIDIA_*` on clore).
    pub env: Vec<(String, String)>,
    /// The TCP port it serves, which the market publishes.
    pub port: u16,
    pub disk_gb: u32,
    /// Hours the market keeps it unless extended, where it keeps a lease.
    pub hours: u32,
    /// The rental's tag, which a market that keeps labels labels it with.
    pub tag: String,
}

/// A rental on the account, as its market tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rental {
    /// The market's id for it.
    pub id: String,
    /// The machine, as [`Offer::host`].
    pub host: String,
    pub image: String,
    /// When it was made, seconds since 1970.
    pub created: i64,
    /// Its label, where the market keeps one.
    pub tag: Option<String>,
    pub usd_hour: f64,
    pub state: State,
    /// Its published ports: the machine's, and the host and port it is
    /// reached at.
    pub ports: Vec<(u16, String, u16)>,
    /// When its lease ends, where the market keeps one.
    pub ends: Option<i64>,
}

impl Rental {
    /// Where its `port` is reached, once published.
    pub fn reached(&self, port: u16) -> Option<(String, u16)> {
        self.ports
            .iter()
            .find(|(p, _, _)| *p == port)
            .map(|(_, host, public)| (host.clone(), *public))
    }
}

/// Where a rental stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Made, its machine not yet running what it was given.
    Starting,
    Running,
    /// Its machine stopped or lost: of no use, though billed maybe.
    Down(String),
    /// Over: billed no more.
    Ended,
}

/// What can go wrong asking a market.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The offer is gone (taken, or no longer listed): nothing was rented.
    #[error("offer gone: {0}")]
    Gone(String),
    /// The market refused the request: nothing was rented.
    #[error("refused: {0}")]
    Refused(String),
    /// The account cannot pay: nothing was rented.
    #[error("not enough funds: {0}")]
    Funds(String),
    /// The key was refused.
    #[error("key refused: {0}")]
    Auth(String),
    /// The market did not take the request (unreachable, too many
    /// requests): nothing was done.
    #[error("unavailable: {0}")]
    Down(String),
    /// The market may or may not have done it (no answer, an error after
    /// taking it): what it did is learned from its rentals.
    #[error("no answer: {0}")]
    Unknown(String),
}

/// One platform behind one account.
#[async_trait]
pub trait Market: Send + Sync {
    /// Its name in the ledger and the operator's words: `clore`, `vast`.
    fn name(&self) -> &str;
    /// The offers that may fit, cheapest first or not.
    async fn offers(&self, need: &Need) -> Result<Vec<Offer>, Error>;
    /// Rent the offer's machine to run `launch`: the rental's id when the
    /// market tells it at once, none when it is to be found among
    /// [`Market::rentals`] (by tag, or by machine and time).
    async fn rent(&self, offer: &Offer, launch: &Launch) -> Result<Option<String>, Error>;
    /// The account's rentals not over, its own or not.
    async fn rentals(&self) -> Result<Vec<Rental>, Error>;
    /// Keep a rental until `until` (seconds since 1970) at least, where
    /// the market keeps a lease; nothing where it keeps none.
    async fn extend(&self, id: &str, until: i64) -> Result<(), Error>;
    /// End a rental: done when it is over already.
    async fn release(&self, id: &str) -> Result<(), Error>;
    /// The account's balance, USD.
    async fn balance(&self) -> Result<f64, Error>;
}

/// An HTTP client for a market's API.
fn http() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        // The major version alone: no server learns which release it runs.
        .user_agent(concat!("licash-rent/", env!("CARGO_PKG_VERSION_MAJOR")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("an HTTP client")
}

/// The longest answer read of a market, in bytes: Clore's whole
/// marketplace is a few MB, Vast's 64 offers far less. A longer one is
/// [`Error::Unknown`] once that much arrived, never held whole.
const MAX_ANSWER: usize = 32 * 1024 * 1024;

/// The body of `response` as text, at most `limit` bytes: refused at
/// once if it says it is longer, else once as much arrived. An answer cut
/// short is [`Error::Unknown`]: what was asked may have been done.
async fn text_within(mut response: reqwest::Response, limit: usize) -> Result<String, Error> {
    let too_long = || Error::Unknown(format!("an answer of more than {limit} bytes"));
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(too_long());
    }
    let mut body = Vec::new();
    while let Some(chunk) = (response.chunk().await).map_err(|e| Error::Unknown(e.to_string()))? {
        if body.len() + chunk.len() > limit {
            return Err(too_long());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// A request that failed before an answer: [`Error::Down`] when it was
/// not sent, [`Error::Unknown`] otherwise.
fn unsent(e: reqwest::Error) -> Error {
    if e.is_connect() || e.is_builder() {
        Error::Down(e.to_string())
    } else {
        Error::Unknown(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(gpu: &str, usd_hour: f64) -> Offer {
        Offer {
            id: "1".into(),
            host: "h".into(),
            gpu: gpu.into(),
            gpu_ram_gb: 24.0,
            ram_gb: 62.7,
            cpus: 16,
            usd_hour,
        }
    }

    #[test]
    fn a_need_fits_by_model_size_and_price() {
        let need = Need {
            gpus: vec!["RTX 3090".into(), "rtx 4090".into()],
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            disk_gb: 40,
            usd_hour: 0.5,
        };
        assert!(need.fits(&offer("1x NVIDIA GeForce RTX 4090", 0.3)));
        assert!(need.fits(&offer("RTX 3090", 0.5)));
        assert!(!need.fits(&offer("RTX 3090", 0.51)), "too dear");
        assert!(!need.fits(&offer("RTX 3090", 0.0)), "no price");
        assert!(!need.fits(&offer("RTX 3080", 0.3)), "another model");
        let small = Offer {
            ram_gb: 60.0,
            ..offer("RTX 3090", 0.3)
        };
        assert!(!need.fits(&small), "too little memory");
        let any = Need {
            gpus: vec![],
            ..need
        };
        assert!(any.fits(&offer("Quadro P2000", 0.3)));
    }

    /// A market's answer longer than any it gives is refused as unknown
    /// once that much arrived, never held whole.
    #[tokio::test]
    async fn an_answer_too_long_is_unknown_never_held_whole() {
        use axum::{body::Body, routing::get, Router};
        let app = Router::new().route(
            "/endless",
            get(|| async {
                Body::from_stream(futures_util::stream::repeat_with(|| {
                    Ok::<_, std::io::Error>(axum::body::Bytes::from_static(&[b' '; 65536]))
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let res = http().get(format!("http://{addr}/endless")).send().await;
        let e = text_within(res.unwrap(), 1 << 20).await.unwrap_err();
        assert!(
            matches!(e, Error::Unknown(ref why) if why.contains("more than")),
            "{e:?}"
        );
    }
}
