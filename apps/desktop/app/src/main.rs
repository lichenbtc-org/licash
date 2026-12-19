//! The Licash desktop wallet: the shared wallet view (apps/ui) in a Tauri
//! window, calling the host (licash-desktop) through one command, `call`,
//! and told its state by one event, `state`; and `notify`, an operating
//! system notification while the window is out of focus. No other command,
//! plugin or file access is given to the view: what it can do is what the
//! host's calls do (the notification plugin is used from here, never
//! granted to the page). A link the page opens in a new window (a block
//! explorer's) is opened by the system browser, if it is plain `https:`.
//! Of the web view's permissions only the camera (QR scanning) is granted,
//! to the app's own page; all others are denied.
//!
//! The app has a tray icon (a menu bar icon on macOS) while it runs. Closing
//! the window hides it there and the host's rounds go on, unless "Keep
//! watching when closed" is off or there is no tray (`background.rs`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use background::{Background, Close, Prefs, HIDDEN_ARG};
use licash_desktop::{Failure, Host, Log};
use serde_json::{json, Value};
use tauri::{
    menu::{Menu, MenuEvent, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::{DownloadEvent, PermissionKind, PermissionResponse},
    Emitter, Manager, Url,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

/// Whether the person confirmed `asked` in a native warning dialog, which
/// the page cannot press: blocks until they answer, so only off the async
/// runtime's threads.
fn confirmed(app: &tauri::AppHandle, asked: licash_desktop::Confirmation) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    app.dialog()
        .message(asked.body)
        .title(asked.title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Continue".into(),
            "Cancel".into(),
        ))
        .blocking_show()
}

/// The host's answer to `method`, on a thread that may block. The calls that
/// hand over the seed or the whole state (`licash_desktop::confirmation`) are
/// made only after the person confirms them in a native dialog.
#[tauri::command]
async fn call(
    app: tauri::AppHandle,
    host: tauri::State<'_, Arc<Host>>,
    method: String,
    args: Value,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Value, Failure> {
    let host = host.inner().clone();
    let progress = progress.map(|id| id.channel_on::<_, String>(webview));
    let answered = tauri::async_runtime::spawn_blocking(move || {
        use licash_desktop::progress;
        if let Some(asked) = licash_desktop::confirmation(&method) {
            if !confirmed(&app, asked) {
                return Err(licash_desktop::declined());
            }
        }
        let listener = progress.map(|channel| {
            std::rc::Rc::new(move |label: &'static str| {
                let _ = channel.send(label.into());
            }) as progress::Listener
        });
        progress::observe(listener, || host.call(&method, args))
    })
    .await;
    answered.unwrap_or_else(|e| Err(json!({"kind": "failed", "message": e.to_string()})))
}

/// Whether closing the window must be asked about first: a forced close is
/// under way, and money can be lost if the app is not open until its windows
/// pass. Set by the view (`keep_open`), which knows the stages; nothing is
/// asked of the host.
#[derive(Default)]
struct KeepOpen(AtomicBool);

impl KeepOpen {
    fn set(&self, on: bool) {
        self.0.store(on, Ordering::SeqCst);
    }

