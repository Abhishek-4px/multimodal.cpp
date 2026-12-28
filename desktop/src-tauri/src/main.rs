//! Multimodal.cpp as a desktop app: one window that starts `multimodal serve` on this computer and shows its page.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window behind the app

mod engine;
mod track;

use std::sync::{mpsc, Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::menu::{CheckMenuItem, CheckMenuItemBuilder, SubmenuBuilder};
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};

/// What the app's own page shows until the server's page takes its place.
#[derive(Default)]
struct View {
    status: String,
    progress: Option<f64>,
    error: Option<String>,
    notice: bool,
}

enum Answer {
    Notice,
    Retry,
}

struct Shared {
    view: Mutex<View>,
    settings: Arc<Mutex<track::Settings>>,
    answers: mpsc::Sender<Answer>,
    engine: engine::Owned,
}

#[tauri::command]
fn view(shared: State<Arc<Shared>>) -> Value {
    let view = shared.view.lock().unwrap();
    json!({"status": view.status, "progress": view.progress, "error": view.error, "notice": view.notice})
}

/// The answer to the first-run notice.
#[tauri::command]
fn consent(app: AppHandle, shared: State<Arc<Shared>>, allow: bool) {
    let _ = app.state::<CheckMenuItem<Wry>>().set_checked(allow);
    {
        let mut settings = shared.settings.lock().unwrap();
        (settings.notice_seen, settings.telemetry) = (true, allow);
        settings.save();
    }
    shared.view.lock().unwrap().notice = false;
    let _ = shared.answers.send(Answer::Notice);
}

#[tauri::command]
fn retry(shared: State<Arc<Shared>>) {
    shared.view.lock().unwrap().error = None;
    let _ = shared.answers.send(Answer::Retry);
}

fn status(shared: &Shared, status: impl Into<String>, progress: Option<f64>) {
    let status = status.into();
    #[cfg(feature = "e2e")]
    eprintln!("status: {status}");
    let mut view = shared.view.lock().unwrap();
    (view.status, view.progress) = (status, progress);
}

/// A server's port, and the version and seconds of the engine install if it took one.
type Ready = (u16, Option<(Option<String>, u64)>);

fn prepare(shared: &Shared, folder: &std::path::Path, reinstall: bool) -> Result<Ready, engine::Failure> {
    status(shared, "Starting…", None);
    let port = match engine::port() {
        engine::Port::Running(port) => return Ok((port, None)),
        engine::Port::Free(port) => port,
    };
    let mut installed = None;
    let engine = match engine::find().filter(|_| !reinstall) {
        Some(engine) => engine,
        None => {
            status(shared, "Installing the engine", None);
            let started = Instant::now();
            engine::install(&shared.engine, folder, &|line, progress| status(shared, line, progress))?;
            let engine = engine::find().ok_or("The installer finished, but multimodal was not found.".to_string())?;
            installed = Some((engine::version(&engine), started.elapsed().as_secs()));
            engine
        }
    };
    status(shared, "Starting the engine", None);
    engine::serve(&shared.engine, &engine, port, &folder.join("server.log"))?;
    Ok((port, installed))
}

fn run(window: WebviewWindow, shared: Arc<Shared>, folder: std::path::PathBuf, answers: mpsc::Receiver<Answer>) {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
    let tracker = track::Tracker::new(shared.settings.clone());
    let (mut reinstall, mut opened) = (false, false);
    let (base, installed) = loop {
        let ready = prepare(&shared, &folder, reinstall);
        let base = ready.as_ref().ok().map(|(port, _)| format!("http://127.0.0.1:{port}"));
        if !std::mem::replace(&mut opened, true) {
            let system = base.as_deref().map(|base| track::get_json(base, "/v1/system"));
            tracker.send("app_opened", system.as_ref().map_or_else(|| json!({}), track::hardware));
        }
        match ready {
            Ok((_, installed)) => break (base.unwrap_or_default(), installed),
            Err(failure) => {
                eprintln!("failed: {}", failure.message);
                reinstall = failure.reinstall;
                status(&shared, "Something went wrong", None);
                shared.view.lock().unwrap().error = Some(failure.message);
                while !matches!(answers.recv(), Ok(Answer::Retry)) {}
            }
        }
    };
    if let Some((version, seconds)) = installed {
        let mut properties = track::hardware(&track::get_json(&base, "/v1/system"));
        properties["engine_version"] = json!(version);
        properties["duration_s"] = json!(seconds);
        tracker.send("engine_installed", properties);
    }
    status(&shared, "Ready", None);
    // The first-run notice is answered before the page replaces it.
    while shared.view.lock().unwrap().notice {
        let _ = answers.recv();
    }
    track::watch(base.clone(), since, tracker);
    let shown = tauri::Url::parse(&base).map_err(|error| error.to_string());
    if let Err(error) = shown.and_then(|url| window.navigate(url).map_err(|error| error.to_string())) {
        shared.view.lock().unwrap().error = Some(error);
    }
}

