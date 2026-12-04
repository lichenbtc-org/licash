//! Whether a market can pull an image: its manifest asked of its registry
//! as an anonymous client would (the OCI distribution API, with the token
//! a registry hands to anyone). A private or missing image fails every
//! machine rented, after it is billed; the hub checks before it rents.

use std::time::Duration;

/// What the registry says of an image.
#[derive(Clone, Debug, PartialEq)]
pub enum Pull {
    /// Anyone may pull it.
    Yes,
    /// Not without credentials, or not there: why.
    No(String),
    /// The registry did not say (unreachable, an error of its own): why.
    Unknown(String),
}

/// Whether anyone may pull `image` (`[registry/]repository[:tag|@digest]`,
/// Docker Hub's when no registry is named).
pub async fn pullable(image: &str) -> Pull {
    let Some((registry, repository, reference)) = parse(image) else {
        return Pull::No(format!("{image:?} is no image name"));
    };
    check(
        &client(),
        &format!("https://{registry}"),
        &repository,
        &reference,
    )
    .await
}

/// `image`'s registry, repository and tag or digest.
fn parse(image: &str) -> Option<(String, String, String)> {
    let (name, reference) = match image.split_once('@') {
        Some((name, digest)) => (name, digest.to_owned()),
        None => match image.rsplit_once(':') {
            // A colon after the last slash is a tag's, else a port's.
            Some((name, tag)) if !tag.contains('/') => (name, tag.to_owned()),
            _ => (image, "latest".to_owned()),
        },
    };
    let hub = "registry-1.docker.io".to_owned();
    let (registry, repository) = match name.split_once('/') {
        // Docker Hub's names for itself: docker.io answers the API with a
        // redirect to its website.
        Some(("docker.io" | "index.docker.io" | "registry-1.docker.io", rest)) => {
            match rest.contains('/') {
                true => (hub, rest.to_owned()),
                false => (hub, format!("library/{rest}")),
            }
        }
        Some((first, rest)) if first.contains(['.', ':']) || first == "localhost" => {
            (first.to_owned(), rest.to_owned())
        }
        Some(_) => (hub, name.to_owned()),
        None => (hub, format!("library/{name}")),
    };
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-/:".contains(c))
    };
    (plain(&registry) && plain(&repository) && plain(&reference))
        .then_some((registry, repository, reference))
}

/// The client a registry is asked with: never following a redirect (a
/// registry answers its manifests and tokens where asked), and resolving
/// a public name only to public addresses ([`licash_api::host::vetted`]),
/// so that a registry, or the token service it names, cannot lead the hub
/// to its own machine or network.
fn client() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("licash-rent/", env!("CARGO_PKG_VERSION_MAJOR")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(std::sync::Arc::new(Vetted))
        .build()
        .expect("an HTTP client")
}

/// Resolves a name to the addresses [`licash_api::host::vetted`] keeps.
struct Vetted;

