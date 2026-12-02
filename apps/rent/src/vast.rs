//! vast.ai (<https://docs.vast.ai/api-reference>), on demand, paid from its
//! credit.
//!
//! What its API does that the docs do not all say (seen in December 2026):
//! an instance made with `runtype` `args` runs the image's own entrypoint,
//! its `label` listed at once, its ports published by `-p` entries of its
//! `env`, reached at `public_ipaddr`; an `env` value with a line break is
//! dropped, and `PUBLIC_KEY` is the account's SSH keys, whatever is given;
//! a second DELETE answers 404 `no_such_instance`. It keeps no lease: an
//! instance runs until destroyed, or its host's `end_date`. Prices are an
//! hour's.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

use crate::{http, unsent, Error, Launch, Market, Need, Offer, Rental, State};

const BASE: &str = "https://console.vast.ai";
/// Its machines' reliability (0 to 1) below which none is rented.
const RELIABILITY: f64 = 0.98;
/// Pages of instances read at most (25 each).
const PAGES: usize = 40;

pub struct Vast {
    key: String,
    base: String,
    http: reqwest::Client,
    /// Before a read is tried again.
    backoff: Duration,
}

impl Vast {
    pub fn new(key: String) -> Self {
        Self::at(BASE, key)
    }

    /// Its API at `base` (a test's).
    pub fn at(base: &str, key: String) -> Self {
        Self {
            key,
            base: base.trim_end_matches('/').to_string(),
            http: http(),
            backoff: Duration::from_secs(2),
        }
    }

    /// One request: its JSON when it succeeded, the error it says
    /// otherwise.
    async fn send(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        let mut req = self
            .http
            .request(method, self.base.clone() + path)
            .bearer_auth(&self.key);
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req.send().await.map_err(unsent)?;
        let status = res.status();
        let text = res
            .text()
            .await
            .map_err(|e| Error::Unknown(e.to_string()))?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let said = || {
            format!(
                "{path}: HTTP {status}, {}",
                text.chars().take(200).collect::<String>()
            )
        };
        let lower = text.to_ascii_lowercase();
        match status {
            s if s.is_success() => Ok(value),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Auth(said())),
            StatusCode::TOO_MANY_REQUESTS => Err(Error::Down(said())),
            StatusCode::PAYMENT_REQUIRED => Err(Error::Funds(said())),
            _ if lower.contains("insufficient") || lower.contains("credit") => {
                Err(Error::Funds(said()))
            }
            StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::Gone(said())),
            s if s.is_client_error() => Err(Error::Refused(said())),
            _ => Err(Error::Unknown(said())),
        }
    }

    /// A read, tried again while the market is busy or erring.
    async fn read(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        let mut tries = 0;
        loop {
            match self.send(method.clone(), path, body).await {
                Err(Error::Down(_) | Error::Unknown(_)) if tries < 4 => {
                    tries += 1;
                    tokio::time::sleep(self.backoff * tries).await;
                }
                other => return other,
            }
        }
    }

    #[cfg(test)]
    fn unpaced(mut self) -> Self {
        self.backoff = Duration::ZERO;
        self
    }
}

fn offer_of(o: &Value) -> Option<Offer> {
    let num = |k: &str| o.get(k).and_then(Value::as_f64);
    Some(Offer {
        id: o.get("id")?.as_u64()?.to_string(),
        host: o.get("machine_id")?.as_u64()?.to_string(),
        gpu: o.get("gpu_name")?.as_str()?.to_string(),
        // MB.
        gpu_ram_gb: num("gpu_ram")? / 1000.0,
        ram_gb: num("cpu_ram")? / 1000.0,
        cpus: num("cpu_cores_effective")? as u32,
        usd_hour: num("dph_total")?,
    })
}

fn rental_of(i: &Value) -> Option<Rental> {
    let str_of = |k: &str| {
        i.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let ip = str_of("public_ipaddr");
    // {"22/tcp": [{"HostIp": "0.0.0.0", "HostPort": "29220"}]}
    let ports = i
        .get("ports")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|_| !ip.is_empty())
        .filter_map(|(own, to)| {
            let own = own.strip_suffix("/tcp")?.parse().ok()?;
            let public = to.as_array()?.first()?.get("HostPort")?;
            let public = public
                .as_str()
                .map_or_else(|| public.as_u64(), |p| p.parse().ok())?;
            Some((own, ip.clone(), u16::try_from(public).ok()?))
        })
        .collect();
    let actual = str_of("actual_status");
    let state = match (actual.as_str(), str_of("intended_status").as_str()) {
        (_, "stopped") => State::Down("stopped".into()),
        ("running", _) => State::Running,
        ("" | "loading" | "created", _) => State::Starting,
        (other, _) => State::Down(format!("{other}: {}", str_of("status_msg"))),
    };
    Some(Rental {
        id: i.get("id")?.as_u64()?.to_string(),
        host: i
            .get("machine_id")
            .and_then(Value::as_u64)
            .map(|m| m.to_string())
            .unwrap_or_default(),
        image: str_of("image_uuid"),
        created: i.get("start_date").and_then(Value::as_f64).unwrap_or(0.0) as i64,
        tag: i.get("label").and_then(Value::as_str).map(str::to_string),
        usd_hour: i.get("dph_total").and_then(Value::as_f64).unwrap_or(0.0),
        state,
        ports,
        ends: i.get("end_date").and_then(Value::as_f64).map(|e| e as i64),
    })
}