    fn is_on(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The schemes of the links the app opens, as Android's manifest names them
/// (`bitcoin:`, `lightning:`, `licash:`); also `tauri.conf.json`'s
/// `plugins.deep-link.desktop.schemes`, which the installers register.
const LINK_SCHEMES: [&str; 3] = ["bitcoin", "lightning", "licash"];

/// The payment link a launch or a second launch was opened with, until the
/// view takes it (`take_link`): the newest only, as one opens Send.
#[derive(Default)]
struct Links(std::sync::Mutex<Option<String>>);

/// The link among `urls` that is one of ours, as the view reads it: the last.
fn link_of(urls: &[Url]) -> Option<String> {
    urls.iter()
        .rev()
        .find(|url| LINK_SCHEMES.contains(&url.scheme()))
        .map(|url| url.as_str().to_owned())
}

/// A link arrived: kept for the view, which is told (it asks for it with
/// `take_link`, and a view not loaded yet finds it there when it does).
fn keep_link(app: &tauri::AppHandle, urls: &[Url]) {
    if let Some(file) = file_of_urls(urls) {
        return keep_file(app, file);
    }
    let Some(link) = link_of(urls) else { return };
    *app.state::<Links>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(link);
    let _ = app.emit("link", ());
}

/// The link the app was opened with, if the view has not taken it yet.
#[tauri::command]
fn take_link(links: tauri::State<'_, Links>) -> Option<String> {
    links.0.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The extension of a payment file, as Android's `sharePayment` names it.
const PAYMENT_EXT: &str = "licash";

/// The most bytes of a file handed to the app that the view takes, and one
/// more so it can tell there is more: a payment is some kilobytes (Android's
/// `MOST_READ`).
const MOST_READ: u64 = 1 << 20;

/// The file the app was opened with, until the view takes it (`take_file`): a
/// path the system gave (never one the view names), the newest only.
#[derive(Default)]
struct Files(std::sync::Mutex<Option<PathBuf>>);

/// Whether `path` is named as a payment file is.
fn is_payment_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(PAYMENT_EXT))
}

/// The payment file among a launch's arguments (Linux and Windows hand the
/// path of a file opened with the app as one; the first is the program),
/// relative to `cwd`: the last, if it is a file there.
fn file_of_args(args: &[String], cwd: &Path) -> Option<PathBuf> {
    args.iter()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .map(|arg| cwd.join(arg))
        .rfind(|path| is_payment_file(path) && path.is_file())
}

/// The payment file among `urls` (macOS hands one as a `file:` URL): the last.
fn file_of_urls(urls: &[Url]) -> Option<PathBuf> {
    urls.iter()
        .rev()
        .filter(|url| url.scheme() == "file")
        .filter_map(|url| url.to_file_path().ok())
        .find(|path| is_payment_file(path) && path.is_file())
}

/// A file arrived: kept for the view, which is told.
fn keep_file(app: &tauri::AppHandle, path: PathBuf) {
    *app.state::<Files>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(path);
    let _ = app.emit("file", ());
}

/// The start of the file the app was opened with (at most [`MOST_READ`] bytes
/// and one more), if the view has not taken it yet. What it holds is for the
/// view to say, as the browser's is.
#[tauri::command]
fn take_file(files: tauri::State<'_, Files>) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read as _;
    let Some(path) = files.0.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|file| file.take(MOST_READ + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(bytes))
}

/// Whether this computer opens the links with the app: "registered" or "not"
/// where the app can be registered by the person (Linux, Windows: an
/// installer does it too, a portable build or an AppImage does not), "installer"
/// where only the installed app is (macOS).
#[tauri::command]
fn links_state(app: tauri::AppHandle) -> &'static str {
    use tauri_plugin_deep_link::DeepLinkExt;
    if cfg!(target_os = "macos") {
        return "installer";
    }
    let all = LINK_SCHEMES
        .iter()
        .all(|scheme| app.deep_link().is_registered(*scheme).unwrap_or(false));
    if all {
        "registered"
    } else {
        "not"
    }
}

/// Register the app as the system's handler of the links, on the person's
/// asking (Settings): never on its own. Nothing on macOS, where only the
/// installed app is one.
#[tauri::command]
fn register_links(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_deep_link::DeepLinkExt;
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    app.deep_link().register_all().map_err(|e| e.to_string())
}

/// The view's word that closing the window must be asked about (or no longer).
#[tauri::command]
fn keep_open(state: tauri::State<'_, KeepOpen>, on: bool) {
    state.set(on);
}

/// A folder the person picks, in the system's own dialog: its path, or none
/// if they cancel. The view's one use of the dialog plugin, which it cannot
/// call by itself (no capability gives it the plugin's commands): the host
/// writes the backups there (`start_backups`), the view never names a path
/// of its own.
#[tauri::command]
async fn choose_folder(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (sender, picked) = tauri::async_runtime::channel::<Option<std::path::PathBuf>>(1);
    app.dialog()
        .file()
        .set_title("Choose a folder for backups")
        .pick_folder(move |folder| {
            let _ = sender.try_send(folder.and_then(|f| f.into_path().ok()));
        });
    let mut picked = picked;
    picked
        .recv()
        .await
        .flatten()
        .map(|path| path.display().to_string())
}

