mod desktop;
mod preflight;

use anyhow::{Result, anyhow, ensure};
use desktop::{Desktop, Destination};
use serde::Deserialize;
use serde_json::Value;
use std::{net::Ipv4Addr, path::PathBuf, sync::Mutex};
use tauri::{AppHandle, DragDropEvent, Manager, WebviewEvent, WindowEvent, async_runtime};
use tauri_plugin_dialog::DialogExt;

type Client = Mutex<Option<Desktop>>;
type Reply<T = ()> = Result<T, String>;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Reply<T> {
    async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

async fn with_desktop<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&mut Desktop) -> Result<T> + Send + 'static,
) -> Reply<T> {
    blocking(move || {
        let state = app.state::<Client>();
        let mut client = state
            .lock()
            .map_err(|_| anyhow!("服务状态异常，请重启应用"))?;
        if client.is_none() {
            let path = app.path();
            *client = Some(Desktop::new(
                path.app_config_dir()?,
                path.app_data_dir()?,
                path.download_dir()?,
                pikasync::addresses(),
            )?);
        }
        work(client.as_mut().ok_or_else(|| anyhow!("服务尚未初始化"))?)
    })
    .await
}

#[tauri::command]
fn updater_configured(app: AppHandle) -> bool {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|value| value.get("pubkey"))
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty())
}

#[tauri::command]
async fn get_state(app: AppHandle, revision: Option<u64>) -> Reply<Value> {
    with_desktop(app, move |d| Ok(d.status(revision))).await
}

#[tauri::command]
async fn refresh_interfaces(app: AppHandle) -> Reply {
    with_desktop(app, Desktop::refresh).await
}

#[tauri::command]
async fn configure(app: AppHandle, device_name: Option<String>, ip: Option<Ipv4Addr>) -> Reply {
    with_desktop(app, move |d| d.configure(device_name, ip)).await
}

#[tauri::command]
async fn change_receive_dir(app: AppHandle) -> Reply {
    let dialog = app.dialog().file();
    let selected = blocking(move || Ok(dialog.blocking_pick_folder())).await?;
    if let Some(folder) = selected {
        with_desktop(app, move |d| d.change_dir(folder.into_path()?)).await?;
    }
    Ok(())
}

#[tauri::command]
async fn open_receive_dir(app: AppHandle) -> Reply {
    with_desktop(app, |d| {
        tauri_plugin_opener::open_path(d.receive_dir()?, None::<&str>)?;
        Ok(())
    })
    .await
}

#[tauri::command]
async fn refresh_qr(app: AppHandle) -> Reply {
    with_desktop(app, |d| d.service()?.refresh_qr()).await
}

#[tauri::command]
async fn approve(app: AppHandle, code: String, bidirectional: bool) -> Reply {
    with_desktop(app, move |d| {
        d.service()?.approve(&code, true, bidirectional)
    })
    .await
}

#[tauri::command]
async fn reject(app: AppHandle, code: String) -> Reply {
    with_desktop(app, move |d| d.service()?.reject(&code)).await
}

#[tauri::command]
async fn disconnect(app: AppHandle) -> Reply {
    with_desktop(app, |d| d.service()?.disconnect()).await
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Selection {
    Files,
    Folders,
    Drop(Vec<PathBuf>),
}

type Dropped = Mutex<Vec<PathBuf>>;

fn capture_drop(app: &AppHandle, event: &DragDropEvent) {
    if let DragDropEvent::Drop { paths, .. } = event
        && let Ok(mut last) = app.state::<Dropped>().lock()
    {
        last.clone_from(paths);
    }
}

#[tauri::command]
async fn add_files(app: AppHandle, destination: Destination, selection: Selection) -> Reply {
    let picker = app.clone();
    let paths = blocking(move || {
        let picked = match selection {
            Selection::Files => picker.dialog().file().blocking_pick_files(),
            Selection::Folders => picker.dialog().file().blocking_pick_folders(),
            Selection::Drop(paths) => {
                // 只接受原生事件交付的这一批路径，网页不能自行构造任意本机路径。
                let slot = picker.state::<Dropped>();
                let mut last = slot.lock().map_err(|_| anyhow!("拖放状态异常"))?;
                ensure!(*last == paths, "拖放已过期，请重新拖入");
                return Ok(std::mem::take(&mut *last));
            }
        };
        picked
            .unwrap_or_default()
            .into_iter()
            .map(|file| Ok(file.into_path()?))
            .collect()
    })
    .await?;
    if paths.is_empty() {
        return Ok(());
    }
    let (items, revision) = with_desktop(app.clone(), move |d| {
        Ok((d.list(destination).items.clone(), d.revision))
    })
    .await?;
    let list = blocking(move || Ok(preflight::scan(items, paths))).await?;
    with_desktop(app, move |d| d.replace(destination, list, revision)).await
}

#[tauri::command]
async fn remove_files(app: AppHandle, destination: Destination, name: Option<String>) -> Reply {
    with_desktop(app, move |d| d.remove(destination, name)).await
}

#[tauri::command]
async fn send_files(
    app: AppHandle,
    address: String,
    fingerprint: String,
    disconnect_code: Option<String>,
) -> Reply {
    with_desktop(app, move |d| d.send(address, fingerprint, disconnect_code)).await
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Client::default())
        .manage(Dropped::default())
        .setup(|app| {
            let handle = app.handle().clone();
            async_runtime::spawn(async move {
                if let Err(err) = with_desktop(handle.clone(), |_| Ok(())).await {
                    eprintln!("初始化失败，等待重试：{err}");
                }
                #[cfg(target_os = "macos")]
                {
                    use tokio::signal::unix::{SignalKind, signal};
                    if let Ok(mut stop) = signal(SignalKind::terminate()) {
                        stop.recv().await;
                        handle.exit(0);
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(drop) = event {
                capture_drop(window.app_handle(), drop);
            }
        })
        .on_webview_event(|webview, event| {
            if let WebviewEvent::DragDrop(drop) = event {
                capture_drop(webview.app_handle(), drop);
            }
        })
        .invoke_handler(tauri::generate_handler![
            updater_configured,
            get_state,
            refresh_interfaces,
            configure,
            change_receive_dir,
            open_receive_dir,
            refresh_qr,
            approve,
            reject,
            disconnect,
            add_files,
            remove_files,
            send_files,
        ])
        .build(tauri::generate_context!())
        .expect("PikaSync 初始化失败")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit)
                && let Ok(mut client) = app.state::<Client>().lock()
            {
                client.take();
            }
        });
}