fn main() {
    let app = tauri::Builder::default()
        // A second start shows the first window: two apps would share one server, and one quitting would end it.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .invoke_handler(tauri::generate_handler![view, consent, retry])
        .setup(|app| {
            let folder = app.path().app_data_dir()?;
            std::fs::create_dir_all(&folder)?;
            let settings = track::Settings::load(folder.join("settings.json"));
            let notice = track::token().is_some() && !settings.notice_seen;
            let telemetry = settings.telemetry;
            let (answers, received) = mpsc::channel();
            let shared = Arc::new(Shared {
                view: Mutex::new(View { notice, ..View::default() }),
                settings: Arc::new(Mutex::new(settings)),
                answers,
                engine: engine::Owned::default(),
            });
            app.manage(shared.clone());

            let item = CheckMenuItemBuilder::with_id("telemetry", "Send anonymous usage statistics")
                .checked(telemetry)
                .build(app)?;
            let privacy = SubmenuBuilder::new(app, "Privacy").item(&item).build()?;
            // macOS needs its usual menus for copy and paste to work.
            #[cfg(target_os = "macos")]
            let menu = tauri::menu::Menu::default(app.handle())?;
            #[cfg(not(target_os = "macos"))]
            let menu = tauri::menu::Menu::new(app)?;
            menu.append(&privacy)?;
            app.set_menu(menu)?;
            app.manage(item);
            app.on_menu_event(|app, event| {
                if event.id() != "telemetry" {
                    return;
                }
                if let Ok(on) = app.state::<CheckMenuItem<Wry>>().is_checked() {
                    let shared = app.state::<Arc<Shared>>();
                    let mut settings = shared.settings.lock().unwrap();
                    settings.telemetry = on;
                    settings.save();
                }
            });

            #[allow(unused_mut)]
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Multimodal.cpp")
                .inner_size(1200.0, 800.0)
                .disable_drag_drop_handler() // the page takes dropped files itself
                .on_download(|_, _| true) // saved sound and pictures go to the Downloads folder
                .on_permission_request(|_, kind| match kind {
                    PermissionKind::Microphone => PermissionResponse::Allow,
                    _ => PermissionResponse::Default,
                });
            #[cfg(feature = "e2e")]
            {
                let script = std::env::var("E2E_SCRIPT").ok().and_then(|path| std::fs::read_to_string(path).ok());
                let script = script.unwrap_or_default();
                window = window
                    .on_page_load(move |window, page| {
                        if page.event() == tauri::webview::PageLoadEvent::Finished {
                            let _ = window.eval(script.clone());
                        }
                    })
                    .on_document_title_changed(|_, title| eprintln!("TITLE {title}"));
            }
            let window = window.build()?;
            // WebKitGTK leaves the microphone off unless asked.
            #[cfg(target_os = "linux")]
            window.with_webview(|webview| {
                use webkit2gtk::{SettingsExt, WebViewExt};
                if let Some(settings) = WebViewExt::settings(&webview.inner()) {
                    settings.set_enable_media_stream(true);
                }
            })?;

            std::thread::spawn(move || run(window, shared, folder, received));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("could not start the app");
    app.run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            app.state::<Arc<Shared>>().engine.stop();
        }
    });
}
