pub mod cache;
mod commands;
mod state;
pub mod storage;

use std::sync::Arc;
use std::time::Duration;

use cache::Cache;
use state::AppState;
use storage::{Storage, StoragePaths};
use tauri::{Manager, RunEvent, WindowEvent};

pub fn run() {
    let app_state = Arc::new(AppState::new());
    app_state.start_background_worker();
    let setup_state = Arc::clone(&app_state);

    let app = tauri::Builder::default()
        .manage(Arc::clone(&app_state))
        .invoke_handler(tauri::generate_handler![
            commands::get_app_status,
            commands::connect_github,
            commands::get_cache_snapshot,
            commands::get_config,
            commands::save_config,
            commands::get_ui_state,
            commands::save_ui_state
        ])
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::CloseRequested { .. }) {
                if let Some(state) = window.try_state::<Arc<AppState>>() {
                    state.inner().shutdown();
                }
            }
        })
        .setup(move |app| {
            match app.path().app_cache_dir() {
                Ok(cache_dir) => {
                    let cache_path = cache_dir.join("cache.sqlite3");
                    match Cache::open(&cache_path) {
                        Ok(cache) => setup_state.attach_cache(Arc::new(cache)),
                        Err(error) => {
                            eprintln!("local cache unavailable: {error}");
                            setup_state.set_cache_error(error.to_string());
                        }
                    }
                }
                Err(error) => {
                    eprintln!("local cache directory unavailable: {error}");
                    setup_state.set_cache_error(format!(
                        "could not resolve the local cache directory: {error}"
                    ));
                }
            }
            let paths =
                StoragePaths::new(app.path().app_config_dir()?, app.path().app_cache_dir()?);
            app.manage(Arc::new(Storage::new(paths)));

            let smoke_delay =
                smoke_exit_delay(std::env::var("GITHUB_WIDGET_SMOKE_EXIT_MS").ok().as_deref());

            if let Some(delay) = smoke_delay {
                let window_ready = app.get_webview_window("main").is_some();
                println!("smoke: main window created: {window_ready}");
                if !window_ready {
                    return Err("main window was not created".into());
                }

                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    handle.exit(0);
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build Tauri application");

    app.run(move |_app_handle, event| match event {
        RunEvent::ExitRequested { .. } | RunEvent::Exit => {
            app_state.shutdown();
        }
        _ => {}
    });
}

fn smoke_exit_delay(raw: Option<&str>) -> Option<Duration> {
    raw?.parse::<u64>().ok().map(Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_exit_delay_parses_only_valid_milliseconds() {
        assert_eq!(
            smoke_exit_delay(Some("1500")),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(smoke_exit_delay(Some("not-a-number")), None);
        assert_eq!(smoke_exit_delay(None), None);
    }
}