/// Close the app, as the person confirmed in the view after a close was held back.
#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// The main window shown again, from hiding or minimizing, and focused.
fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Whether starting at login can be offered: not from an AppImage, whose
/// executable is a path that exists only while it runs.
fn autostart_offered() -> bool {
    !(cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some())
}

/// What Settings shows of watching with the window closed: the choice, whether there is a
/// tray, whether that makes the app watch closed, and starting at login (none where it is not
/// offered).
fn background_status(app: &tauri::AppHandle) -> Value {
    let background = app.state::<Background>();
    let autostart = autostart_offered().then(|| app.autolaunch().is_enabled().unwrap_or(false));
    json!({
        "keep_watching": background.keep_watching(),
        "tray": background.tray(),
        "watches_closed": background.watches_closed(),
        "autostart": autostart,
    })
}

/// Tell the view how watching with the window closed now stands.
fn tell_background(app: &tauri::AppHandle) {
    let _ = app.emit("background", background_status(app));
}

/// How watching with the window closed stands (Settings, and the view's capabilities).
#[tauri::command]
fn background(app: tauri::AppHandle) -> Value {
    background_status(&app)
}

/// "Keep watching when closed" chosen on or off, kept for the next launch.
#[tauri::command]
fn set_keep_watching(app: tauri::AppHandle, on: bool) -> Result<(), String> {
    app.state::<Background>().set_keep_watching(on)?;
    tell_background(&app);
    Ok(())
}

/// Starting at login chosen on or off: the system's own entry for the app, which starts it
/// hidden in the tray.
#[tauri::command]
fn set_autostart(app: tauri::AppHandle, on: bool) -> Result<(), String> {
    if !autostart_offered() {
        return Err("starting at login is not offered from an AppImage".to_owned());
    }
    let launch = app.autolaunch();
    let done = if on {
        launch.enable()
    } else {
        launch.disable()
    };
    done.map_err(|e| e.to_string())?;
    tell_background(&app);
    Ok(())
}

/// The first time the window hides: said once, that the app goes on and where to quit it.
fn tell_first_hiding(app: &tauri::AppHandle) {
    use tauri_plugin_notification::NotificationExt;
    let icon = if cfg!(target_os = "macos") {
        "menu bar icon"
    } else {
        "tray icon"
    };
    let shown = app
        .notification()
        .builder()
        .title("Licash keeps watching")
        .body(format!(
            "Licash keeps watching your wallet in the background. Quit it from the {icon}."
        ))
        .show();
    if let Err(e) = shown {
        eprintln!("a notification was not shown: {e}");
    }
}

/// What closing the window does: hide it to the tray (the first time, said), hold the close back
/// for the view to ask, or let the app quit.
fn on_close_requested(window: &tauri::Window, api: &tauri::CloseRequestApi) {
    let Some(background) = window.try_state::<Background>() else {
        return;
    };
    match background.close(window.state::<KeepOpen>().is_on()) {
        Close::Hide => {
            api.prevent_close();
            let _ = window.hide();
            if background.take_notice() {
                tell_first_hiding(window.app_handle());
            }
        }
        Close::Ask => {
            api.prevent_close();
            let _ = window.emit("close-asked", ());
        }
        Close::Quit => {}
    }
}

/// The tray's Quit: the app quits, unless a forced close needs it, when the window is shown
/// and the view asks first.
fn quit_from_tray(app: &tauri::AppHandle) {
    if app.state::<KeepOpen>().is_on() {
        show_main(app);
        let _ = app.emit("close-asked", ());
    } else {
        app.exit(0);
    }
}

