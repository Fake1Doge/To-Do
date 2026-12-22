use crate::models::{due_reminders, format_notification_text, Priority, TodoItem, TodoStore};
use crate::storage;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Notification, NotificationOptions, NotificationPermission, ServiceWorkerRegistration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermState {
    Unsupported,
    Default,
    Granted,
    Denied,
}

fn android_bridge() -> Option<JsValue> {
    let window = web_sys::window()?;
    let val = js_sys::Reflect::get(&window, &JsValue::from_str("AndroidNotify")).ok()?;
    if val.is_undefined() || val.is_null() {
        None
    } else {
        Some(val)
    }
}

pub fn is_native_android() -> bool {
    android_bridge().is_some()
}

fn call_bridge(method: &str, args: &[JsValue]) -> Option<JsValue> {
    let bridge = android_bridge()?;
    let func_val = js_sys::Reflect::get(&bridge, &JsValue::from_str(method)).ok()?;
    let func: js_sys::Function = func_val.dyn_into().ok()?;
    let arr = js_sys::Array::new();
    for arg in args {
        arr.push(arg);
    }
    func.apply(&bridge, &arr).ok()
}

pub fn sync_native_tasks(store: &TodoStore) {
    if !is_native_android() {
        return;
    }
    if let Ok(json) = serde_json::to_string(store) {
        let _ = call_bridge("syncTasks", &[JsValue::from_str(&json)]);
    }
}

fn notification_supported() -> bool {
    if is_native_android() {
        return true;
    }
    let Some(window) = web_sys::window() else {
        return false;
    };
    js_sys::Reflect::has(&window, &JsValue::from_str("Notification")).unwrap_or(false)
}

pub fn permission_state() -> PermState {
    if is_native_android() {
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
    if is_native_android() {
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

pub fn notification_icon_for(priority: Option<Priority>, days_left: i64) -> &'static str {
    if days_left < 0 || priority == Some(Priority::High) {
        "./icon-high.png"
    } else if priority == Some(Priority::Medium) {
        "./icon-med.png"
    } else if priority == Some(Priority::Low) {
        "./icon-low.png"
    } else {
        "./icon-info.png"
    }
}

pub async fn send_os_notification(
    title: &str,
    body: &str,
    tag: &str,
    icon: &str,
) -> Result<(), String> {
    if is_native_android() {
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
            Err("Android notification failed".into())
        };
    }

    if permission_state() != PermState::Granted {
        return Err("Notification permission not granted".into());
    }

    let opts = NotificationOptions::new();
    opts.set_body(body);
    opts.set_tag(tag);
    opts.set_icon(icon);

    // Prefer ServiceWorkerRegistration.showNotification (works on Android, iOS PWA, and desktop).
    if let Some(window) = web_sys::window() {
        let sw = window.navigator().service_worker();
        let reg_promise = sw.get_registration();
        if let Ok(reg_val) = JsFuture::from(reg_promise).await {
            if let Ok(reg) = reg_val.dyn_into::<ServiceWorkerRegistration>() {
                if let Ok(show_promise) = reg.show_notification_with_options(title, &opts) {
                    if JsFuture::from(show_promise).await.is_ok() {
                        return Ok(());
                    }
                }
            }
        }
    }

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
        let icon = notification_icon_for(entry.item.priority, entry.days_left);

        if send_os_notification(&title, &body, &tag, icon).await.is_ok() {
            notified.insert(dedup_key);
            sent += 1;
        }
    }

    if sent > 0 {
        storage::save_notified_keys(&today, &notified);
    }

    sent
}