impl reqwest::dns::Resolve for Vetted {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let vetted = licash_api::host::vetted(&host, found)?;
            Ok(Box::new(vetted.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// The most a token service's answer is read of, in bytes: a token is a
/// few KB.
const MAX_TOKEN: usize = 64 * 1024;

/// Whether a registry at `base` may send the hub for its token to
/// `realm`: its own origin (as configured), or another over HTTPS on a
/// public host (Docker Hub's is auth.docker.io), never this machine or
/// its network.
fn realm_allowed(realm: &reqwest::Url, base: &str) -> bool {
    let same = reqwest::Url::parse(base).is_ok_and(|base| {
        (base.scheme(), base.host_str(), base.port_or_known_default())
            == (
                realm.scheme(),
                realm.host_str(),
                realm.port_or_known_default(),
            )
    });
    let public = realm.scheme() == "https"
        && licash_api::host::public_host(realm.host_str().unwrap_or_default());
    let credentials = !realm.username().is_empty() || realm.password().is_some();
    !credentials && (same || public)
}

const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.oci.image.manifest.v1+json, \
    application/vnd.docker.distribution.manifest.v2+json";

async fn check(client: &reqwest::Client, base: &str, repository: &str, reference: &str) -> Pull {
    let url = format!("{base}/v2/{repository}/manifests/{reference}");
    let head = |token: Option<String>| {
        let mut req = client
            .head(&url)
            .header(reqwest::header::ACCEPT, ACCEPT)
            .timeout(Duration::from_secs(30));
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        req.send()
    };
    let res = match head(None).await {
        Ok(res) => res,
        Err(e) => return Pull::Unknown(format!("its registry: {e}")),
    };
    let res = match res.status().as_u16() {
        401 => {
            let challenge = res
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let token = match token(client, base, &challenge).await {
                Ok(token) => token,
                Err(pull) => return pull,
            };
            match head(Some(token)).await {
                Ok(res) => res,
                Err(e) => return Pull::Unknown(format!("its registry: {e}")),
            }
        }
        _ => res,
    };
    // A registry's answer, not a website's a redirect led to.
    let registry = res
        .headers()
        .contains_key("docker-distribution-api-version")
        || res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.contains("manifest") || t.contains("image.index"));
    match res.status().as_u16() {
        200..=299 if registry => Pull::Yes,
        200..=299 => Pull::Unknown("an answer that is no registry's".into()),
        code @ (401 | 403 | 404) => Pull::No(format!(
            "its registry answers {code} to anyone: the image is private, or not there"
        )),
        code => Pull::Unknown(format!("its registry answered {code}")),
    }
}

/// The token a registry's `challenge` (`Bearer realm="…",service="…",
/// scope="…"`) hands to anyone.
async fn token(client: &reqwest::Client, base: &str, challenge: &str) -> Result<String, Pull> {
    let params = challenge
        .strip_prefix("Bearer ")
        .ok_or_else(|| Pull::Unknown(format!("its registry asks {challenge:?}")))?;
    let mut realm = None;
    let mut query = Vec::new();
    for part in params.split(',') {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        let value = value.trim_matches('"').to_owned();
        match key {
            "realm" => realm = Some(value),
            "service" | "scope" => query.push((key.to_owned(), value)),
            _ => {}
        }
    }
    let realm = realm.ok_or_else(|| Pull::Unknown("its registry names no realm".into()))?;
    let url = reqwest::Url::parse_with_params(&realm, &query)
        .map_err(|e| Pull::Unknown(format!("its registry's realm {realm:?}: {e}")))?;
    if !realm_allowed(&url, base) {
        return Err(Pull::Unknown(format!(
            "its registry's realm {realm:?}: neither its own origin nor a public HTTPS host"
        )));
    }
    let mut res = client
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| Pull::Unknown(format!("its registry's token: {e}")))?;
    match res.status().as_u16() {
        200..=299 => {}
        code @ (401 | 403) => {
            return Err(Pull::No(format!(
                "its registry refuses anyone a token ({code}): the image is private"
            )))
        }
        code => return Err(Pull::Unknown(format!("its registry's token: {code}"))),
    }
    if res.content_length().is_some_and(|n| n > MAX_TOKEN as u64) {
        return Err(Pull::Unknown("its registry's token: too long".into()));
    }
    let mut body = Vec::new();
    while let Some(chunk) =
        (res.chunk().await).map_err(|e| Pull::Unknown(format!("its registry's token: {e}")))?
    {
        if body.len() + chunk.len() > MAX_TOKEN {
            return Err(Pull::Unknown("its registry's token: too long".into()));
        }
        body.extend_from_slice(&chunk);
    }
    let body: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| Pull::Unknown(format!("its registry's token: {e}")))?;
    body["token"]
        .as_str()
        .or(body["access_token"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| Pull::Unknown("its registry's token: none".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::Query,
        http::{HeaderMap, StatusCode},
        routing::get,
        Router,
    };
    use std::collections::HashMap;

    #[test]
    fn names_are_read_as_docker_reads_them() {
        let p = |s: &str| parse(s).unwrap();
        assert_eq!(
            p("ghcr.io/lichenbtc-org/licash-hub-prover:sha-0123abc"),
            (
                "ghcr.io".into(),
                "lichenbtc-org/licash-hub-prover".into(),
                "sha-0123abc".into()
            )
        );
        assert_eq!(
            p("debian"),
            (
                "registry-1.docker.io".into(),
                "library/debian".into(),
                "latest".into()
            )
        );
        assert_eq!(
            p("me/prover"),
            (
                "registry-1.docker.io".into(),
                "me/prover".into(),
                "latest".into()
            )
        );
        assert_eq!(
            p("localhost:5000/prover@sha256:ab"),
            ("localhost:5000".into(), "prover".into(), "sha256:ab".into())
        );
        assert_eq!(
            p("docker.io/debian:trixie-slim"),
            (
                "registry-1.docker.io".into(),
                "library/debian".into(),
                "trixie-slim".into()
            )
        );
        assert_eq!(p("index.docker.io/me/prover").1, "me/prover");
        assert_eq!(parse("ghcr.io/x/y:a b"), None);
    }

    /// A registry that hands anyone a token, and holds `public` only.
    async fn registry() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let realm = format!("{base}/token");
        let app = Router::new()
            .route(
                "/token",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    match q.get("scope").map(String::as_str) {
                        Some("repository:x/public:pull" | "repository:x/website:pull") => {
                            (StatusCode::OK, r#"{"token":"anyone"}"#)
                        }
                        _ => (StatusCode::FORBIDDEN, "{}"),
                    }
                }),
            )
            .route(
                "/v2/x/{repo}/manifests/{tag}",
                get(
                    move |axum::extract::Path((repo, _tag)): axum::extract::Path<(
                        String,
                        String,
                    )>,
                          headers: HeaderMap| {
                        let realm = realm.clone();
                        async move {
                            let authed = headers
                                .get("authorization")
                                .is_some_and(|v| v == "Bearer anyone");
                            match (authed, repo.as_str()) {
                                (true, "public") => {
                                    let mut h = HeaderMap::new();
                                    h.insert(
                                        "content-type",
                                        "application/vnd.oci.image.index.v1+json".parse().unwrap(),
                                    );
                                    (StatusCode::OK, h)
                                }
                                (true, "website") => (StatusCode::OK, HeaderMap::new()),
                                (true, _) => (StatusCode::NOT_FOUND, HeaderMap::new()),
                                (false, _) => {
                                    let mut h = HeaderMap::new();
                                    let challenge = format!(
                                        "Bearer realm=\"{realm}\",service=\"test\",\
                                         scope=\"repository:x/{repo}:pull\""
                                    );
                                    h.insert("www-authenticate", challenge.parse().unwrap());
                                    (StatusCode::UNAUTHORIZED, h)
                                }
                            }
                        }
                    },
                ),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn an_image_anyone_may_pull_is_told_from_one_private() {
        let base = registry().await;
        let client = client();
        assert_eq!(check(&client, &base, "x/public", "main").await, Pull::Yes);
        assert!(matches!(
            check(&client, &base, "x/private", "main").await,
            Pull::No(_)
        ));
        assert!(matches!(
            check(&client, &base, "x/website", "main").await,
            Pull::Unknown(_)
        ));
        assert!(matches!(
            check(&client, "http://127.0.0.1:1", "x/public", "main").await,
            Pull::Unknown(_)
        ));
    }

    /// A registry naming its token service elsewhere than its own origin
    /// and not on a public HTTPS host (as one of the hub's network), or
    /// redirecting, or handing a token without end, is not followed: what
    /// it says is unknown, and the hub never asks there.
    #[tokio::test]
    async fn a_registry_cannot_lead_the_hub_elsewhere_or_hand_it_too_much() {
        use axum::response::IntoResponse;
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = {
            let asked = asked.clone();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let app = Router::new().fallback(move || {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { (StatusCode::OK, r#"{"token":"internal"}"#) }
            });
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            address
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let challenge = |realm: String| {
            move || {
                let realm = realm.clone();
                async move {
                    let mut h = HeaderMap::new();
                    let c = format!("Bearer realm=\"{realm}\",scope=\"x\"");
                    h.insert("www-authenticate", c.parse().unwrap());
                    (StatusCode::UNAUTHORIZED, h)
                }
            }
        };
        let endless = || {
            axum::body::Body::from_stream(futures_util::stream::repeat_with(|| {
                Ok::<_, std::io::Error>(axum::body::Bytes::from_static(&[b' '; 8192]))
            }))
        };
        let app = Router::new()
            .route(
                "/v2/x/other/manifests/m",
                get(challenge(format!("http://{inner}/token"))),
            )
            .route(
                "/v2/x/private/manifests/m",
                get(challenge(format!("https://{inner}/token"))),
            )
            .route(
                "/v2/x/endless/manifests/m",
                get(challenge(format!("{base}/endless"))),
            )
            .route("/endless", get(move || async move { endless() }))
            .route(
                "/v2/x/moved/manifests/m",
                get(move || async move {
                    (
                        StatusCode::TEMPORARY_REDIRECT,
                        [("location", format!("http://{inner}/v2"))],
                    )
                        .into_response()
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = client();
        for repo in ["x/other", "x/private", "x/endless", "x/moved"] {
            let pull = check(&client, &base, repo, "m").await;
            assert!(matches!(pull, Pull::Unknown(_)), "{repo}: {pull:?}");
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
