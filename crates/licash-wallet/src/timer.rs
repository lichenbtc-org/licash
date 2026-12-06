//! Waiting, where a runtime keeps the time and where a browser does.
//!
//! Natively these are tokio's, as they were: its paused clock in tests
//! included. In a browser's worker (wasm32-unknown-unknown) there is no
//! tokio runtime, and its sleep panics without one: the worker's own
//! `setTimeout` is waited on instead, and its clock is `web_time`'s.

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub use tokio::time::{sleep, Instant, Sleep};

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use browser::{sleep, Instant, Sleep};

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod browser {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Poll},
        time::Duration,
    };

    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;

    pub use web_time::Instant;

    #[wasm_bindgen]
    extern "C" {
        /// The page's or the worker's: both have it as a global.
        #[wasm_bindgen(js_name = setTimeout)]
        fn set_timeout(handler: &js_sys::Function, milliseconds: f64) -> f64;
    }

    /// A wait of the worker's clock, over once its timer fires.
    pub struct Sleep(JsFuture);

    /// A wait of `duration`, or of as many milliseconds as it rounds up to.
    pub fn sleep(duration: Duration) -> Sleep {
        let milliseconds = duration.as_secs_f64() * 1000.0;
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            set_timeout(&resolve, milliseconds.ceil());
        });
        Sleep(JsFuture::from(promise))
    }

    impl Future for Sleep {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            Pin::new(&mut self.0).poll(cx).map(|_| ())
        }
    }
}

#[cfg(all(test, not(all(target_family = "wasm", target_os = "unknown"))))]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Natively the wait is tokio's: its paused clock sets it, and it
    /// passes with no real time.
    #[tokio::test(start_paused = true)]
    async fn natively_it_is_tokios_paused_clock() {
        let start = Instant::now();
        sleep(Duration::from_secs(30)).await;
        assert_eq!(start.elapsed(), Duration::from_secs(30));
    }
}
