//! How the wallet reaches hubs and providers from a worker: the browser's
//! fetch, which goes where the page's content security policy lets it
//! (and through Tor in Tor Browser). Each request gives up after
//! [`TIMEOUT_MS`], a large body after the time it is given to be sent
//! ([`crate::timeouts`]); an answer larger than its bound is refused.

use js_sys::Uint8Array;
use licash_wallet::{Response, Transport};
use send_wrapper::SendWrapper;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, Headers, RequestInit, WorkerGlobalScope};

/// How long a request waits for its answer: an onion service's first
/// request in Tor Browser may take half a minute to build its circuit.
pub const TIMEOUT_MS: i32 = 60_000;

/// The largest answer to an ordinary request, as licash-transport's.
const MAX_ANSWER: usize = 4 << 20;

#[derive(Clone, Copy, Default)]
pub struct Fetch;

impl Transport for Fetch {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        SendWrapper::new(fetch(url.to_owned(), body, MAX_ANSWER))
    }

    fn download(
        &self,
        url: &str,
        max: usize,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        SendWrapper::new(fetch(url.to_owned(), None, max))
    }
}

impl crate::esplora::Wire for Fetch {
    fn range(
        &self,
        url: &str,
        first: u64,
        last: u64,
        max: usize,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        SendWrapper::new(fetch_inner(
            url.to_owned(),
            None,
            "application/json",
            Some((first, last)),
            max,
        ))
    }

    fn post_text(
        &self,
        url: &str,
        body: String,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        SendWrapper::new(fetch_as(
            url.to_owned(),
            Some(body.into_bytes()),
            "text/plain",
            MAX_ANSWER,
        ))
    }
}

fn scope() -> WorkerGlobalScope {
    js_sys::global().unchecked_into()
}

fn said(e: JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|e| String::from(e.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// GET `url`, or POST `body` as JSON, its answer of up to `max` bytes.
pub async fn fetch(url: String, body: Option<Vec<u8>>, max: usize) -> Result<Response, String> {
    fetch_as(url, body, "application/json", max).await
}

/// As [`fetch`], a body sent as `content_type`: a chain source takes a
/// transaction's hex as plain text alone.
pub async fn fetch_as(
    url: String,
    body: Option<Vec<u8>>,
    content_type: &str,
    max: usize,
) -> Result<Response, String> {
    fetch_inner(url, body, content_type, None, max).await
}

/// As [`fetch_as`], asking for the bytes `range` (first and last, both
/// included) of what is served: a single range, which a page may ask of
/// another origin without its asking leave first.
async fn fetch_inner(
    url: String,
    body: Option<Vec<u8>>,
    content_type: &str,
    range: Option<(u64, u64)>,
    max: usize,
) -> Result<Response, String> {
    // An onion service this page could not reach is not asked again.
    if crate::onion::is_unreachable(&url) {
        return Err(crate::onion::refusal(&url));
    }
    let body_len = body.as_ref().map_or(0, Vec::len);
    let init = RequestInit::new();
    let headers = Headers::new().map_err(said)?;
    headers.set("Accept", "application/json").map_err(said)?;
    if let Some(body) = &body {
        init.set_method("POST");
        headers.set("Content-Type", content_type).map_err(said)?;
        init.set_body(&Uint8Array::from(body.as_slice()));
    }
    if let Some((first, last)) = range {
        headers
            .set("Range", &format!("bytes={first}-{last}"))
            .map_err(said)?;
    }
    init.set_headers(&headers);
    // No cookies, no referrer: a hub learns nothing of the page or its
    // other visits from a request.
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_referrer_policy(web_sys::ReferrerPolicy::NoReferrer);
    // What the wallet reads is what the chain and the hubs say now: never the
    // browser's cached copy. A chain source may let a reader keep the tip's
    // height for hours (mutinynet.com's `Cache-Control: public,
    // max-age=14400`): the scan then believes the chain stopped, is "caught
    // up" at the old tip, and never looks in the blocks since.
    init.set_cache(web_sys::RequestCache::NoStore);
    let abort = AbortController::new().map_err(said)?;
    init.set_signal(Some(&abort.signal()));
    let stop = Closure::once(move || abort.abort());
    let timer = scope()
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            stop.as_ref().unchecked_ref(),
            crate::timeouts::request_ms(body_len, TIMEOUT_MS),
        )
        .map_err(said)?;
    let answered = async {
        let response = JsFuture::from(scope().fetch_with_str_and_init(&url, &init))
            .await
            .map_err(|e| {
                // A `TypeError` is the network's: blocked as mixed content, no
                // such name, refused. Not our own timer's abort, which says
                // only that an onion service is slow.
                if e.dyn_ref::<js_sys::Error>()
                    .is_some_and(|e| e.name() == "TypeError")
                {
                    crate::onion::failed(&url);
                }
                format!("{url}: {}", said(e))
            })?;
        let response: web_sys::Response = response.unchecked_into();
        let length = response
            .headers()
            .get("Content-Length")
            .ok()
            .flatten()
            .and_then(|n| n.parse::<usize>().ok());
        if length.is_some_and(|n| n > max) {
            return Err(format!("{url}: an answer larger than {max} bytes"));
        }
        let bytes = JsFuture::from(response.array_buffer().map_err(said)?)
            .await
            .map_err(|e| format!("{url}: {}", said(e)))?;
        let bytes = Uint8Array::new(&bytes);
        if bytes.length() as usize > max {
            return Err(format!("{url}: an answer larger than {max} bytes"));
        }
        Ok(Response {
            status: response.status(),
            body: bytes.to_vec(),
        })
    }
    .await;
    scope().clear_timeout_with_handle(timer);
    drop(stop);
    answered
}
