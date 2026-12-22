use crate::models::{due_reminders, format_notification_text, TodoItem, TodoStore};
use crate::storage;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Notification, NotificationOptions, NotificationPermission};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermState {
    Unsupported,
    Default,
    Granted,
    Denied,
}

fn native_bridge() -> Option<JsValue> {
    let window = web_sys::window()?;
    for name in ["AndroidNotify", "DesktopNotify"] {
        if let Ok(val) = js_sys::Reflect::get(&window, &JsValue::from_str(name)) {
            if !val.is_undefined() && !val.is_null() {
                return Some(val);
            }
        }
    }
    None
}

pub fn is_native_host() -> bool {
    native_bridge().is_some()
}

fn call_bridge(method: &str, args: &[JsValue]) -> Option<JsValue> {
    let bridge = native_bridge()?;
    let func_val = js_sys::Reflect::get(&bridge, &JsValue::from_str(method)).ok()?;
    let func: js_sys::Function = func_val.dyn_into().ok()?;
    let arr = js_sys::Array::new();
    for arg in args {
        arr.push(arg);
    }
    func.apply(&bridge, &arr).ok()
}

pub fn sync_native_tasks(store: &TodoStore) {
    if !is_native_host() {
        return;
    }
    if let Ok(json) = serde_json::to_string(store) {
        let _ = call_bridge("syncTasks", &[JsValue::from_str(&json)]);
    }
}

fn notification_supported() -> bool {
    if is_native_host() {
        return true;
    }
    let Some(window) = web_sys::window() else {
        return false;
    };
    js_sys::Reflect::has(&window, &JsValue::from_str("Notification")).unwrap_or(false)
}

pub fn permission_state() -> PermState {
    if is_native_host() {
        let granted = call_bridge("hasPermission", &[])
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        return if granted {
            PermState::Granted
        } else {
            PermState::Default
        };
    }

    if !notification_supported() {
        return PermState::Unsupported;
    }
    match Notification::permission() {
        NotificationPermission::Granted => PermState::Granted,
        NotificationPermission::Denied => PermState::Denied,
        _ => PermState::Default,
    }
}

pub async fn request_permission() -> PermState {
    if is_native_host() {
        let _ = call_bridge("requestPermission", &[]);
        return permission_state();
    }

    if !notification_supported() {
        return PermState::Unsupported;
    }
    let Ok(promise) = Notification::request_permission() else {
        return permission_state();
    };
    let _ = JsFuture::from(promise).await;
    permission_state()
}

pub async fn send_os_notification(title: &str, body: &str, tag: &str) -> Result<(), String> {
    if is_native_host() {
        if permission_state() != PermState::Granted {
            return Err("Notification permission not granted".into());
        }
        let sent = call_bridge(
            "sendNotification",
            &[
                JsValue::from_str(tag),
                JsValue::from_str(title),
                JsValue::from_str(body),
            ],
        )
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
        return if sent {
            Ok(())
        } else {
            Err("Native notification failed".into())
        };
    }

    if permission_state() != PermState::Granted {
        return Err("Notification permission not granted".into());
    }

    let opts = NotificationOptions::new();
    opts.set_body(body);
    opts.set_tag(tag);

    Notification::new_with_options(title, &opts)
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

pub async fn notify_due_reminders(items: &[TodoItem]) -> usize {
    if !storage::load_notifications_enabled() || permission_state() != PermState::Granted {
        return 0;
    }

    let today = storage::today_ymd();
    let reminders = due_reminders(items, &today);
    if reminders.is_empty() {
        return 0;
    }

    let mut notified = storage::load_notified_keys(&today);
    let mut sent = 0usize;

    for entry in reminders {
        let due_str = entry.item.due_date.as_deref().unwrap_or("");
        let dedup_key = format!("{}:{}:{:?}", entry.item.id, due_str, entry.item.priority);
        if notified.contains(&dedup_key) {
            continue;
        }

        let (title, body) = format_notification_text(
            &entry.item.title,
            entry.days_left,
            due_str,
            entry.item.priority,
            &entry.item.details,
        );
        let tag = format!("todo-{}", entry.item.id);

        if send_os_notification(&title, &body, &tag).await.is_ok() {
            notified.insert(dedup_key);
            sent += 1;
        }
    }

    if sent > 0 {
        storage::save_notified_keys(&today, &notified);
    }

    sent
}
