//! A running service, asked over HTTP whether it is up.

use std::time::Duration;

use crate::{Check, Tone};

/// The service at a URL, asked at its health path on every read.
pub struct Probe {
    url: String,
    path: String,
    client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
}

impl Probe {
    /// The service at `url`, such as `http://127.0.0.1:8338`, which
    /// answers `path`, such as `/health`, while it is up.
    pub fn new(url: &str, path: &str) -> anyhow::Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Ok(Self {
            url: url.trim_end_matches('/').to_owned(),
            path: path.to_owned(),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()?,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        })
    }

    /// Whether the service answers, and how, as the check `Service`.
    pub fn check(&self) -> Check {
        let url = format!("{}{}", self.url, self.path);
        let answer = self.runtime.block_on(async {
            let mut response = self.client.get(&url).send().await?;
            let status = response.status();
            // Up: its body is not read. Else, its first bytes alone, to
            // say why: a service never has its answer held whole.
            let mut said = Vec::new();
            while !status.is_success() && said.len() < MAX_SAID {
                let Some(chunk) = response.chunk().await? else {
                    break;
                };
                said.extend_from_slice(&chunk[..chunk.len().min(MAX_SAID - said.len())]);
            }
            Ok::<_, reqwest::Error>((status, String::from_utf8_lossy(&said).into_owned()))
        });
        match answer {
            Ok((status, _)) if status.is_success() => {
                Check::new("Service", Tone::Good, format!("answers at {}", self.url))
            }
            Ok((status, body)) => Check::new(
                "Service",
                Tone::Bad,
                format!("{status} at {}: {}", self.url, body.trim()),
            ),
            Err(e) => Check::new(
                "Service",
                Tone::Warn,
                format!("no answer at {}: {}", self.url, root(&e)),
            ),
        }
    }
}

/// The most of a refusal's body shown, in bytes.
const MAX_SAID: usize = 1024;

/// The check of a service no one asked.
pub fn unasked() -> Check {
    Check::new("Service", Tone::Muted, "not asked")
}

fn root(e: &dyn std::error::Error) -> String {
    let mut e = e;
    while let Some(source) = e.source() {
        e = source;
    }
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_that_does_not_answer_is_a_warning() {
        let probe = Probe::new("http://127.0.0.1:1/", "/health").unwrap();
        let check = probe.check();
        assert_eq!((check.name.as_str(), check.tone), ("Service", Tone::Warn));
        assert!(check.detail.starts_with("no answer at http://127.0.0.1:1:"));
    }

    /// A service answering without end, up or not, is never read whole:
    /// up, its body unread; down, its first [`MAX_SAID`] bytes shown.
    #[test]
    fn an_answer_without_end_is_never_read_whole() {
        use std::io::{Read as _, Write as _};
        let serve = |head: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    std::thread::spawn(move || {
                        let _ = stream.read(&mut [0; 4096]);
                        stream.write_all(head.as_bytes())?;
                        let chunk = [b"4000\r\n".to_vec(), vec![b'x'; 0x4000], b"\r\n".to_vec()];
                        loop {
                            stream.write_all(&chunk.concat())?;
                        }
                        #[allow(unreachable_code)]
                        Ok::<_, std::io::Error>(())
                    });
                }
            });
            format!("http://{address}")
        };
        let up = Probe::new(
            &serve("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"),
            "/health",
        )
        .unwrap();
        assert_eq!(up.check().tone, Tone::Good);
        let down =
            serve("HTTP/1.1 500 Internal Server Error\r\nTransfer-Encoding: chunked\r\n\r\n");
        let check = Probe::new(&down, "/health").unwrap().check();
        assert_eq!(check.tone, Tone::Bad);
        assert!(
            check.detail.ends_with(&"x".repeat(MAX_SAID)),
            "{}",
            check.detail.len()
        );
        assert!(
            check.detail.len() < MAX_SAID + 100,
            "{}",
            check.detail.len()
        );
    }
}