/// The tray icon, with Open Licash and Quit; a click opens the window. False if the system has
/// none to give (on Linux, without libayatana-appindicator the library is missing and making
/// the icon panics): the window is then never hidden.
fn make_tray(app: &tauri::App) -> bool {
    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> tauri::Result<()> {
        let open = MenuItem::with_id(app, "open", "Open Licash", true, None::<&str>)?;
        let quit = MenuItem::with_id(app, "quit", "Quit Licash", true, None::<&str>)?;
        let menu = Menu::with_items(app, &[&open, &quit])?;
        let mut tray = TrayIconBuilder::with_id("licash")
            .tooltip("Licash")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(
                |app: &tauri::AppHandle, event: MenuEvent| match event.id().as_ref() {
                    "open" => show_main(app),
                    "quit" => quit_from_tray(app),
                    _ => {}
                },
            )
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    show_main(tray.app_handle());
                }
            });
        if let Some(icon) = app.default_window_icon() {
            tray = tray.icon(icon.clone());
        }
        tray.build(app)?;
        Ok(())
    }));
    match built {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            eprintln!("no tray icon, closing the window quits: {e}");
            false
        }
        Err(_) => {
            eprintln!(
                "no tray icon (is libayatana-appindicator installed?), closing the window quits"
            );
            false
        }
    }
}

/// The most characters of a notification's title and of its body.
const TITLE_LIMIT: usize = 60;
const BODY_LIMIT: usize = 140;

/// `text` on one line, of at most `limit` characters, with `…` if cut.
fn clipped(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit {
        return line;
    }
    let kept: String = line.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// An operating system notification of `title` and `body`, only while the
/// main window is not the one in focus: what is told on screen otherwise.
/// The view's one use of the notification plugin, which it cannot call by
/// itself: no capability gives it the plugin's own commands.
#[tauri::command]
fn notify(app: tauri::AppHandle, title: String, body: String) {
    use tauri_plugin_notification::NotificationExt;
    let focused = app
        .get_webview_window("main")
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    if focused {
        return;
    }
    let shown = app
        .notification()
        .builder()
        .title(clipped(&title, TITLE_LIMIT))
        .body(clipped(&body, BODY_LIMIT))
        .show();
    if let Err(e) = shown {
        eprintln!("a notification was not shown: {e}");
    }
}

/// Whether `url` is the app's own origin: how the view is served, `tauri://`
/// on Linux and macOS, `http(s)://tauri.localhost` on Windows.
fn is_app_origin(url: &Url) -> bool {
    matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    )
}

/// What the web view is told to a permission `kind` asked by the page at
/// `origin` (None if unknown): allowed for the camera of the app's own page,
/// denied for all else, explicitly (the web view's own default is to ask
/// the user, or on macOS to grant). The wallet reads QR codes with a
/// video-only `getUserMedia`; the web view asks audio and video apart (wry
/// splits a request for both into Microphone and Camera, any denial
/// denying the whole), so a request for sound is refused as Microphone.
fn permission_answer(kind: PermissionKind, origin: Option<&Url>) -> PermissionResponse {
    match kind {
        PermissionKind::Camera if origin.is_some_and(is_app_origin) => PermissionResponse::Allow,
        _ => PermissionResponse::Deny,
    }
}

/// Whether `url` may be opened in the user's browser: an `https:` address
/// with a host and no credentials, outside the app's own origin. Nothing
/// else (`http:`, `file:`, `data:`, `javascript:`, custom schemes) ever
/// reaches the operating system's opener.
fn is_openable_link(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && !is_app_origin(url)
}

/// The operating system's browser opens `url` if it is an openable link:
/// what a "View onchain" link (a new-window request from the page, which
/// needs a user's click to be allowed by the web view) comes to.
fn open_in_browser(url: &Url) {
    if !is_openable_link(url) {
        eprintln!("refused to open a link outside https");
        return;
    }
    if let Err(e) = open::that_detached(url.as_str()) {
        eprintln!("a link was not opened: {e}");
    }
}

/// Whether `url` is a `blob:` URL the app's own page made, `blob:<origin>/<id>`.
fn is_own_blob(url: &Url) -> bool {
    url.scheme() == "blob" && Url::parse(url.path()).is_ok_and(|inner| is_app_origin(&inner))
}

/// The most characters of a saved file's name kept.
const NAME_LIMIT: usize = 120;

