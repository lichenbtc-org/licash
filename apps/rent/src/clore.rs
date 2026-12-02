//! clore.ai (<https://docs.clore.ai/for-hosts/api>), on demand, paid in its
//! USD balance.
//!
//! What its API does that the docs do not all say (seen in December 2026):
//! `create_order` answers `{"code":0}` alone, the order then listed by
//! `my_orders` within seconds, found there by its server and time (it
//! keeps no label); an `env` with an `NVIDIA_*` name is refused with an
//! HTTP 500 (`code` 1), as no order made; a second `cancel_order` answers
//! `order_not_active`. Prices are a day's. About one request a second is
//! taken, one `create_order` in 5 seconds. Its proxy forwards the
//! published port as TCP, to the machine's own server.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::{http, unsent, Error, Launch, Market, Need, Offer, Rental, State};

const CURRENCY: &str = "USD-Blockchain";
const BASE: &str = "https://api.clore.ai/v1/";
const PACE: Duration = Duration::from_millis(1500);
const CREATE_PACE: Duration = Duration::from_secs(5);
/// Its machines' reliability (0 to 1) below which none is rented.
const RELIABILITY: f64 = 0.95;

pub struct Clore {
    key: String,
    base: String,
    http: reqwest::Client,
    /// Between two requests, and two orders.
    pace: (Duration, Duration),
    /// When the last request and the last order were sent.
    paced: Mutex<(Option<Instant>, Option<Instant>)>,
}

impl Clore {
    pub fn new(key: String) -> Self {
        Self::at(BASE, key)
    }

    /// Its API at `base` (a test's).
    pub fn at(base: &str, key: String) -> Self {
        Self {
            key,
            base: base.trim_end_matches('/').to_string() + "/",
            http: http(),
            pace: (PACE, CREATE_PACE),
            paced: Mutex::new((None, None)),
        }
    }

    #[cfg(test)]
    fn unpaced(mut self) -> Self {
        self.pace = (Duration::ZERO, Duration::ZERO);
        self
    }

    /// One request, paced, its JSON with `code` 0 or the error it says.
    async fn send(&self, path: &str, body: Option<&Value>, create: bool) -> Result<Value, Error> {
        {
            let mut paced = self.paced.lock().await;
            let mut wait = Duration::ZERO;
            if let Some(last) = paced.0 {
                wait = wait.max(self.pace.0.saturating_sub(last.elapsed()));
            }
            if let (true, Some(last)) = (create, paced.1) {
                wait = wait.max(self.pace.1.saturating_sub(last.elapsed()));
            }
            tokio::time::sleep(wait).await;
            paced.0 = Some(Instant::now());
            if create {
                paced.1 = paced.0;
            }
        }
        let url = self.base.clone() + path;
        let req = match body {
            Some(b) => self.http.post(url).json(b),
            None => self.http.get(url),
        };
        let res = req.header("auth", &self.key).send().await.map_err(unsent)?;
        let status = res.status();
        let text = res
            .text()
            .await
            .map_err(|e| Error::Unknown(e.to_string()))?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let code = value.get("code").and_then(Value::as_i64);
        let error = value.get("error").and_then(Value::as_str).unwrap_or("");
        let said = || {
            format!(
                "{path}: HTTP {status}, {}",
                text.chars().take(200).collect::<String>()
            )
        };
        match code {
            Some(0) if status.is_success() => Ok(value),
            Some(3) => Err(Error::Auth(said())),
            Some(5) => Err(Error::Down(said())),
            Some(2) => Err(Error::Refused(said())),
            Some(6) if error.contains("balance") || error.contains("fund") => {
                Err(Error::Funds(said()))
            }
            Some(6) => Err(Error::Refused(error.to_string())),
            _ if status.as_u16() == 429 => Err(Error::Down(said())),
            _ if status.as_u16() == 401 || status.as_u16() == 403 => Err(Error::Auth(said())),
            _ => Err(Error::Unknown(said())),
        }
    }

    /// A read, tried again while the market is busy or erring.
    async fn read(&self, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        let mut tries = 0;
        loop {
            match self.send(path, body, false).await {
                Err(Error::Down(_) | Error::Unknown(_)) if tries < 4 => {
                    tries += 1;
                    tokio::time::sleep(self.pace.0 * 2 * tries).await;
                }
                other => return other,
            }
        }
    }
}

