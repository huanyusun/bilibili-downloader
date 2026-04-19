mod server;

use std::sync::Mutex;

use tauri::{Manager, RunEvent};

struct ServerProcess(Mutex<Option<tauri::async_runtime::JoinHandle<()>>>);

fn main() {
    tauri::Builder::default()
        .manage(ServerProcess(Mutex::new(None)))
        .setup(|app| {
            server::ensure_local_server(app.handle(), &app.state())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build tauri app")
        .run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                server::stop_local_server(app.app_handle(), &app.state());
            }
        });
}