/// What a file name the view suggested is kept as: its last path part,
/// without characters a file system refuses (Windows' set, the strictest),
/// never empty, never a Windows device name, never hidden.
fn sanitize_name(suggested: &str) -> String {
    let last = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let cleaned: String = cleaned.chars().take(NAME_LIMIT).collect();
    let stem = cleaned.split('.').next().unwrap_or_default().to_uppercase();
    let device = matches!(stem.trim_end(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.len() == 1 && n != "0")
        });
    match cleaned.trim() {
        "" => "licash-download".to_owned(),
        name if device => format!("_{name}"),
        name => name.to_owned(),
    }
}

/// `dir/name`, or `dir/stem (1).ext`, `dir/stem (2).ext`... for the first
/// that `taken` says is not there yet: a saved file is never overwritten.
fn free_path(dir: &Path, name: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|path| !taken(path))
        .expect("a free name")
}

/// Where a download goes: the user's Downloads directory, else their home.
fn downloads_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    let paths = app.path();
    let dir = paths.download_dir().or_else(|_| paths.home_dir()).ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The main window, made here (`create: false` in tauri.conf.json) to carry
/// two guards: it never leaves the app's own origin, and the only thing it
/// saves is a blob it made, to Downloads. A link that asks for a new window
/// (`target=_blank`, `window.open`) is never shown in one: an `https:`
/// address opens in the system browser, any other is dropped. Hidden at first
/// (`visible` false) for a launch at login, which starts in the tray.
fn open_window(app: &tauri::App, visible: bool) -> tauri::Result<()> {
    let handle = app.handle().clone();
    let window =
        tauri::WebviewWindowBuilder::from_config(app.handle(), &app.config().app.windows[0])?
            .visible(visible)
            .on_navigation(is_app_origin)
            .on_permission_request(|webview, kind| {
                permission_answer(kind, webview.url().ok().as_ref())
            })
            .on_new_window(|url, _| {
                open_in_browser(&url);
                tauri::webview::NewWindowResponse::Deny
            })
            .on_download(move |_, event| match event {
                DownloadEvent::Requested { url, destination } => {
                    if !is_own_blob(&url) {
                        eprintln!("refused a download from outside the app");
                        return false;
                    }
                    let Some(dir) = downloads_dir(&handle) else {
                        eprintln!("refused a download: no Downloads directory");
                        return false;
                    };
                    let suggested = destination.file_name().map(|n| n.to_string_lossy());
                    let name = sanitize_name(suggested.as_deref().unwrap_or_default());
                    *destination = free_path(&dir, &name, |p| p.exists());
                    eprintln!("saving a download to {}", destination.display());
                    true
                }
                DownloadEvent::Finished { path, success, .. } => {
                    match (success, path) {
                        (true, Some(path)) => eprintln!("saved {}", path.display()),
                        (true, None) => eprintln!("saved a download"),
                        (false, _) => eprintln!("a download failed"),
                    }
                    true
                }
                _ => true,
            })
            .build()?;
    allow_media_stream(&window)?;
    Ok(())
}

/// On Linux, switch on WebKitGTK's media stream support (`getUserMedia`),
/// which it may have off; who may use the camera is `permission_answer`'s.
#[cfg(target_os = "linux")]
fn allow_media_stream(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use webkit2gtk::{SettingsExt, WebViewExt};
    window.with_webview(|webview| {
        if let Some(settings) = webview.inner().settings() {
            settings.set_enable_media_stream(true);
        }
    })
}

#[cfg(not(target_os = "linux"))]
fn allow_media_stream(_window: &tauri::WebviewWindow) -> tauri::Result<()> {
    Ok(())
}

/// Where the app's `tracing` output goes: the standard error, and the host's
/// log ([`Log`]), which keeps it for Settings and caps its file.
struct Tee(Arc<Log>);

