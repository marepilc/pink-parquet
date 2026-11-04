use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, Window};

mod commands;
mod engine;
mod open_queue;
use engine::{is_supported_path, Engine};
use open_queue::OpenQueue;

#[derive(Default)]
pub struct AppState {
    watchers: Mutex<HashMap<String, RecommendedWatcher>>,
}

// Settings structure
#[derive(Debug, Serialize, Deserialize, Clone)]
struct Settings {
    theme: String,
    #[serde(default = "default_font_family", rename = "fontFamily")]
    font_family: String,
    #[serde(default = "default_font_size", rename = "fontSize")]
    font_size: u32,
}

fn default_font_family() -> String {
    "Iosevka".to_string()
}

fn default_font_size() -> u32 {
    14
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "dark".to_string(),
            font_family: default_font_family(),
            font_size: default_font_size(),
        }
    }
}

// Get settings file path in app data directory
fn get_settings_path(app_handle: tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    // Create directory if it doesn't exist
    fs::create_dir_all(&app_data_dir)
        .map_err(|e| format!("Failed to create app data directory: {}", e))?;

    Ok(app_data_dir.join("settings.json"))
}

// Load settings from file
#[tauri::command]
fn load_settings(app_handle: tauri::AppHandle) -> Result<Settings, String> {
    let settings_path = get_settings_path(app_handle)?;

    if !settings_path.exists() {
        // Return default settings if file doesn't exist
        return Ok(Settings::default());
    }

    let contents = fs::read_to_string(&settings_path)
        .map_err(|e| format!("Failed to read settings file: {}", e))?;

    let settings: Settings =
        serde_json::from_str(&contents).map_err(|e| format!("Failed to parse settings: {}", e))?;

    Ok(settings)
}

// Save settings to file
#[tauri::command]
fn save_settings(app_handle: tauri::AppHandle, settings: Settings) -> Result<(), String> {
    let settings_path = get_settings_path(app_handle)?;

    let json = serde_json::to_string_pretty(&settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;

    fs::write(&settings_path, json).map_err(|e| format!("Failed to write settings file: {}", e))?;

    Ok(())
}

// Window control commands for custom title bar
#[tauri::command]
fn minimize_window(window: Window) {
    window.minimize().unwrap();
}

#[tauri::command]
fn maximize_window(window: Window) {
    window.maximize().unwrap();
}

#[tauri::command]
fn unmaximize_window(window: Window) {
    window.unmaximize().unwrap();
}

#[tauri::command]
fn close_window(window: Window) {
    window.close().unwrap();
}

#[tauri::command]
fn is_maximized(window: Window) -> bool {
    window.is_maximized().unwrap_or(false)
}

#[derive(Clone, Serialize)]
struct FileChanged {
    path: String,
    relation_ids: Vec<String>,
}

#[tauri::command]
fn start_watching(
    state: tauri::State<AppState>,
    app_handle: AppHandle,
    file_path: String,
) -> Result<(), String> {
    let mut watchers = state.watchers.lock().unwrap();

    // Already watching this file
    if watchers.contains_key(&file_path) {
        return Ok(());
    }

    let path = Path::new(&file_path);
    if !path.exists() {
        return Err(format!("File does not exist: {}", file_path));
    }

    let parent = path.parent().ok_or("Could not get parent directory")?;
    let path_to_watch = parent.to_owned();
    let file_path_clone = file_path.clone();
    let file_name = path
        .file_name()
        .ok_or("Could not get file name")?
        .to_os_string();

    let (tx, rx) = std::sync::mpsc::channel();

    let mut watcher = RecommendedWatcher::new(tx, Config::default()).map_err(|e| e.to_string())?;

    watcher
        .watch(&path_to_watch, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;

    watchers.insert(file_path.clone(), watcher);

    std::thread::spawn(move || {
        let engine = app_handle.state::<Arc<Engine>>();
        for res in rx {
            match res {
                Ok(event) => {
                    let matches_path = event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == Some(&file_name));

                    if matches_path && (event.kind.is_modify() || event.kind.is_create()) {
                        let relation_ids = engine.invalidate_path(&file_path_clone);

                        // Small delay to let the file system settle
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        let _ = app_handle.emit(
                            "file-changed",
                            FileChanged {
                                path: file_path_clone.clone(),
                                relation_ids,
                            },
                        );
                    }
                }
                Err(e) => println!("watch error: {:?}", e),
            }
        }
    });

    Ok(())
}

#[tauri::command]
fn stop_watching(state: tauri::State<AppState>, file_path: String) -> Result<(), String> {
    let mut watchers = state.watchers.lock().unwrap();
    if let Some(mut watcher) = watchers.remove(&file_path) {
        let path = Path::new(&file_path);
        if let Some(parent) = path.parent() {
            let _ = watcher.unwatch(parent);
        }
    }
    Ok(())
}

#[tauri::command]
fn engine_version() -> Result<String, String> {
    engine::duckdb_version()
}

#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Passes a file the OS asked us to open to the frontend: as an
/// `open-file` event once it is listening, queued until then.
fn deliver_open_file(app: &AppHandle, path: String) {
    if !is_supported_path(&path) {
        return;
    }
    let queue = app.state::<Mutex<OpenQueue>>();
    let ready = queue.lock().unwrap().push(path);
    if let Some(path) = ready {
        let _ = app.emit("open-file", path);
    }
}

/// Files queued before the frontend was listening; called once on startup.
#[tauri::command]
fn take_open_files(queue: tauri::State<Mutex<OpenQueue>>) -> Vec<String> {
    queue.lock().unwrap().take()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            if let Some(file_path) = args.get(1) {
                deliver_open_file(app, file_path.clone());
            }
        }))
        .setup(|app: &mut tauri::App| {
            let temp_dir = app.path().app_cache_dir()?.join("duckdb_tmp");
            let engine = Engine::new(Some(&temp_dir))?;
            app.manage(Arc::new(engine));

            // Disable window decorations for custom title bar on Windows only
            if let Some(_window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    let _ = _window.set_decorations(false);
                }

                // On macOS and Linux, keep native decorations (system title bar)
                // The titleBarStyle: "Overlay" in tauri.conf.json allows content under the title bar on macOS
            }

            // A file passed on the command line (file association on Windows
            // and Linux) waits in the queue until the frontend takes it.
            if let Some(file_path) = std::env::args().nth(1) {
                deliver_open_file(app.handle(), file_path);
            }
            Ok(())
        })
        .manage(AppState::default())
        .manage(Mutex::new(OpenQueue::default()))
        .invoke_handler(tauri::generate_handler![
            commands::data::open_file,
            commands::data::run_query,
            commands::data::cancel_query,
            commands::data::describe_relation,
            commands::data::rename_relation,
            commands::data::close_relation,
            commands::data::fetch_rows,
            commands::data::count_rows,
            commands::data::relation_stats,
            commands::data::column_histogram,
            commands::data::column_values,
            commands::data::row_detail,
            commands::data::parquet_details,
            commands::data::export_relation,
            commands::data::copy_relation_tsv,
            commands::data::reset_engine,
            load_settings,
            save_settings,
            minimize_window,
            maximize_window,
            unmaximize_window,
            close_window,
            is_maximized,
            read_text_file,
            take_open_files,
            start_watching,
            stop_watching,
            engine_version
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // Handle file opening on macOS/iOS via "Open With" or double-click
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            if let tauri::RunEvent::Opened { urls } = _event {
                for url in urls {
                    if let Ok(path) = url.to_file_path() {
                        deliver_open_file(_app, path.to_string_lossy().to_string());
                    }
                }
            }
        });
}