fn f64_of(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// A server of its marketplace as an offer, if it can be rented on demand
/// in USD.
fn offer_of(s: &Value) -> Option<Offer> {
    if s.get("rented").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    if s.get("reliability").and_then(f64_of).unwrap_or(0.0) < RELIABILITY {
        return None;
    }
    let day = s
        .pointer("/price/on_demand")?
        .get(CURRENCY)
        .and_then(f64_of)?;
    let specs = s.get("specs")?;
    // "8/16": cores and threads.
    let cpus = specs.get("cpus").and_then(|c| match c {
        Value::String(c) => c.rsplit('/').next()?.trim().parse().ok(),
        c => c.as_u64().map(|c| c as u32),
    })?;
    let id = s.get("id")?.as_u64()?.to_string();
    Some(Offer {
        host: id.clone(),
        id,
        gpu: specs.get("gpu")?.as_str()?.to_string(),
        gpu_ram_gb: specs.get("gpuram").and_then(f64_of)?,
        ram_gb: specs.get("ram").and_then(f64_of)?,
        cpus,
        usd_hour: day / 24.0,
    })
}

fn rental_of(o: &Value) -> Option<Rental> {
    let ended = o.get("expired").and_then(Value::as_bool) == Some(true);
    // "22:1927": the machine's port, and the proxy's.
    let host = o
        .get("pub_cluster")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(Value::as_str);
    let ports: Vec<(u16, String, u16)> = host
        .into_iter()
        .flat_map(|host| {
            let tcp = o.get("tcp_ports").and_then(Value::as_array);
            tcp.into_iter().flatten().filter_map(move |p| {
                let (own, public) = p.as_str()?.split_once(':')?;
                Some((own.parse().ok()?, host.to_string(), public.parse().ok()?))
            })
        })
        .collect();
    let online = o.get("online").and_then(Value::as_bool);
    let state = match (ended, online, ports.is_empty()) {
        (true, _, _) => State::Ended,
        (false, Some(false), _) => State::Down("its machine is offline".into()),
        (false, _, false) => State::Running,
        (false, _, true) => State::Starting,
    };
    Some(Rental {
        id: o.get("id")?.as_u64()?.to_string(),
        host: o.get("si")?.as_u64()?.to_string(),
        image: o
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        created: o.get("ct").and_then(Value::as_i64).unwrap_or(0),
        tag: None,
        usd_hour: o.get("price").and_then(f64_of).unwrap_or(0.0) / 24.0,
        state,
        ports,
        ends: o.get("rental_end").and_then(Value::as_i64),
    })
}

#[async_trait]
impl Market for Clore {
    fn name(&self) -> &str {
        "clore"
    }

    async fn offers(&self, need: &Need) -> Result<Vec<Offer>, Error> {
        let m = self.read("marketplace", None).await?;
        let servers = m.get("servers").and_then(Value::as_array);
        Ok(servers
            .into_iter()
            .flatten()
            .filter_map(offer_of)
            .filter(|o| need.fits(o))
            .collect())
    }

    async fn rent(&self, offer: &Offer, launch: &Launch) -> Result<Option<String>, Error> {
        let server: u64 = offer
            .id
            .parse()
            .map_err(|_| Error::Refused(format!("not a clore server: {}", offer.id)))?;
        let env: serde_json::Map<String, Value> = launch
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        let body = json!({
            "currency": CURRENCY,
            "image": launch.image,
            "renting_server": server,
            "type": "on-demand",
            "rental_hours": launch.hours.clamp(1, 3000),
            "ports": { launch.port.to_string(): "tcp" },
            "env": env,
            "autossh_entrypoint": false,
        });
        // Too many requests is an order not made (seen live): tried
        // again. Any other failure may have made it, and is not.
        let mut tries = 0;
        loop {
            match self.send("create_order", Some(&body), true).await {
                Err(Error::Down(_)) if tries < 3 => {
                    tries += 1;
                    tokio::time::sleep(self.pace.1 * tries).await;
                }
                other => return other.map(|_| None),
            }
        }
    }

    async fn rentals(&self) -> Result<Vec<Rental>, Error> {
        let m = self.read("my_orders", None).await?;
        // None listed is `[]`: a body without is not to be taken as such.
        let orders = m
            .get("orders")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Unknown(format!("my_orders: no orders in {m}")))?;
        Ok(orders
            .iter()
            .filter_map(rental_of)
            .filter(|r| r.state != State::Ended)
            .collect())
    }

    async fn extend(&self, id: &str, until: i64) -> Result<(), Error> {
        let order = self
            .rentals()
            .await?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::Refused(format!("no order {id}")))?;
        if order.ends.is_some_and(|ends| ends >= until) {
            return Ok(());
        }
        let hours = ((until - order.created).max(1) as u64)
            .div_ceil(3600)
            .clamp(1, 3000);
        let id: u64 = id
            .parse()
            .map_err(|_| Error::Refused(format!("not a clore order: {id}")))?;
        self.read(
            "set_order_auto_renew",
            Some(&json!({"order_id": id, "rental_hours": hours})),
        )
        .await?;
        Ok(())
    }

    async fn release(&self, id: &str) -> Result<(), Error> {
        let order: u64 = id
            .parse()
            .map_err(|_| Error::Refused(format!("not a clore order: {id}")))?;
        match self.read("cancel_order", Some(&json!({"id": order}))).await {
            Err(Error::Refused(e)) if e == "order_not_active" => Ok(()),
            other => other.map(drop),
        }
    }

    async fn balance(&self) -> Result<f64, Error> {
        let w = self.read("wallets", None).await?;
        Ok(w.get("wallets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|w| w.get("name").and_then(Value::as_str) == Some(CURRENCY))
            .and_then(|w| w.get("balance").and_then(f64_of))
            .unwrap_or(0.0))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex as StdMutex};

    use axum::{
        extract::State as Ax,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
        Json, Router,
    };

    use super::*;

    /// What the fake API was sent, and what it answers.
    #[derive(Default)]
    struct Api {
        sent: Vec<(String, Value)>,
        create: Option<(u16, Value)>,
        cancel: Vec<Value>,
        busy: u32,
        /// `my_orders` answers without `orders`.
        orderless: bool,
    }
    type Shared = Arc<StdMutex<Api>>;

    fn authed(h: &HeaderMap) -> bool {
        h.get("auth").and_then(|v| v.to_str().ok()) == Some("k")
    }

    async fn serve(api: Shared) -> String {
        async fn marketplace(Ax(api): Ax<Shared>, h: HeaderMap) -> (StatusCode, Json<Value>) {
            if !authed(&h) {
                return (StatusCode::OK, Json(json!({"code": 3})));
            }
            let mut api = api.lock().unwrap();
            if api.busy > 0 {
                api.busy -= 1;
                return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"code": 5})));
            }
            (
                StatusCode::OK,
                Json(json!({"code": 0, "servers": [
                    {"id": 7, "rented": false, "reliability": 0.99, "mrl": 72,
                     "price": {"on_demand": {"USD-Blockchain": 4.8, "bitcoin": 0.0001}},
                     "specs": {"gpu": "1x NVIDIA GeForce RTX 3090", "gpuram": 24, "ram": 125.7, "cpus": "16/32"}},
                    {"id": 8, "rented": true, "reliability": 0.99,
                     "price": {"on_demand": {"USD-Blockchain": 1.0}},
                     "specs": {"gpu": "1x NVIDIA GeForce RTX 3090", "gpuram": 24, "ram": 125.7, "cpus": "16/32"}},
                    {"id": 9, "rented": false, "reliability": 0.5,
                     "price": {"on_demand": {"USD-Blockchain": 1.0}},
                     "specs": {"gpu": "1x NVIDIA GeForce RTX 3090", "gpuram": 24, "ram": 125.7, "cpus": "16/32"}},
                    {"id": 10, "rented": false, "reliability": 0.99,
                     "price": {"on_demand": {"bitcoin": 0.0001}},
                     "specs": {"gpu": "1x NVIDIA GeForce RTX 3090", "gpuram": 24, "ram": 125.7, "cpus": "16/32"}},
                    {"id": 11, "rented": false, "reliability": 0.99,
                     "price": {"on_demand": {"USD-Blockchain": 2.4}},
                     "specs": {"gpu": "1x NVIDIA GeForce RTX 3060", "gpuram": 12, "ram": 31, "cpus": "6/12"}}
                ]})),
            )
        }
        async fn orders(Ax(api): Ax<Shared>) -> Json<Value> {
            if api.lock().unwrap().orderless {
                return Json(json!({"code": 0}));
            }
            Json(json!({"code": 0, "orders": [
                {"id": 2520017, "si": 124766, "image": "cloreai/jupyter", "ct": 1000, "price": 4,
                 "spot": true, "online": true, "pub_cluster": ["n1.de.clorecloud.net"], "tcp_ports": ["22:1677"]},
                {"id": 2521107, "si": 7, "image": "img", "ct": 2000, "price": 4.8, "online": true,
                 "pub_cluster": ["n1.de.clorecloud.net"], "tcp_ports": ["22:1927"], "rental_end": 5600},
                {"id": 2521108, "si": 9, "image": "img", "ct": 2100, "price": 1, "online": false,
                 "pub_cluster": [], "tcp_ports": []},
                {"id": 2521109, "si": 10, "image": "img", "ct": 2200, "price": 1,
                 "pub_cluster": [], "tcp_ports": []},
                {"id": 1, "si": 3, "image": "img", "ct": 10, "price": 1, "expired": true, "tcp_ports": []}
            ]}))
        }
        async fn create(Ax(api): Ax<Shared>, Json(b): Json<Value>) -> (StatusCode, Json<Value>) {
            let mut api = api.lock().unwrap();
            api.sent.push(("create_order".into(), b));
            let (status, body) = api.create.clone().unwrap_or((200, json!({"code": 0})));
            (StatusCode::from_u16(status).unwrap(), Json(body))
        }
        async fn cancel(Ax(api): Ax<Shared>, Json(b): Json<Value>) -> Json<Value> {
            let mut api = api.lock().unwrap();
            api.sent.push(("cancel_order".into(), b));
            Json(if api.cancel.is_empty() {
                json!({"code": 0})
            } else {
                api.cancel.remove(0)
            })
        }
        async fn renew(Ax(api): Ax<Shared>, Json(b): Json<Value>) -> Json<Value> {
            api.lock()
                .unwrap()
                .sent
                .push(("set_order_auto_renew".into(), b));
            Json(json!({"code": 0}))
        }
        async fn wallets() -> Json<Value> {
            Json(json!({"code": 0, "wallets": [
                {"name": "bitcoin", "balance": 0.1}, {"name": "USD-Blockchain", "balance": 8.05}]}))
        }
        let app = Router::new()
            .route("/v1/marketplace", get(marketplace))
            .route("/v1/my_orders", get(orders))
            .route("/v1/create_order", post(create))
            .route("/v1/cancel_order", post(cancel))
            .route("/v1/set_order_auto_renew", post(renew))
            .route("/v1/wallets", get(wallets))
            .with_state(api);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}/v1/")
    }

    fn need() -> Need {
        Need {
            gpus: vec!["RTX 3090".into()],
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            disk_gb: 40,
            usd_hour: 0.25,
        }
    }

    fn launch() -> Launch {
        Launch {
            image: "ghcr.io/x/licash-hub-prover:main".into(),
            env: vec![(
                "LICASH_PROVER_SSH_KEYS".into(),
                "ssh-ed25519 AAAA hub".into(),
            )],
            port: 22,
            disk_gb: 40,
            hours: 2,
            tag: "t1".into(),
        }
    }

    #[tokio::test]
    async fn offers_on_demand_in_usd_that_fit() {
        let api = Shared::default();
        api.lock().unwrap().busy = 2;
        let clore = Clore::at(&serve(api.clone()).await, "k".into()).unpaced();
        let mut offers = clore.offers(&need()).await.unwrap();
        assert!(
            (offers[0].usd_hour - 0.2).abs() < 1e-9,
            "a day's price, by the hour"
        );
        offers[0].usd_hour = 0.2;
        assert_eq!(
            offers,
            vec![Offer {
                id: "7".into(),
                host: "7".into(),
                gpu: "1x NVIDIA GeForce RTX 3090".into(),
                gpu_ram_gb: 24.0,
                ram_gb: 125.7,
                cpus: 32,
                usd_hour: 0.2,
            }],
            "rented, unreliable, not in USD and too small left out; tried again while busy"
        );
        let bad = Clore::at(&clore.base, "wrong".into()).unpaced();
        assert!(matches!(bad.offers(&need()).await, Err(Error::Auth(_))));
    }

    #[tokio::test]
    async fn rents_on_demand_with_a_lease_and_the_image_entrypoint() {
        let api = Shared::default();
        let clore = Clore::at(&serve(api.clone()).await, "k".into()).unpaced();
        let offer = clore.offers(&need()).await.unwrap().remove(0);
        assert_eq!(
            clore.rent(&offer, &launch()).await.unwrap(),
            None,
            "clore tells no id"
        );
        let sent = api.lock().unwrap().sent.pop().unwrap();
        assert_eq!(
            sent.1,
            json!({"currency": "USD-Blockchain", "image": "ghcr.io/x/licash-hub-prover:main",
                   "renting_server": 7, "type": "on-demand", "rental_hours": 2,
                   "ports": {"22": "tcp"}, "autossh_entrypoint": false,
                   "env": {"LICASH_PROVER_SSH_KEYS": "ssh-ed25519 AAAA hub"}})
        );

        // Its errors: a 500 may have made it; a refusal and too many
        // requests did not; funds are short.
        for (answer, want) in [
            ((500, json!({"code": 1})), "no answer"),
            (
                (200, json!({"code": 6, "error": "server_not_available"})),
                "refused",
            ),
            (
                (200, json!({"code": 6, "error": "not_enough_balance"})),
                "not enough funds",
            ),
        ] {
            api.lock().unwrap().create = Some(answer);
            let e = clore.rent(&offer, &launch()).await.unwrap_err();
            assert!(e.to_string().starts_with(want), "{e}");
        }
        assert_eq!(
            api.lock().unwrap().sent.len(),
            3,
            "an order that may have been made is never sent twice"
        );

        // Too many requests: not made, so sent again, a few times.
        api.lock().unwrap().sent.clear();
        api.lock().unwrap().create = Some((429, json!({"code": 5})));
        let e = clore.rent(&offer, &launch()).await.unwrap_err();
        assert!(e.to_string().starts_with("unavailable"), "{e}");
        assert_eq!(api.lock().unwrap().sent.len(), 4);
    }

    #[tokio::test]
    async fn its_rentals_their_state_and_address() {
        let api = Shared::default();
        let clore = Clore::at(&serve(api.clone()).await, "k".into()).unpaced();
        let rentals = clore.rentals().await.unwrap();
        assert_eq!(rentals.len(), 4, "ended ones left out");
        let r = rentals.iter().find(|r| r.id == "2521107").unwrap();
        assert_eq!(r.state, State::Running);
        assert_eq!(r.reached(22), Some(("n1.de.clorecloud.net".into(), 1927)));
        assert_eq!(r.reached(2222), None);
        assert_eq!(
            (r.host.as_str(), r.created, r.ends),
            ("7", 2000, Some(5600))
        );
        assert!((r.usd_hour - 0.2).abs() < 1e-9);
        let by_id = |id: &str| rentals.iter().find(|r| r.id == id).unwrap().state.clone();
        assert!(matches!(by_id("2521108"), State::Down(_)));
        assert_eq!(by_id("2521109"), State::Starting);
        assert!((clore.balance().await.unwrap() - 8.05).abs() < 1e-9);
        api.lock().unwrap().orderless = true;
        assert!(
            matches!(clore.rentals().await, Err(Error::Unknown(_))),
            "a listing without its orders is not none"
        );
    }

    #[tokio::test]
    async fn extends_a_lease_and_releases_once_or_twice() {
        let api = Shared::default();
        let clore = Clore::at(&serve(api.clone()).await, "k".into()).unpaced();
        clore.extend("2521107", 5000).await.unwrap();
        clore.extend("2521107", 2000 + 3 * 3600 + 1).await.unwrap();
        api.lock().unwrap().cancel = vec![
            json!({"code": 0}),
            json!({"code": 6, "error": "order_not_active"}),
            json!({"code": 6, "error": "you_dont_own_this_order"}),
        ];
        clore.release("2521107").await.unwrap();
        clore.release("2521107").await.unwrap();
        assert!(matches!(
            clore.release("2521107").await,
            Err(Error::Refused(_))
        ));
        let sent = api.lock().unwrap().sent.clone();
        assert_eq!(
            sent[0],
            (
                "set_order_auto_renew".into(),
                json!({"order_id": 2521107, "rental_hours": 4})
            ),
            "a lease already long enough is left; a longer one asked for in whole hours"
        );
        assert_eq!(sent[1], ("cancel_order".into(), json!({"id": 2521107})));
        assert_eq!(sent.len(), 4);
    }
}