impl std::io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        self.0.record(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

/// Log to `log` and the standard error from now on, at the level
/// `RUST_LOG` says, `info` if none.
fn start_logging(log: Arc<Log>) {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_ansi(false)
        .with_writer(move || Tee(log.clone()))
        .init();
}

fn main() {
    tauri::Builder::default()
        // First, so a second launch (a link opened while the wallet runs) is handed to this one,
        // which one directory's lock would refuse otherwise: its link goes to the deep-link plugin
        // (the `deep-link` feature), and its window is shown.
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            if let Some(file) = file_of_args(&args, Path::new(&cwd)) {
                keep_file(app, file);
            }
            show_main(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_deep_link::init())
        .manage(Links::default())
        .manage(Files::default())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(KeepOpen::default())
        // A close asked hides the window to the tray while the app watches closed; else, while a
        // forced close needs the app open, it is held back and the view asked to confirm it
        // (`quit`).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                on_close_requested(window, api);
            }
        })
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
            let log = Arc::new(Log::in_dir(&dir));
            start_logging(log.clone());
            let host = Host::with_log(dir.clone(), told, log).map_err(|e| {
                let message = e["message"].as_str().unwrap_or("the wallet");
                std::io::Error::other(message.to_owned())
            })?;
            host.run();
            app.manage(host);
            let tray = make_tray(app);
            app.manage(Background::new(Prefs::in_dir(&dir), tray));
            // A launch at login starts in the tray, the window hidden.
            open_window(app, !background::starts_hidden(std::env::args(), tray))?;
            // Links: those the app was opened with, and those that come while it runs.
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let links = app.handle().clone();
                app.deep_link()
                    .on_open_url(move |event| keep_link(&links, &event.urls()));
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    keep_link(app.handle(), &urls);
                }
            }
            // Files: the one the app was opened with (a path in its arguments on Linux and
            // Windows), and those macOS hands it, as the link's `file:` URLs.
            {
                let cwd = std::env::current_dir().unwrap_or_default();
                let args: Vec<String> = std::env::args().collect();
                if let Some(file) = file_of_args(&args, &cwd) {
                    keep_file(app.handle(), file);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            call,
            notify,
            keep_open,
            quit,
            choose_folder,
            take_link,
            take_file,
            links_state,
            register_links,
            background,
            set_keep_watching,
            set_autostart
        ])
        .build(tauri::generate_context!())
        .expect("the Licash window")
        .run(|app, event| {
            // A click on the Dock icon shows the window again, as macOS apps do.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main(app);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn only_our_schemes_are_links_and_the_last_is_taken() {
        let urls = |list: &[&str]| list.iter().map(|u| url(u)).collect::<Vec<_>>();
        assert_eq!(link_of(&urls(&[])), None);
        assert_eq!(
            link_of(&urls(&[
                "bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh?amount=0.001"
            ])),
            Some("bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh?amount=0.001".to_owned())
        );
        assert_eq!(
            link_of(&urls(&["lightning:lnbc1u1p"])),
            Some("lightning:lnbc1u1p".to_owned())
        );
        assert_eq!(
            link_of(&urls(&["licash:licash1qabc"])),
            Some("licash:licash1qabc".to_owned())
        );
        // What is not ours is not a link, and the newest ours wins.
        assert_eq!(
            link_of(&urls(&[
                "https://example.com/",
                "file:///etc/passwd",
                "javascript:alert(1)"
            ])),
            None
        );
        assert_eq!(
            link_of(&urls(&[
                "licash:licash1qold",
                "https://example.com/",
                "bitcoin:bc1qnew"
            ])),
            Some("bitcoin:bc1qnew".to_owned())
        );
    }

    /// An empty folder of this test's own, made afresh in the system's temporary one.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("licash-app-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_payment_file_is_found_among_a_launchs_arguments_and_nothing_else() {
        let dir = scratch("args");
        std::fs::write(dir.join("pay.licash"), b"{}").unwrap();
        std::fs::write(dir.join("LATER.LICASH"), b"{}").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::create_dir(dir.join("folder.licash")).unwrap();
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let cwd = dir.as_path();
        // The first argument is the program, whatever it is named.
        assert_eq!(file_of_args(&args(&["pay.licash"]), cwd), None);
        assert_eq!(
            file_of_args(&args(&["licash", "pay.licash"]), cwd),
            Some(cwd.join("pay.licash"))
        );
        // Several: the last. The extension's case does not matter.
        assert_eq!(
            file_of_args(&args(&["licash", "pay.licash", "LATER.LICASH"]), cwd),
            Some(cwd.join("LATER.LICASH"))
        );
        // Not another name, a folder, a missing file, an option, a link.
        assert_eq!(file_of_args(&args(&["licash", "notes.txt"]), cwd), None);
        assert_eq!(file_of_args(&args(&["licash", "folder.licash"]), cwd), None);
        assert_eq!(file_of_args(&args(&["licash", "gone.licash"]), cwd), None);
        assert_eq!(file_of_args(&args(&["licash", "--pay.licash"]), cwd), None);
        assert_eq!(file_of_args(&args(&["licash", "bitcoin:bc1q"]), cwd), None);
        // An absolute path is itself, wherever the launch was.
        let absolute = cwd.join("pay.licash").display().to_string();
        assert_eq!(
            file_of_args(&args(&["licash", &absolute]), Path::new("/")),
            Some(cwd.join("pay.licash"))
        );
    }

    #[test]
    fn a_payment_file_is_found_among_the_urls_macos_hands_over() {
        let dir = scratch("urls");
        let file = dir.join("pay.licash");
        std::fs::write(&file, b"{}").unwrap();
        let file_url = Url::from_file_path(&file).unwrap();
        assert_eq!(
            file_of_urls(std::slice::from_ref(&file_url)),
            Some(file.clone())
        );
        assert_eq!(
            file_of_urls(&[url("bitcoin:bc1qnew"), file_url.clone()]),
            Some(file)
        );
        assert_eq!(file_of_urls(&[url("bitcoin:bc1qnew")]), None);
        let other = dir.join("notes.txt");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(file_of_urls(&[Url::from_file_path(other).unwrap()]), None);
    }

    #[test]
    fn the_file_types_are_those_the_installers_register() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let associations = config["bundle"]["fileAssociations"]
            .as_array()
            .expect("the file associations are in tauri.conf.json");
        assert_eq!(associations.len(), 1);
        assert_eq!(associations[0]["ext"], serde_json::json!([PAYMENT_EXT]));
        assert_eq!(associations[0]["role"], "Viewer");
    }

    #[test]
    fn the_schemes_are_those_the_installers_register() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let schemes: Vec<&str> = config["plugins"]["deep-link"]["desktop"]["schemes"]
            .as_array()
            .expect("the deep-link schemes are in tauri.conf.json")
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        assert_eq!(schemes, LINK_SCHEMES);
    }

    #[test]
    fn closing_is_asked_about_only_once_the_view_says_so() {
        let keep = KeepOpen::default();
        assert!(!keep.is_on());
        keep.set(true);
        assert!(keep.is_on());
        keep.set(false);
        assert!(!keep.is_on());
    }

    #[test]
    fn only_the_apps_own_blobs_and_pages_are_allowed() {
        assert!(is_app_origin(&url("tauri://localhost/index.html")));
        assert!(is_app_origin(&url("http://tauri.localhost/")));
        assert!(is_app_origin(&url("https://tauri.localhost/")));
        assert!(!is_app_origin(&url("https://example.com/")));
        assert!(!is_app_origin(&url("http://localhost:1420/")));
        assert!(!is_app_origin(&url("file:///etc/passwd")));

        assert!(is_own_blob(&url("blob:tauri://localhost/0a1b-2c")));
        assert!(is_own_blob(&url("blob:http://tauri.localhost/0a1b-2c")));
        assert!(!is_own_blob(&url("blob:https://example.com/0a1b-2c")));
        assert!(!is_own_blob(&url("https://example.com/file")));
        assert!(!is_own_blob(&url("tauri://localhost/file")));
        assert!(!is_own_blob(&url("blob:null/0a1b-2c")));
    }

    #[test]
    fn only_the_camera_of_the_apps_own_page_is_allowed() {
        use PermissionKind::*;
        let own = [
            url("tauri://localhost/index.html"),
            url("http://tauri.localhost/"),
            url("https://tauri.localhost/"),
        ];
        for origin in &own {
            assert_eq!(
                permission_answer(Camera, Some(origin)),
                PermissionResponse::Allow
            );
            for kind in [
                Microphone,
                Geolocation,
                Notifications,
                ClipboardRead,
                DisplayCapture,
                Midi,
                Sensors,
                MediaKeySystemAccess,
                LocalFonts,
                WindowManagement,
                PointerLock,
                AutomaticDownloads,
                FileSystemAccess,
                Autoplay,
                Other,
            ] {
                assert_eq!(
                    permission_answer(kind, Some(origin)),
                    PermissionResponse::Deny
                );
            }
        }
        for origin in [
            Some(url("https://example.com/")),
            Some(url("http://localhost:1420/")),
            Some(url("file:///etc/passwd")),
            None,
        ] {
            assert_eq!(
                permission_answer(Camera, origin.as_ref()),
                PermissionResponse::Deny
            );
        }
    }

    #[test]
    fn only_plain_https_links_outside_the_app_are_opened() {
        assert!(is_openable_link(&url(
            "https://explorer.example.org/tx/abc"
        )));
        assert!(is_openable_link(&url("https://example.com:8443/a?b=c#d")));
        assert!(!is_openable_link(&url("http://example.com/")));
        assert!(!is_openable_link(&url("file:///etc/passwd")));
        assert!(!is_openable_link(&url("data:text/html,hi")));
        assert!(!is_openable_link(&url("javascript:alert(1)")));
        assert!(!is_openable_link(&url("ftp://example.com/")));
        assert!(!is_openable_link(&url("mailto:a@example.com")));
        assert!(!is_openable_link(&url("blob:https://example.com/0a1b")));
        assert!(!is_openable_link(&url("tauri://localhost/")));
        assert!(!is_openable_link(&url("https://tauri.localhost/")));
        assert!(!is_openable_link(&url("http://tauri.localhost/")));
        assert!(!is_openable_link(&url("https://user@example.com/")));
        assert!(!is_openable_link(&url("https://user:pw@example.com/")));
        assert!(!is_openable_link(&url("https://:pw@example.com/")));
    }

    #[test]
    fn a_suggested_name_is_made_safe() {
        assert_eq!(sanitize_name("licash-backup.json"), "licash-backup.json");
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("C:\\Users\\me\\a.txt"), "a.txt");
        assert_eq!(sanitize_name("a<b>:c|d?.txt"), "a_b__c_d_.txt");
        assert_eq!(sanitize_name(".bashrc"), "bashrc");
        assert_eq!(sanitize_name("name. . "), "name");
        assert_eq!(sanitize_name(""), "licash-download");
        assert_eq!(sanitize_name(".."), "licash-download");
        assert_eq!(sanitize_name("a/"), "licash-download");
        assert_eq!(sanitize_name("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_name("COM1"), "_COM1");
        assert_eq!(sanitize_name("console.txt"), "console.txt");
        assert_eq!(sanitize_name("tab\there\n.txt"), "tab_here_.txt");
        assert_eq!(sanitize_name(&"x".repeat(500)).chars().count(), NAME_LIMIT);
    }

    #[test]
    fn a_notification_is_one_short_line() {
        assert_eq!(clipped("Received 1,000 sat", 60), "Received 1,000 sat");
        assert_eq!(clipped("a\n  b\tc", 60), "a b c");
        assert_eq!(clipped("", 60), "");
        let long = clipped(&"word ".repeat(100), 20);
        assert!(long.chars().count() <= 20 && long.ends_with('…'));
    }

    #[test]
    fn a_saved_file_is_never_overwritten() {
        let dir = Path::new("/d");
        let taken =
            |names: &'static [&'static str]| move |p: &Path| names.iter().any(|n| p == dir.join(n));
        assert_eq!(free_path(dir, "a.json", taken(&[])), dir.join("a.json"));
        assert_eq!(
            free_path(dir, "a.json", taken(&["a.json"])),
            dir.join("a (1).json")
        );
        assert_eq!(
            free_path(dir, "a.json", taken(&["a.json", "a (1).json"])),
            dir.join("a (2).json")
        );
        assert_eq!(
            free_path(dir, "a.tar.gz", taken(&["a.tar.gz"])),
            dir.join("a.tar (1).gz")
        );
        assert_eq!(
            free_path(dir, "noext", taken(&["noext"])),
            dir.join("noext (1)")
        );
        assert_eq!(
            free_path(dir, "bashrc", taken(&["bashrc"])),
            dir.join("bashrc (1)")
        );
    }
}
