//! The Licash desktop wallet: the shared wallet view (apps/ui) in a Tauri
//! window, calling the host (licash-desktop) through one command, `call`,
//! and told its state by one event, `state`. No other command, plugin or
//! file access is given to the view: what it can do is what the host's
//! calls do.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, sync::Arc};

use licash_desktop::{Failure, Host};
use serde_json::{json, Value};
use tauri::{Emitter, Manager};

/// The host's answer to `method`, on a thread that may block.
#[tauri::command]
async fn call(
    host: tauri::State<'_, Arc<Host>>,
    method: String,
    args: Value,
) -> Result<Value, Failure> {
    let host = host.inner().clone();
    let answered = tauri::async_runtime::spawn_blocking(move || host.call(&method, args)).await;
    answered.unwrap_or_else(|e| Err(json!({"kind": "failed", "message": e.to_string()})))
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    tauri::Builder::default()
        .setup(|app| {
            // The wallet's directory: the app's data directory, unless
            // LICASH_DESKTOP_DATA names another (a second wallet, a test).
            let dir = match std::env::var_os("LICASH_DESKTOP_DATA") {
                Some(dir) => PathBuf::from(dir),
                None => app.path().app_data_dir()?,
            };
            let handle = app.handle().clone();
            let told = move |state: &licash_desktop::State| {
                let _ = handle.emit("state", state);
            };
            let host = Host::new(dir, told).map_err(|e| {
                let message = e["message"].as_str().unwrap_or("the wallet");
                std::io::Error::other(message.to_owned())
            })?;
            host.run();
            app.manage(host);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![call])
        .run(tauri::generate_context!())
        .expect("the Licash window");
}
