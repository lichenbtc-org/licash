//! The time `nostr` reads where there is no operating system: the worker's
//! clocks. Its time crate refuses to link without a provider.

use universal_time::{define_time_provider, Instant, MonotonicClock, SystemTime, WallClock};
use web_time::Duration;

struct Browser;

impl WallClock for Browser {
    fn system_time(&self) -> SystemTime {
        let ms = js_sys::Date::now().max(0.0);
        SystemTime::from_unix_duration(Duration::from_secs_f64(ms / 1000.0))
    }
}

impl MonotonicClock for Browser {
    fn instant(&self) -> Instant {
        let scope: web_sys::WorkerGlobalScope =
            wasm_bindgen::JsCast::unchecked_into(js_sys::global());
        let ms = scope
            .performance()
            .map_or_else(js_sys::Date::now, |p| p.now());
        Instant::from_ticks(Duration::from_secs_f64(ms.max(0.0) / 1000.0))
    }
}

define_time_provider!(Browser);