#[async_trait]
impl Market for Vast {
    fn name(&self) -> &str {
        "vast"
    }

    async fn offers(&self, need: &Need) -> Result<Vec<Offer>, Error> {
        let query = json!({
            "type": "ondemand",
            "num_gpus": {"eq": 1},
            "gpu_ram": {"gte": need.gpu_ram_gb * 1000.0 - 500.0},
            "cpu_ram": {"gte": need.ram_gb * 1000.0 - 1000.0},
            "cpu_cores_effective": {"gte": need.cpus},
            "dph_total": {"lte": need.usd_hour},
            "rentable": {"eq": true},
            "rented": {"eq": false},
            "verified": {"eq": true},
            "reliability": {"gte": RELIABILITY},
            "direct_port_count": {"gte": 1},
            "cpu_arch": {"eq": "amd64"},
            "disk_space": {"gte": need.disk_gb},
            "allocated_storage": need.disk_gb,
            "order": [["dph_total", "asc"]],
            "limit": 64,
        });
        let b = self
            .read(Method::POST, "/api/v0/bundles/", Some(&query))
            .await?;
        Ok(b.get("offers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(offer_of)
            .filter(|o| need.fits(o))
            .collect())
    }

    async fn rent(&self, offer: &Offer, launch: &Launch) -> Result<Option<String>, Error> {
        let mut env = serde_json::Map::new();
        let port = launch.port;
        env.insert(format!("-p {port}:{port}"), json!("1"));
        for (k, v) in &launch.env {
            env.insert(k.clone(), json!(v));
        }
        let body = json!({
            "client_id": "me",
            "image": launch.image,
            "runtype": "args",
            "disk": launch.disk_gb,
            "label": launch.tag,
            "env": env,
        });
        let path = format!("/api/v0/asks/{}/", offer.id);
        let r = self.send(Method::PUT, &path, Some(&body)).await?;
        match r.get("new_contract").and_then(Value::as_u64) {
            Some(id) => Ok(Some(id.to_string())),
            None => Err(Error::Unknown(format!("{path}: no new_contract in {r}"))),
        }
    }

    async fn rentals(&self) -> Result<Vec<Rental>, Error> {
        let mut rentals = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..PAGES {
            let path = match &after {
                Some(t) => format!("/api/v1/instances/?after_token={t}"),
                None => "/api/v1/instances/".to_string(),
            };
            let page = self.read(Method::GET, &path, None).await?;
            // None listed is `[]`: a body without is not to be taken as such.
            let instances = page
                .get("instances")
                .and_then(Value::as_array)
                .ok_or_else(|| Error::Unknown(format!("{path}: no instances in {page}")))?;
            rentals.extend(instances.iter().filter_map(rental_of));
            after = page
                .get("next_token")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .map(|t| t.chars().filter(char::is_ascii_alphanumeric).collect());
            if after.is_none() {
                return Ok(rentals);
            }
        }
        Err(Error::Refused(format!(
            "more than {PAGES} pages of instances"
        )))
    }

    async fn extend(&self, _id: &str, _until: i64) -> Result<(), Error> {
        Ok(())
    }

    async fn release(&self, id: &str) -> Result<(), Error> {
        let id: u64 = id
            .parse()
            .map_err(|_| Error::Refused(format!("not a vast instance: {id}")))?;
        match self
            .read(Method::DELETE, &format!("/api/v0/instances/{id}/"), None)
            .await
        {
            Err(Error::Gone(_)) => Ok(()),
            other => other.map(drop),
        }
    }

    async fn balance(&self) -> Result<f64, Error> {
        let u = self
            .read(Method::GET, "/api/v0/users/current/", None)
            .await?;
        Ok(u.get("credit").and_then(Value::as_f64).unwrap_or(0.0))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use axum::{
        extract::{Path, Query, State as Ax},
        http::{HeaderMap, StatusCode},
        routing::{delete, get, post, put},
        Json, Router,
    };

    use super::*;

    #[derive(Default)]
    struct Api {
        sent: Vec<(String, Value)>,
        create: Option<(u16, Value)>,
        deleted: Vec<u64>,
        busy: u32,
        /// Instances listed without `instances`.
        broken: bool,
    }
    type Shared = Arc<Mutex<Api>>;

    fn authed(h: &HeaderMap) -> bool {
        h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer k")
    }

    async fn serve(api: Shared) -> String {
        async fn bundles(
            Ax(api): Ax<Shared>,
            h: HeaderMap,
            Json(q): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            if !authed(&h) {
                return (StatusCode::UNAUTHORIZED, Json(json!({"error": "auth"})));
            }
            let mut api = api.lock().unwrap();
            api.sent.push(("bundles".into(), q));
            if api.busy > 0 {
                api.busy -= 1;
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!("API requests too frequent")),
                );
            }
            (
                StatusCode::OK,
                Json(json!({"offers": [
                    {"id": 501, "machine_id": 77, "gpu_name": "RTX 3090", "gpu_ram": 24576.0,
                     "cpu_ram": 128000.0, "cpu_cores_effective": 16.0, "dph_total": 0.21},
                    {"id": 502, "machine_id": 78, "gpu_name": "RTX 3080", "gpu_ram": 10240.0,
                     "cpu_ram": 128000.0, "cpu_cores_effective": 16.0, "dph_total": 0.1},
                    {"id": 503, "machine_id": 79, "gpu_name": "RTX 4090", "gpu_ram": 24564.0,
                     "cpu_ram": 64300.0, "cpu_cores_effective": 32.0, "dph_total": 0.3}
                ]})),
            )
        }
        async fn ask(
            Ax(api): Ax<Shared>,
            Path(id): Path<u64>,
            Json(b): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            let mut api = api.lock().unwrap();
            api.sent.push((format!("ask {id}"), b));
            let (status, body) = api
                .create
                .clone()
                .unwrap_or((200, json!({"success": true, "new_contract": 63673911})));
            (StatusCode::from_u16(status).unwrap(), Json(body))
        }
        async fn instances(
            Ax(api): Ax<Shared>,
            Query(q): Query<HashMap<String, String>>,
        ) -> Json<Value> {
            if api.lock().unwrap().broken {
                return Json(json!({"success": true}));
            }
            Json(match q.get("after_token").map(String::as_str) {
                None => json!({"instances": [
                    {"id": 1, "machine_id": 77, "label": "t1", "image_uuid": "img", "start_date": 1796206676.5,
                     "dph_total": 0.21, "actual_status": "running", "intended_status": "running",
                     "public_ipaddr": "47.224.206.51\n", "end_date": 1803982306.7,
                     "ports": {"22/tcp": [{"HostIp": "0.0.0.0", "HostPort": "29220"}],
                               "22/udp": [{"HostIp": "0.0.0.0", "HostPort": "29221"}]}},
                    {"id": 2, "machine_id": 78, "label": null, "actual_status": "loading",
                     "intended_status": "running"}
                ], "next_token": "abc"}),
                Some("abc") => json!({"instances": [
                    {"id": 3, "machine_id": 79, "label": "t3", "actual_status": "exited",
                     "intended_status": "running", "status_msg": "Error: oom"},
                    {"id": 4, "machine_id": 80, "label": "t4", "actual_status": "running",
                     "intended_status": "stopped"}
                ], "next_token": null}),
                Some(_) => json!({"instances": []}),
            })
        }
        async fn destroy(Ax(api): Ax<Shared>, Path(id): Path<u64>) -> (StatusCode, Json<Value>) {
            let mut api = api.lock().unwrap();
            if api.deleted.contains(&id) {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({"success": false, "error": "no_such_instance"})),
                );
            }
            api.deleted.push(id);
            (StatusCode::OK, Json(json!({"success": true})))
        }
        async fn user() -> Json<Value> {
            Json(json!({"balance": 0, "credit": 9.99}))
        }
        let app = Router::new()
            .route("/api/v0/bundles/", post(bundles))
            .route("/api/v0/asks/{id}/", put(ask))
            .route("/api/v1/instances/", get(instances))
            .route("/api/v0/instances/{id}/", delete(destroy))
            .route("/api/v0/users/current/", get(user))
            .with_state(api);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn need() -> Need {
        Need {
            gpus: vec!["RTX 3090".into(), "RTX 4090".into()],
            gpu_ram_gb: 24.0,
            ram_gb: 64.0,
            cpus: 16,
            disk_gb: 40,
            usd_hour: 0.4,
        }
    }

    #[tokio::test]
    async fn offers_that_fit_asked_for_by_what_it_filters() {
        let api = Shared::default();
        api.lock().unwrap().busy = 1;
        let vast = Vast::at(&serve(api.clone()).await, "k".into()).unpaced();
        let offers = vast.offers(&need()).await.unwrap();
        let ids: Vec<_> = offers
            .iter()
            .map(|o| (o.id.as_str(), o.host.as_str()))
            .collect();
        assert_eq!(ids, [("501", "77"), ("503", "79")]);
        assert!((offers[0].gpu_ram_gb - 24.576).abs() < 1e-9);
        let q = api.lock().unwrap().sent[0].1.clone();
        assert_eq!(q["type"], "ondemand");
        assert_eq!(q["dph_total"]["lte"], 0.4);
        assert_eq!(q["cpu_arch"]["eq"], "amd64");
        assert_eq!(q["direct_port_count"]["gte"], 1);
        assert_eq!(q["allocated_storage"], 40);
        let bad = Vast::at(&vast.base, "wrong".into()).unpaced();
        assert!(matches!(bad.offers(&need()).await, Err(Error::Auth(_))));
    }

    #[tokio::test]
    async fn rents_with_its_label_the_port_published_and_the_entrypoint_kept() {
        let api = Shared::default();
        let vast = Vast::at(&serve(api.clone()).await, "k".into()).unpaced();
        let offer = vast.offers(&need()).await.unwrap().remove(0);
        let launch = Launch {
            image: "ghcr.io/x/licash-hub-prover:main".into(),
            env: vec![(
                "LICASH_PROVER_SSH_KEYS".into(),
                "ssh-ed25519 AAAA hub".into(),
            )],
            port: 22,
            disk_gb: 40,
            hours: 2,
            tag: "t1".into(),
        };
        assert_eq!(
            vast.rent(&offer, &launch).await.unwrap().as_deref(),
            Some("63673911")
        );
        let (path, body) = api.lock().unwrap().sent.pop().unwrap();
        assert_eq!(path, "ask 501");
        assert_eq!(
            body,
            json!({"client_id": "me", "image": "ghcr.io/x/licash-hub-prover:main", "runtype": "args",
                   "disk": 40, "label": "t1",
                   "env": {"-p 22:22": "1", "LICASH_PROVER_SSH_KEYS": "ssh-ed25519 AAAA hub"}})
        );
        for (answer, want) in [
            (
                (404, json!({"error": "invalid_args", "msg": "no_such_ask"})),
                "offer gone",
            ),
            ((410, json!({"error": "no_such_ask"})), "offer gone"),
            (
                (400, json!({"error": "insufficient_credit"})),
                "not enough funds",
            ),
            (
                (400, json!({"error": "invalid_args", "msg": "bad image"})),
                "refused",
            ),
            ((429, json!("API requests too frequent")), "unavailable"),
            ((502, json!("bad gateway")), "no answer"),
            ((200, json!({"success": false})), "no answer"),
        ] {
            api.lock().unwrap().create = Some(answer);
            let e = vast.rent(&offer, &launch).await.unwrap_err();
            assert!(e.to_string().starts_with(want), "{e}");
        }
        let asks = api
            .lock()
            .unwrap()
            .sent
            .iter()
            .filter(|s| s.0.starts_with("ask"))
            .count();
        assert_eq!(asks, 7, "an instance is never asked twice for one rent");
    }

    #[tokio::test]
    async fn its_instances_on_every_page_their_state_and_ports() {
        let api = Shared::default();
        let vast = Vast::at(&serve(api.clone()).await, "k".into()).unpaced();
        let rentals = vast.rentals().await.unwrap();
        let states: Vec<_> = rentals
            .iter()
            .map(|r| (r.id.as_str(), r.state.clone()))
            .collect();
        assert_eq!(states[0], ("1", State::Running));
        assert_eq!(states[1], ("2", State::Starting));
        assert!(matches!(&states[2].1, State::Down(why) if why.contains("oom")));
        assert!(matches!(&states[3].1, State::Down(_)));
        let r = &rentals[0];
        assert_eq!(r.reached(22), Some(("47.224.206.51".into(), 29220)));
        assert_eq!(
            (r.tag.as_deref(), r.host.as_str(), r.created),
            (Some("t1"), "77", 1796206676)
        );
        assert_eq!(rentals[1].tag, None);
        assert!((vast.balance().await.unwrap() - 9.99).abs() < 1e-9);
        api.lock().unwrap().broken = true;
        assert!(
            matches!(vast.rentals().await, Err(Error::Unknown(_))),
            "a listing without its instances is not none"
        );
    }

    #[tokio::test]
    async fn releases_once_or_twice() {
        let api = Shared::default();
        let vast = Vast::at(&serve(api.clone()).await, "k".into()).unpaced();
        vast.release("63673911").await.unwrap();
        vast.release("63673911").await.unwrap();
        assert_eq!(api.lock().unwrap().deleted, [63673911]);
        assert!(matches!(vast.release("x").await, Err(Error::Refused(_))));
    }
}
