#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use include_dir::{include_dir, Dir};
use serde::Deserialize;
use std::path::PathBuf;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use tauri_winrt_notification::{Duration, Sound, Toast};
use wry::{http, WebContext, WebViewBuilder};

static WWW_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/www");

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum IpcMessage {
    Notify {
        #[allow(dead_code)]
        tag: String,
        title: String,
        body: String,
    },
    Sync {
        #[allow(dead_code)]
        todos: String,
    },
}

const INIT_SCRIPT: &str = r#"
(function() {
  window.DesktopNotify = {
    hasPermission: function() { return true; },
    requestPermission: function() {},
    sendNotification: function(tag, title, body) {
      try {
        window.ipc.postMessage(JSON.stringify({
          type: "notify",
          tag: String(tag || ""),
          title: String(title || "To-Do"),
          body: String(body || "")
        }));
        return true;
      } catch (e) {
        return false;
      }
    },
    syncTasks: function(todosJson) {
      try {
        window.ipc.postMessage(JSON.stringify({
          type: "sync",
          todos: String(todosJson || "")
        }));
      } catch (e) {}
    }
  };
})();
"#;

fn mime_type_for(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") || path.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".wasm") {
        "application/wasm"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

fn webview_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("To-Do-Desktop").join("webview");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn show_windows_toast(title: &str, body: &str) {
    let mut toast = Toast::new(Toast::POWERSHELL_APP_ID)
        .title(title)
        .sound(Some(Sound::Default))
        .duration(Duration::Short);

    let mut lines = body.lines();
    if let Some(first) = lines.next() {
        toast = toast.text1(first);
    }
    let rest: Vec<&str> = lines.collect();
    if !rest.is_empty() {
        toast = toast.text2(&rest.join(" "));
    }

    let _ = toast.show();
}

fn main() -> wry::Result<()> {
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("To-Do")
        .with_inner_size(LogicalSize::new(760.0, 820.0))
        .with_min_inner_size(LogicalSize::new(380.0, 520.0))
        .build(&event_loop)
        .expect("failed to build native window");

    let mut web_context = WebContext::new(Some(webview_data_dir()));

    let _webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_initialization_script(INIT_SCRIPT)
        .with_custom_protocol("todo".into(), |_webview_id, request| {
            let raw_path = request.uri().path().trim_start_matches('/');
            let asset_path = if raw_path.is_empty() {
                "index.html"
            } else {
                raw_path
            };

            if let Some(file) = WWW_DIR.get_file(asset_path) {
                http::Response::builder()
                    .status(200)
                    .header(http::header::CONTENT_TYPE, mime_type_for(asset_path))
                    .body(file.contents().to_vec().into())
                    .unwrap()
            } else {
                http::Response::builder()
                    .status(404)
                    .header(http::header::CONTENT_TYPE, "text/plain")
                    .body(b"Not Found".to_vec().into())
                    .unwrap()
            }
        })
        .with_ipc_handler(|req| {
            if let Ok(msg) = serde_json::from_str::<IpcMessage>(req.body()) {
                match msg {
                    IpcMessage::Notify { title, body, .. } => {
                        show_windows_toast(&title, &body);
                    }
                    IpcMessage::Sync { .. } => {}
                }
            }
        })
        .with_url("http://todo.localhost/index.html")
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}
