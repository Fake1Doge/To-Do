use crate::models::{GitHubConfig, TodoStore};

const STORE_KEY: &str = "todo_store_v1";
const CONFIG_KEY: &str = "todo_github_config_v1";
const PENDING_KEY: &str = "todo_pending_sync_v1";
const THEME_KEY: &str = "todo_theme";

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn load_store() -> TodoStore {
    let Some(storage) = local_storage() else {
        return TodoStore::default();
    };
    let Ok(Some(raw)) = storage.get_item(STORE_KEY) else {
        return TodoStore::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_store(store: &TodoStore) {
    if let Some(storage) = local_storage() {
        if let Ok(raw) = serde_json::to_string(store) {
            let _ = storage.set_item(STORE_KEY, &raw);
        }
    }
}

pub fn load_config() -> GitHubConfig {
    let Some(storage) = local_storage() else {
        return GitHubConfig::default();
    };
    let Ok(Some(raw)) = storage.get_item(CONFIG_KEY) else {
        return GitHubConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_config(config: &GitHubConfig) {
    if let Some(storage) = local_storage() {
        if let Ok(raw) = serde_json::to_string(config) {
            let _ = storage.set_item(CONFIG_KEY, &raw);
        }
    }
}

pub fn load_pending_sync() -> bool {
    local_storage()
        .and_then(|s| s.get_item(PENDING_KEY).ok().flatten())
        .map(|v| v == "1")
        .unwrap_or(false)
}

pub fn save_pending_sync(pending: bool) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(PENDING_KEY, if pending { "1" } else { "0" });
    }
}

pub fn load_theme() -> String {
    local_storage()
        .and_then(|s| s.get_item(THEME_KEY).ok().flatten())
        .filter(|t| t == "light" || t == "dark" || t == "system")
        .unwrap_or_else(|| "system".to_string())
}

pub fn save_theme(theme: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(THEME_KEY, theme);
    }
}

pub fn apply_theme(theme: &str) {
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        if let Some(root) = doc.document_element() {
            if theme == "light" || theme == "dark" {
                let _ = root.set_attribute("data-theme", theme);
            } else {
                let _ = root.remove_attribute("data-theme");
            }
        }
    }
}

pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

pub fn today_ymd() -> String {
    let d = js_sys::Date::new_0();
    let y = d.get_full_year();
    let m = d.get_month() + 1;
    let day = d.get_date();
    format!("{:04}-{:02}-{:02}", y, m, day)
}

pub fn generate_id() -> String {
    let ms = js_sys::Date::now() as u64;
    let rand_a = (js_sys::Math::random() * 1_000_000_000.0) as u64;
    let rand_b = (js_sys::Math::random() * 1_000_000_000.0) as u64;
    format!("{:x}-{:x}{:x}", ms, rand_a, rand_b)
}
