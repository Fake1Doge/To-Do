use crate::github::{self, SyncError};
use crate::models::{
    completed_items, due_reminders, format_reminder_timing, merge_stores,
    next_order_for_new_item, reorder_active_items, sort_active_items, GitHubConfig, Priority,
    SortMode, SyncStatus, TodoItem, TodoStore,
};
use crate::notify::{self, PermState};
use crate::storage;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ModalState {
    Closed,
    View(String),
    Create,
    Edit(String),
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ToastState {
    id: u64,
    message: String,
    undo_delete_id: Option<String>,
}

fn format_due_label(ymd: &str, today: &str) -> (String, &'static str) {
    if ymd < today {
        (format!("Overdue · {ymd}"), "due-overdue")
    } else if ymd == today {
        ("Today".to_string(), "due-today")
    } else {
        (ymd.to_string(), "due-upcoming")
    }
}

fn format_relative_sync(ts_ms: i64) -> String {
    let diff_s = ((storage::now_ms() - ts_ms) / 1000).max(0);
    if diff_s < 10 {
        "Synced just now".to_string()
    } else if diff_s < 60 {
        format!("Synced {diff_s}s ago")
    } else {
        let mins = diff_s / 60;
        format!("Synced {mins}m ago")
    }
}

/// Defers state updates until after the current DOM event callback returns,
/// preventing `wasm-bindgen` closures inside reactive branches from being dropped mid-call.
fn defer(f: impl FnOnce() + 'static) {
    spawn_local(async move {
        TimeoutFuture::new(0).await;
        f();
    });
}

#[component]
pub fn App() -> impl IntoView {
    let initial_store = storage::load_store();
    let initial_config = storage::load_config();
    let initial_theme = storage::load_theme();
    storage::apply_theme(&initial_theme);

    let store = RwSignal::new(initial_store);
    let config = RwSignal::new(initial_config.clone());
    let sort_mode = RwSignal::new(SortMode::Manual);
    let sync_status = RwSignal::new(if initial_config.is_configured() {
        SyncStatus::Idle
    } else {
        SyncStatus::Unconfigured
    });
    let sync_in_flight = RwSignal::new(false);
    let sync_generation = RwSignal::new(0_u64);
    let last_pull_ms = RwSignal::new(0_i64);
    let completed_open = RwSignal::new(false);
    let modal_state = RwSignal::new(ModalState::Closed);
    let toast = RwSignal::new(Option::<ToastState>::None);
    let toast_seq = RwSignal::new(0_u64);
    let theme = RwSignal::new(initial_theme);
    let notifications_enabled = RwSignal::new(storage::load_notifications_enabled());
    let notif_perm = RwSignal::new(notify::permission_state());
    let reminders_open = RwSignal::new(true);

    // Drag-and-drop state (active when SortMode::Manual)
    let dragging_id = RwSignal::new(Option::<String>::None);
    let drag_over_id = RwSignal::new(Option::<String>::None);
    let list_ref = NodeRef::<leptos::html::Ul>::new();

    // Task form signals
    let form_title = RwSignal::new(String::new());
    let form_details = RwSignal::new(String::new());
    let form_due_date = RwSignal::new(String::new());
    let form_priority = RwSignal::new(Option::<Priority>::None);
    let form_error = RwSignal::new(Option::<String>::None);
    let title_input_ref = NodeRef::<leptos::html::Input>::new();

    // Settings form signals
    let cfg_owner = RwSignal::new(initial_config.owner.clone());
    let cfg_repo = RwSignal::new(initial_config.repo.clone());
    let cfg_branch = RwSignal::new(initial_config.branch.clone());
    let cfg_path = RwSignal::new(initial_config.path.clone());
    let cfg_token = RwSignal::new(initial_config.token.clone());
    let cfg_show_token = RwSignal::new(false);

    let show_toast = move |msg: String, undo_id: Option<String>| {
        let next = toast_seq.get_untracked() + 1;
        toast_seq.set(next);
        toast.set(Some(ToastState {
            id: next,
            message: msg,
            undo_delete_id: undo_id,
        }));
        spawn_local(async move {
            TimeoutFuture::new(4500).await;
            if toast.get_untracked().as_ref().map(|t| t.id) == Some(next) {
                toast.set(None);
            }
        });
    };

    let check_reminders_now = move || {
        notif_perm.set(notify::permission_state());
        let items = store.with_untracked(|s| s.items.clone());
        spawn_local(async move {
            let _ = notify::notify_due_reminders(&items).await;
        });
    };

    let toggle_notifications = move || {
        let perm = notify::permission_state();
        notif_perm.set(perm);
        if perm == PermState::Unsupported {
            show_toast(
                "Browser notifications are not supported here".to_string(),
                None,
            );
            return;
        }
        if perm == PermState::Denied {
            show_toast(
                "Notifications are blocked in browser settings".to_string(),
                None,
            );
            return;
        }
        if notifications_enabled.get_untracked() && perm == PermState::Granted {
            storage::save_notifications_enabled(false);
            notifications_enabled.set(false);
            show_toast("Browser alerts paused on this device".to_string(), None);
        } else if perm == PermState::Granted {
            storage::save_notifications_enabled(true);
            notifications_enabled.set(true);
            check_reminders_now();
            show_toast("Browser alerts enabled on this device".to_string(), None);
        } else {
            spawn_local(async move {
                let new_perm = notify::request_permission().await;
                notif_perm.set(new_perm);
                if new_perm == PermState::Granted {
                    storage::save_notifications_enabled(true);
                    notifications_enabled.set(true);
                    check_reminders_now();
                    show_toast("Browser alerts enabled on this device".to_string(), None);
                } else if new_perm == PermState::Denied {
                    storage::save_notifications_enabled(false);
                    notifications_enabled.set(false);
                    show_toast(
                        "Permission denied — enable in browser settings".to_string(),
                        None,
                    );
                }
            });
        }
    };

    let run_pull_sync = move || {
        let cfg = config.get_untracked();
        if !cfg.is_configured() {
            sync_status.set(SyncStatus::Unconfigured);
            return;
        }
        if sync_in_flight.get_untracked() {
            return;
        }
        sync_in_flight.set(true);
        sync_status.set(SyncStatus::Syncing);
        last_pull_ms.set(storage::now_ms());

        spawn_local(async move {
            let local_snapshot = store.get_untracked();
            let pending = storage::load_pending_sync();
            match github::pull_and_sync(&cfg, &local_snapshot, pending).await {
                Ok((merged, pushed)) => {
                    // Merge again with any edits made while network request was in flight
                    let current_local = store.get_untracked();
                    let final_store = merge_stores(&current_local, &merged);
                    store.set(final_store.clone());
                    storage::save_store(&final_store);
                    notify::sync_native_tasks(&final_store);
                    if pushed || !storage::load_pending_sync() {
                        storage::save_pending_sync(false);
                    }
                    sync_status.set(SyncStatus::Synced(storage::now_ms()));
                    check_reminders_now();
                }
                Err(SyncError::Offline) => {
                    sync_status.set(SyncStatus::Offline);
                }
                Err(SyncError::Unconfigured) => {
                    sync_status.set(SyncStatus::Unconfigured);
                }
                Err(err) => {
                    sync_status.set(SyncStatus::Error(err.to_string()));
                }
            }
            sync_in_flight.set(false);
        });
    };

    let schedule_push_sync = move || {
        storage::save_pending_sync(true);
        let cfg = config.get_untracked();
        if !cfg.is_configured() {
            sync_status.set(SyncStatus::Unconfigured);
            return;
        }

        let gen = sync_generation.get_untracked() + 1;
        sync_generation.set(gen);

        spawn_local(async move {
            TimeoutFuture::new(1200).await;
            if sync_generation.get_untracked() != gen {
                return;
            }
            // Wait briefly if a sync is currently in flight
            while sync_in_flight.get_untracked() {
                TimeoutFuture::new(200).await;
                if sync_generation.get_untracked() != gen {
                    return;
                }
            }

            let cfg_now = config.get_untracked();
            if !cfg_now.is_configured() {
                sync_status.set(SyncStatus::Unconfigured);
                return;
            }

            sync_in_flight.set(true);
            sync_status.set(SyncStatus::Syncing);
            let snapshot = store.get_untracked();

            match github::pull_merge_and_push(&cfg_now, &snapshot, "Update todos").await {
                Ok(merged) => {
                    let latest_local = store.get_untracked();
                    let final_store = merge_stores(&latest_local, &merged);
                    store.set(final_store.clone());
                    storage::save_store(&final_store);
                    // Only clear pending if no newer edits happened during push
                    if sync_generation.get_untracked() == gen {
                        storage::save_pending_sync(false);
                    }
                    sync_status.set(SyncStatus::Synced(storage::now_ms()));
                }
                Err(SyncError::Offline) => {
                    sync_status.set(SyncStatus::Offline);
                }
                Err(SyncError::Unconfigured) => {
                    sync_status.set(SyncStatus::Unconfigured);
                }
                Err(err) => {
                    sync_status.set(SyncStatus::Error(err.to_string()));
                }
            }
            sync_in_flight.set(false);
        });
    };

    let commit_store_mutation = move |mutator: Box<dyn FnOnce(&mut TodoStore)>| {
        defer(move || {
            store.update(|s| {
                mutator(s);
                storage::save_store(s);
                notify::sync_native_tasks(s);
            });
            check_reminders_now();
            schedule_push_sync();
        });
    };

    let set_modal = move |next: ModalState| {
        defer(move || modal_state.set(next));
    };

    let active_tasks = Memo::new(move |_| {
        let mode = sort_mode.get();
        store.with(|s| sort_active_items(&s.items, mode))
    });

    let resolve_drag_target_at_y = move |client_y: f64| -> Option<String> {
        let ul = list_ref.get_untracked()?;
        let children = ul.children();
        let len = children.length();
        if len == 0 {
            return None;
        }
        let tasks = active_tasks.get_untracked();
        for i in 0..len {
            if let Some(el) = children.item(i) {
                let rect = el.get_bounding_client_rect();
                if client_y >= rect.top() && client_y <= rect.bottom() {
                    return tasks.get(i as usize).map(|t| t.id.clone());
                }
            }
        }
        // Clamp above first or below last row while dragging
        if let Some(first) = children.item(0) {
            if client_y < first.get_bounding_client_rect().top() {
                return tasks.first().map(|t| t.id.clone());
            }
        }
        if let Some(last) = children.item(len - 1) {
            if client_y > last.get_bounding_client_rect().bottom() {
                return tasks.last().map(|t| t.id.clone());
            }
        }
        None
    };

    let finish_drag = move |client_y: Option<f64>| {
        let Some(from) = dragging_id.get_untracked() else {
            return;
        };
        let mut to = drag_over_id.get_untracked();
        if let Some(y) = client_y {
            if let Some(hit) = resolve_drag_target_at_y(y) {
                to = Some(hit);
            }
        }
        dragging_id.set(None);
        drag_over_id.set(None);
        if let Some(to_id) = to {
            if from != to_id {
                let now = storage::now_ms();
                defer(move || {
                    let mut changed = false;
                    store.update(|s| {
                        changed = reorder_active_items(s, &from, &to_id, now);
                        if changed {
                            storage::save_store(s);
                        }
                    });
                    if changed {
                        schedule_push_sync();
                    }
                });
            }
        }
    };

    // Initial pull-first sync + reminder check on mount, plus 30m periodic check while open
    Effect::new(move |_| {
        store.with_untracked(|s| notify::sync_native_tasks(s));
        run_pull_sync();
        check_reminders_now();
        spawn_local(async move {
            loop {
                TimeoutFuture::new(30 * 60 * 1000).await;
                check_reminders_now();
            }
        });
    });

    if let Some(window) = web_sys::window() {
        if let Some(doc) = window.document() {
            let on_vis = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
                if let Some(d) = web_sys::window().and_then(|w| w.document()) {
                    if !d.hidden() {
                        run_pull_sync();
                    }
                }
            }) as Box<dyn FnMut(_)>);
            let _ = doc.add_event_listener_with_callback(
                "visibilitychange",
                on_vis.as_ref().unchecked_ref(),
            );
            on_vis.forget();
        }

        let on_focus = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
            let now = storage::now_ms();
            if now - last_pull_ms.get_untracked() >= 5_000 {
                run_pull_sync();
            }
        }) as Box<dyn FnMut(_)>);
        let _ =
            window.add_event_listener_with_callback("focus", on_focus.as_ref().unchecked_ref());
        on_focus.forget();

        let on_online = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
            run_pull_sync();
        }) as Box<dyn FnMut(_)>);
        let _ =
            window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
        on_online.forget();

        let on_android_perm = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
            let p = notify::permission_state();
            notif_perm.set(p);
            if p == PermState::Granted {
                storage::save_notifications_enabled(true);
                notifications_enabled.set(true);
                check_reminders_now();
                show_toast("Native Android alerts enabled".to_string(), None);
            }
        }) as Box<dyn FnMut(_)>);
        let _ = window.add_event_listener_with_callback(
            "android-notif-perm-changed",
            on_android_perm.as_ref().unchecked_ref(),
        );
        on_android_perm.forget();

        let on_keydown = Closure::wrap(Box::new(move |ev: web_sys::KeyboardEvent| {
            let key = ev.key();
            if key == "Escape" {
                if modal_state.get_untracked() != ModalState::Closed {
                    set_modal(ModalState::Closed);
                }
                return;
            }

            if (key == "n" || key == "N")
                && !ev.ctrl_key()
                && !ev.meta_key()
                && !ev.alt_key()
                && modal_state.get_untracked() == ModalState::Closed
            {
                let active_tag = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.active_element())
                    .map(|el| el.tag_name().to_uppercase())
                    .unwrap_or_default();
                if active_tag != "INPUT" && active_tag != "TEXTAREA" && active_tag != "SELECT" {
                    ev.prevent_default();
                    form_title.set(String::new());
                    form_details.set(String::new());
                    form_due_date.set(String::new());
                    form_priority.set(None);
                    form_error.set(None);
                    set_modal(ModalState::Create);
                }
            }
        }) as Box<dyn FnMut(_)>);
        let _ = window
            .add_event_listener_with_callback("keydown", on_keydown.as_ref().unchecked_ref());
        on_keydown.forget();

        let on_pointer_move = Closure::wrap(Box::new(move |ev: web_sys::PointerEvent| {
            if dragging_id.get_untracked().is_none() {
                return;
            }
            if let Some(target_id) = resolve_drag_target_at_y(ev.client_y() as f64) {
                drag_over_id.set(Some(target_id));
            }
        }) as Box<dyn FnMut(_)>);
        let _ = window.add_event_listener_with_callback(
            "pointermove",
            on_pointer_move.as_ref().unchecked_ref(),
        );
        on_pointer_move.forget();

        let on_pointer_up = Closure::wrap(Box::new(move |ev: web_sys::PointerEvent| {
            finish_drag(Some(ev.client_y() as f64));
        }) as Box<dyn FnMut(_)>);
        let _ = window
            .add_event_listener_with_callback("pointerup", on_pointer_up.as_ref().unchecked_ref());
        on_pointer_up.forget();

        let on_pointer_cancel = Closure::wrap(Box::new(move |_ev: web_sys::PointerEvent| {
            if dragging_id.get_untracked().is_some() {
                dragging_id.set(None);
                drag_over_id.set(None);
            }
        }) as Box<dyn FnMut(_)>);
        let _ = window.add_event_listener_with_callback(
            "pointercancel",
            on_pointer_cancel.as_ref().unchecked_ref(),
        );
        on_pointer_cancel.forget();
    }

    // Focus title input whenever Create or Edit modal opens
    Effect::new(move |_| {
        let state = modal_state.get();
        if matches!(state, ModalState::Create | ModalState::Edit(_)) {
            spawn_local(async move {
                TimeoutFuture::new(30).await;
                if let Some(el) = title_input_ref.get_untracked() {
                    let _ = el.focus();
                }
            });
        }
    });

    let open_create_modal = move || {
        form_title.set(String::new());
        form_details.set(String::new());
        form_due_date.set(String::new());
        form_priority.set(None);
        form_error.set(None);
        set_modal(ModalState::Create);
    };

    let open_edit_modal = move |id: String| {
        let found = store.with_untracked(|s| s.items.iter().find(|i| i.id == id).cloned());
        if let Some(item) = found {
            form_title.set(item.title);
            form_details.set(item.details);
            form_due_date.set(item.due_date.unwrap_or_default());
            form_priority.set(item.priority);
            form_error.set(None);
            set_modal(ModalState::Edit(id));
        }
    };

    let open_settings_modal = move || {
        let cfg = config.get_untracked();
        cfg_owner.set(cfg.owner);
        cfg_repo.set(cfg.repo);
        cfg_branch.set(cfg.branch);
        cfg_path.set(cfg.path);
        cfg_token.set(cfg.token);
        cfg_show_token.set(false);
        set_modal(ModalState::Settings);
    };

    let toggle_completed = move |id: String| {
        let now = storage::now_ms();
        commit_store_mutation(Box::new(move |s| {
            if let Some(item) = s.items.iter_mut().find(|i| i.id == id && !i.deleted) {
                item.completed = !item.completed;
                item.updated_at = now;
            }
        }));
    };

    let delete_task = move |id: String| {
        let now = storage::now_ms();
        let id_clone = id.clone();
        commit_store_mutation(Box::new(move |s| {
            if let Some(item) = s.items.iter_mut().find(|i| i.id == id_clone) {
                item.deleted = true;
                item.updated_at = now;
            }
        }));
        if matches!(&modal_state.get_untracked(), ModalState::View(vid) | ModalState::Edit(vid) if vid == &id)
        {
            set_modal(ModalState::Closed);
        }
        show_toast("Task deleted".to_string(), Some(id));
    };

    let undo_delete = move |id: String| {
        let now = storage::now_ms();
        commit_store_mutation(Box::new(move |s| {
            if let Some(item) = s.items.iter_mut().find(|i| i.id == id) {
                item.deleted = false;
                item.updated_at = now;
            }
        }));
        defer(move || toast.set(None));
    };

    let clear_completed = move |_| {
        let now = storage::now_ms();
        let count = store.with_untracked(|s| {
            s.items
                .iter()
                .filter(|i| !i.deleted && i.completed)
                .count()
        });
        if count == 0 {
            return;
        }
        commit_store_mutation(Box::new(move |s| {
            for item in &mut s.items {
                if !item.deleted && item.completed {
                    item.deleted = true;
                    item.updated_at = now;
                }
            }
        }));
        show_toast(format!("Cleared {count} completed task(s)"), None);
    };

    let save_task_form = move || {
        let title = form_title.get_untracked().trim().to_string();
        if title.is_empty() {
            form_error.set(Some("Please enter a title.".to_string()));
            return;
        }
        let details = form_details.get_untracked().trim_end().to_string();
        let due_raw = form_due_date.get_untracked().trim().to_string();
        let due_date = if due_raw.is_empty() {
            None
        } else {
            Some(due_raw)
        };
        let priority = form_priority.get_untracked();
        let now = storage::now_ms();

        match modal_state.get_untracked() {
            ModalState::Create => {
                let id = storage::generate_id();
                commit_store_mutation(Box::new(move |s| {
                    let order = next_order_for_new_item(&s.items);
                    s.items.push(TodoItem {
                        id,
                        title,
                        details,
                        completed: false,
                        due_date,
                        priority,
                        order,
                        created_at: now,
                        updated_at: now,
                        deleted: false,
                    });
                }));
                set_modal(ModalState::Closed);
            }
            ModalState::Edit(id) => {
                let id_clone = id.clone();
                commit_store_mutation(Box::new(move |s| {
                    if let Some(item) = s.items.iter_mut().find(|i| i.id == id_clone) {
                        item.title = title;
                        item.details = details;
                        item.due_date = due_date;
                        item.priority = priority;
                        item.updated_at = now;
                    }
                }));
                set_modal(ModalState::View(id));
            }
            _ => {}
        }
    };

    let cycle_theme = move |_| {
        let next = match theme.get_untracked().as_str() {
            "system" => "light",
            "light" => "dark",
            _ => "system",
        }
        .to_string();
        storage::save_theme(&next);
        storage::apply_theme(&next);
        theme.set(next);
    };

    let done_tasks = Memo::new(move |_| store.with(|s| completed_items(&s.items)));

    let upcoming_reminders = Memo::new(move |_| {
        let today = storage::today_ymd();
        store.with(|s| due_reminders(&s.items, &today))
    });

    let viewed_task = Memo::new(move |_| match modal_state.get() {
        ModalState::View(id) => store.with(|s| {
            s.items
                .iter()
                .find(|i| i.id == id && !i.deleted)
                .cloned()
        }),
        _ => None,
    });

    view! {
        <div
            class="app-shell"
            on:pointermove=move |ev: web_sys::PointerEvent| {
                if dragging_id.get_untracked().is_none() {
                    return;
                }
                if let Some(target_id) = resolve_drag_target_at_y(ev.client_y() as f64) {
                    drag_over_id.set(Some(target_id));
                }
            }
            on:pointerup=move |ev: web_sys::PointerEvent| {
                finish_drag(Some(ev.client_y() as f64));
            }
        >
            <header class="app-header">
                <div class="header-left">
                    <div class="brand-row">
                        <span class="brand-mark" aria-hidden="true">"✓"</span>
                        <h1>"To-Do"</h1>
                        <span class="count-pill">{move || active_tasks.get().len()}</span>
                    </div>
                    <button
                        type="button"
                        class=move || {
                            let cls = match sync_status.get() {
                                SyncStatus::Syncing => "sync-pill is-syncing",
                                SyncStatus::Synced(_) => "sync-pill is-synced",
                                SyncStatus::Offline => "sync-pill is-offline",
                                SyncStatus::Error(_) => "sync-pill is-error",
                                SyncStatus::Unconfigured => "sync-pill is-unconfigured",
                                SyncStatus::Idle => "sync-pill",
                            };
                            cls
                        }
                        title="Sync with GitHub"
                        on:click=move |_| {
                            if !config.get_untracked().is_configured() {
                                open_settings_modal();
                            } else {
                                run_pull_sync();
                            }
                        }
                    >
                        <span class="sync-dot" aria-hidden="true"></span>
                        <span class="sync-label">
                            {move || match sync_status.get() {
                                SyncStatus::Unconfigured => "Connect GitHub".to_string(),
                                SyncStatus::Idle => "Ready".to_string(),
                                SyncStatus::Syncing => "Syncing…".to_string(),
                                SyncStatus::Synced(ts) => format_relative_sync(ts),
                                SyncStatus::Offline => "Offline · Local".to_string(),
                                SyncStatus::Error(e) => format!("Sync error: {e}"),
                            }}
                        </span>
                    </button>
                </div>

                <div class="header-actions">
                    <select
                        class="sort-select"
                        aria-label="Sort tasks"
                        prop:value=move || sort_mode.get().as_str().to_string()
                        on:change=move |ev| {
                            sort_mode.set(SortMode::from_str(&event_target_value(&ev)));
                        }
                    >
                        <option value="manual">"Sort: Manual"</option>
                        <option value="due_date">"Sort: Due Date"</option>
                        <option value="priority">"Sort: Priority"</option>
                        <option value="newest">"Sort: Newest"</option>
                    </select>

                    <button
                        type="button"
                        class=move || {
                            if notifications_enabled.get() && notif_perm.get() == PermState::Granted {
                                "icon-btn is-notif-on"
                            } else {
                                "icon-btn"
                            }
                        }
                        aria-label="Toggle reminder notifications"
                        title=move || {
                            if notifications_enabled.get() && notif_perm.get() == PermState::Granted {
                                "Reminders: On (High 7d · Med 5d · Low 3d · None 1d)"
                            } else if notif_perm.get() == PermState::Denied {
                                "Notifications blocked in browser settings"
                            } else {
                                "Enable reminder notifications"
                            }
                        }
                        on:click=move |_| toggle_notifications()
                    >
                        {move || {
                            if notifications_enabled.get() && notif_perm.get() == PermState::Granted {
                                "🔔"
                            } else {
                                "🔕"
                            }
                        }}
                    </button>

                    <button
                        type="button"
                        class="icon-btn"
                        aria-label="Toggle color theme"
                        title=move || match theme.get().as_str() {
                            "light" => "Theme: Light (click for Dark)",
                            "dark" => "Theme: Dark (click for Auto)",
                            _ => "Theme: Auto (click for Light)",
                        }
                        on:click=cycle_theme
                    >
                        {move || match theme.get().as_str() {
                            "light" => "☀",
                            "dark" => "☾",
                            _ => "◐",
                        }}
                    </button>

                    <button
                        type="button"
                        class="icon-btn"
                        aria-label="GitHub Sync Settings"
                        title="GitHub Sync Settings"
                        on:click=move |_| open_settings_modal()
                    >
                        "⚙"
                    </button>

                    <button
                        type="button"
                        class="primary-btn desktop-add-btn"
                        on:click=move |_| open_create_modal()
                    >
                        "+ Add"
                    </button>
                </div>
            </header>

            <main class="main-content">
                {move || {
                    if !config.get().is_configured() {
                        Some(view! {
                            <div class="setup-banner">
                                <div class="setup-banner-text">
                                    <strong>"Sync not linked yet"</strong>
                                    <span>"Add your GitHub token in Settings to sync across phone, iPad, and PC."</span>
                                </div>
                                <button
                                    type="button"
                                    class="banner-btn"
                                    on:click=move |_| open_settings_modal()
                                >
                                    "Link GitHub"
                                </button>
                            </div>
                        })
                    } else {
                        None
                    }
                }}

                <Show when=move || !upcoming_reminders.get().is_empty()>
                    <section class="reminders-card" aria-label="Upcoming reminders">
                        <div class="reminders-header">
                            <button
                                type="button"
                                class="reminders-toggle"
                                on:click=move |_| reminders_open.update(|v| *v = !*v)
                            >
                                <span class="chevron">{move || if reminders_open.get() { "▾" } else { "▸" }}</span>
                                <span>{move || format!("Reminders ({})", upcoming_reminders.get().len())}</span>
                            </button>
                            <Show when=move || !(notifications_enabled.get() && notif_perm.get() == PermState::Granted)>
                                <button
                                    type="button"
                                    class="reminders-enable-btn"
                                    on:click=move |_| toggle_notifications()
                                >
                                    "Enable alerts"
                                </button>
                            </Show>
                        </div>

                        <Show when=move || reminders_open.get()>
                            <ul class="reminders-list">
                                <For
                                    each=move || upcoming_reminders.get()
                                    key=|entry| (entry.item.id.clone(), entry.item.updated_at, entry.days_left)
                                    children=move |entry| {
                                        let id_open = entry.item.id.clone();
                                        let timing_label = format_reminder_timing(entry.days_left);
                                        let timing_cls = if entry.days_left <= 0 {
                                            "badge due-overdue"
                                        } else {
                                            "badge due-today"
                                        };
                                        let prio = entry.item.priority;
                                        view! {
                                            <li class="reminder-row">
                                                <button
                                                    type="button"
                                                    class="reminder-row-btn"
                                                    on:click=move |_| set_modal(ModalState::View(id_open.clone()))
                                                >
                                                    <span class="reminder-title">{entry.item.title.clone()}</span>
                                                    <span class="reminder-badges">
                                                        {prio.map(|p| view! {
                                                            <span class=format!("badge {}", p.css_class())>{p.label()}</span>
                                                        })}
                                                        <span class=timing_cls>{timing_label}</span>
                                                    </span>
                                                </button>
                                            </li>
                                        }
                                    }
                                />
                            </ul>
                        </Show>
                    </section>
                </Show>

                <section class="task-card" aria-label="Active tasks">
                    <Show
                        when=move || !active_tasks.get().is_empty()
                        fallback=move || view! {
                            <div class="empty-state">
                                <div class="empty-icon" aria-hidden="true">"✦"</div>
                                <p class="empty-title">"All clear"</p>
                                <p class="empty-sub">"Tap + Add (or press N) to create your first to-do."</p>
                            </div>
                        }
                    >
                        <ul class="task-list" node_ref=list_ref>
                            <For
                                each=move || active_tasks.get()
                                key=|item| (item.id.clone(), item.updated_at)
                                children=move |item| {
                                    let id_for_check = item.id.clone();
                                    let id_for_title = item.id.clone();
                                    let id_for_row = item.id.clone();
                                    let id_for_drag_cls = item.id.clone();
                                    let id_for_over_cls = item.id.clone();
                                    let id_for_enter = item.id.clone();
                                    let id_for_ptr_down = item.id.clone();

                                    let today = storage::today_ymd();
                                    let due_badge = item.due_date.as_deref().map(|d| format_due_label(d, &today));
                                    let has_details = !item.details.trim().is_empty();
                                    let prio = item.priority;

                                    view! {
                                        <li
                                            class=move || {
                                                let mut cls = String::from("task-row");
                                                if dragging_id.get().as_deref() == Some(id_for_drag_cls.as_str()) {
                                                    cls.push_str(" is-dragging");
                                                }
                                                if drag_over_id.get().as_deref() == Some(id_for_over_cls.as_str())
                                                    && dragging_id.get().as_deref() != Some(id_for_over_cls.as_str())
                                                {
                                                    cls.push_str(" is-drag-over");
                                                }
                                                cls
                                            }
                                            attr:data-task-id=id_for_row
                                            on:pointerenter=move |_| {
                                                if dragging_id.get_untracked().is_some() {
                                                    drag_over_id.set(Some(id_for_enter.clone()));
                                                }
                                            }
                                        >
                                            <Show when=move || sort_mode.get() == SortMode::Manual>
                                                <button
                                                    type="button"
                                                    class="drag-handle"
                                                    aria-label="Drag to reorder"
                                                    title="Drag to reorder"
                                                    on:pointerdown={
                                                        let drag_id = id_for_ptr_down.clone();
                                                        move |ev: web_sys::PointerEvent| {
                                                            ev.prevent_default();
                                                            ev.stop_propagation();
                                                            dragging_id.set(Some(drag_id.clone()));
                                                            drag_over_id.set(Some(drag_id.clone()));
                                                        }
                                                    }
                                                >
                                                    "⋮⋮"
                                                </button>
                                            </Show>

                                            <button
                                                type="button"
                                                class="check-circle"
                                                aria-label="Mark completed"
                                                on:click=move |_| toggle_completed(id_for_check.clone())
                                            ></button>

                                            <button
                                                type="button"
                                                class="task-title-btn"
                                                on:click=move |_| {
                                                    modal_state.set(ModalState::View(id_for_title.clone()));
                                                }
                                            >
                                                <span class="task-title-text">{item.title.clone()}</span>
                                                {(due_badge.is_some() || prio.is_some() || has_details).then(|| view! {
                                                    <span class="task-meta">
                                                        {prio.map(|p| view! {
                                                            <span class=format!("badge {}", p.css_class())>{p.label()}</span>
                                                        })}
                                                        {due_badge.clone().map(|(label, cls)| view! {
                                                            <span class=format!("badge {cls}")>{label}</span>
                                                        })}
                                                        {has_details.then(|| view! {
                                                            <span class="badge badge-note" title="Has details">"Notes"</span>
                                                        })}
                                                    </span>
                                                })}
                                            </button>
                                        </li>
                                    }
                                }
                            />
                        </ul>
                    </Show>
                </section>

                <Show when=move || !done_tasks.get().is_empty()>
                    <section class="completed-section">
                        <div class="completed-header">
                            <button
                                type="button"
                                class="completed-toggle"
                                on:click=move |_| completed_open.update(|v| *v = !*v)
                            >
                                <span class="chevron">{move || if completed_open.get() { "▾" } else { "▸" }}</span>
                                <span>{move || format!("Completed ({})", done_tasks.get().len())}</span>
                            </button>
                            <button
                                type="button"
                                class="text-danger-btn"
                                on:click=clear_completed
                            >
                                "Clear completed"
                            </button>
                        </div>

                        <Show when=move || completed_open.get()>
                            <div class="task-card completed-card">
                                <ul class="task-list">
                                    <For
                                        each=move || done_tasks.get()
                                        key=|item| (item.id.clone(), item.updated_at)
                                        children=move |item| {
                                            let id_check = item.id.clone();
                                            let id_view = item.id.clone();
                                            view! {
                                                <li class="task-row is-completed">
                                                    <button
                                                        type="button"
                                                        class="check-circle is-checked"
                                                        aria-label="Mark incomplete"
                                                        on:click=move |_| toggle_completed(id_check.clone())
                                                    >
                                                        "✓"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="task-title-btn"
                                                        on:click=move |_| {
                                                            modal_state.set(ModalState::View(id_view.clone()));
                                                        }
                                                    >
                                                        <span class="task-title-text">{item.title.clone()}</span>
                                                    </button>
                                                </li>
                                            }
                                        }
                                    />
                                </ul>
                            </div>
                        </Show>
                    </section>
                </Show>
            </main>

            <button
                type="button"
                class="fab-add-btn"
                aria-label="Add task"
                on:click=move |_| open_create_modal()
            >
                "+"
            </button>

            // Centered Modal Dialogs
            <Show when=move || modal_state.get() != ModalState::Closed>
                <div
                    class="modal-backdrop"
                    on:click=move |_| set_modal(ModalState::Closed)
                >
                    <div
                        class="modal-card"
                        role="dialog"
                        aria-modal="true"
                        on:click=move |ev| ev.stop_propagation()
                    >
                        {move || match modal_state.get() {
                            ModalState::Closed => None,
                            ModalState::View(_) => {
                                let Some(item) = viewed_task.get() else {
                                    return Some(view! {
                                        <div class="modal-body">
                                            <p>"This task is no longer available."</p>
                                            <div class="modal-footer">
                                                <button type="button" class="secondary-btn" on:click=move |_| modal_state.set(ModalState::Closed)>"Close"</button>
                                            </div>
                                        </div>
                                    }.into_any());
                                };
                                let id_toggle = item.id.clone();
                                let id_edit = item.id.clone();
                                let id_del = item.id.clone();
                                let today = storage::today_ymd();
                                let due = item.due_date.as_deref().map(|d| format_due_label(d, &today));
                                let details_empty = item.details.trim().is_empty();

                                Some(view! {
                                    <div class="modal-header">
                                        <div class="view-title-wrap">
                                            <button
                                                type="button"
                                                class=if item.completed { "check-circle is-checked" } else { "check-circle" }
                                                aria-label="Toggle completed"
                                                on:click=move |_| toggle_completed(id_toggle.clone())
                                            >
                                                {item.completed.then_some("✓")}
                                            </button>
                                            <h2 class=if item.completed { "modal-title is-done-title" } else { "modal-title" }>
                                                {item.title.clone()}
                                            </h2>
                                        </div>
                                        <button
                                            type="button"
                                            class="close-x"
                                            aria-label="Close"
                                            on:click=move |_| set_modal(ModalState::Closed)
                                        >
                                            "✕"
                                        </button>
                                    </div>

                                    <div class="modal-body">
                                        {(item.priority.is_some() || due.is_some()).then(|| view! {
                                            <div class="view-badges">
                                                {item.priority.map(|p| view! {
                                                    <span class=format!("badge {}", p.css_class())>{format!("Priority: {}", p.label())}</span>
                                                })}
                                                {due.map(|(label, cls)| view! {
                                                    <span class=format!("badge {cls}")>{label}</span>
                                                })}
                                            </div>
                                        })}

                                        <div class="detail-box">
                                            {if details_empty {
                                                view! { <p class="detail-empty">"No details added."</p> }.into_any()
                                            } else {
                                                view! { <p class="detail-text">{item.details.clone()}</p> }.into_any()
                                            }}
                                        </div>
                                    </div>

                                    <div class="modal-footer modal-footer-split">
                                        <button
                                            type="button"
                                            class="danger-btn"
                                            on:click=move |_| delete_task(id_del.clone())
                                        >
                                            "Delete"
                                        </button>
                                        <div class="footer-right">
                                            <button
                                                type="button"
                                                class="secondary-btn"
                                                on:click=move |_| set_modal(ModalState::Closed)
                                            >
                                                "Close"
                                            </button>
                                            <button
                                                type="button"
                                                class="primary-btn"
                                                on:click=move |_| open_edit_modal(id_edit.clone())
                                            >
                                                "Edit"
                                            </button>
                                        </div>
                                    </div>
                                }.into_any())
                            }
                            ModalState::Create | ModalState::Edit(_) => {
                                let is_edit = matches!(modal_state.get_untracked(), ModalState::Edit(_));
                                Some(view! {
                                    <div class="modal-header">
                                        <h2 class="modal-title">{if is_edit { "Edit To-Do" } else { "New To-Do" }}</h2>
                                        <button
                                            type="button"
                                            class="close-x"
                                            aria-label="Close"
                                            on:click=move |_| set_modal(ModalState::Closed)
                                        >
                                            "✕"
                                        </button>
                                    </div>

                                    <form
                                        class="modal-body"
                                        on:submit=move |ev| {
                                            ev.prevent_default();
                                            save_task_form();
                                        }
                                    >
                                        <label class="field">
                                            <span class="field-label">"Title"</span>
                                            <input
                                                node_ref=title_input_ref
                                                type="text"
                                                class="text-input"
                                                placeholder="What needs to be done?"
                                                prop:value=move || form_title.get()
                                                on:input=move |ev| {
                                                    form_title.set(event_target_value(&ev));
                                                    form_error.set(None);
                                                }
                                            />
                                        </label>

                                        {move || form_error.get().map(|err| view! {
                                            <p class="form-error">{err}</p>
                                        })}

                                        <label class="field">
                                            <span class="field-label">"Details"</span>
                                            <textarea
                                                class="text-area"
                                                rows="4"
                                                placeholder="Optional notes, links, or checklist context…"
                                                prop:value=move || form_details.get()
                                                on:input=move |ev| form_details.set(event_target_value(&ev))
                                            ></textarea>
                                        </label>

                                        <div class="field-row">
                                            <label class="field field-grow">
                                                <span class="field-label">"Due Date"</span>
                                                <div class="date-wrap">
                                                    <input
                                                        type="date"
                                                        class="text-input"
                                                        prop:value=move || form_due_date.get()
                                                        on:input=move |ev| form_due_date.set(event_target_value(&ev))
                                                    />
                                                    <Show when=move || !form_due_date.get().is_empty()>
                                                        <button
                                                            type="button"
                                                            class="clear-date-btn"
                                                            title="Clear date"
                                                            on:click=move |_| form_due_date.set(String::new())
                                                        >
                                                            "Clear"
                                                        </button>
                                                    </Show>
                                                </div>
                                            </label>
                                        </div>

                                        <div class="field">
                                            <span class="field-label">"Priority"</span>
                                            <div class="segmented">
                                                <button
                                                    type="button"
                                                    class=move || if form_priority.get().is_none() { "seg-btn is-active" } else { "seg-btn" }
                                                    on:click=move |_| form_priority.set(None)
                                                >
                                                    "None"
                                                </button>
                                                <button
                                                    type="button"
                                                    class=move || if form_priority.get() == Some(Priority::Low) { "seg-btn is-active" } else { "seg-btn" }
                                                    on:click=move |_| form_priority.set(Some(Priority::Low))
                                                >
                                                    "Low"
                                                </button>
                                                <button
                                                    type="button"
                                                    class=move || if form_priority.get() == Some(Priority::Medium) { "seg-btn is-active" } else { "seg-btn" }
                                                    on:click=move |_| form_priority.set(Some(Priority::Medium))
                                                >
                                                    "Medium"
                                                </button>
                                                <button
                                                    type="button"
                                                    class=move || if form_priority.get() == Some(Priority::High) { "seg-btn is-active" } else { "seg-btn" }
                                                    on:click=move |_| form_priority.set(Some(Priority::High))
                                                >
                                                    "High"
                                                </button>
                                            </div>
                                        </div>

                                        <div class="modal-footer">
                                            <button
                                                type="button"
                                                class="secondary-btn"
                                                on:click=move |_| set_modal(ModalState::Closed)
                                            >
                                                "Cancel"
                                            </button>
                                            <button type="submit" class="primary-btn">
                                                {if is_edit { "Save Changes" } else { "Add To-Do" }}
                                            </button>
                                        </div>
                                    </form>
                                }.into_any())
                            }
                            ModalState::Settings => {
                                Some(view! {
                                    <div class="modal-header">
                                        <h2 class="modal-title">"GitHub Sync Settings"</h2>
                                        <button
                                            type="button"
                                            class="close-x"
                                            aria-label="Close"
                                            on:click=move |_| set_modal(ModalState::Closed)
                                        >
                                            "✕"
                                        </button>
                                    </div>

                                    <form
                                        class="modal-body"
                                        on:submit=move |ev| {
                                            ev.prevent_default();
                                            let updated = GitHubConfig {
                                                owner: cfg_owner.get_untracked().trim().to_string(),
                                                repo: cfg_repo.get_untracked().trim().to_string(),
                                                branch: cfg_branch.get_untracked().trim().to_string(),
                                                path: cfg_path.get_untracked().trim().to_string(),
                                                token: cfg_token.get_untracked().trim().to_string(),
                                            };
                                            storage::save_config(&updated);
                                            config.set(updated);
                                            set_modal(ModalState::Closed);
                                            run_pull_sync();
                                        }
                                    >
                                        <p class="settings-hint">
                                            "Create a Fine-Grained Personal Access Token on GitHub scoped only to "
                                            <code>"To-Do-Data"</code>
                                            " with "
                                            <strong>"Contents: Read and write"</strong>
                                            ". Your token stays solely in this device's browser storage."
                                        </p>

                                        <div class="settings-grid">
                                            <label class="field">
                                                <span class="field-label">"Owner"</span>
                                                <input
                                                    type="text"
                                                    class="text-input"
                                                    prop:value=move || cfg_owner.get()
                                                    on:input=move |ev| cfg_owner.set(event_target_value(&ev))
                                                />
                                            </label>
                                            <label class="field">
                                                <span class="field-label">"Private Repo"</span>
                                                <input
                                                    type="text"
                                                    class="text-input"
                                                    prop:value=move || cfg_repo.get()
                                                    on:input=move |ev| cfg_repo.set(event_target_value(&ev))
                                                />
                                            </label>
                                            <label class="field">
                                                <span class="field-label">"Branch"</span>
                                                <input
                                                    type="text"
                                                    class="text-input"
                                                    prop:value=move || cfg_branch.get()
                                                    on:input=move |ev| cfg_branch.set(event_target_value(&ev))
                                                />
                                            </label>
                                            <label class="field">
                                                <span class="field-label">"File Path"</span>
                                                <input
                                                    type="text"
                                                    class="text-input"
                                                    prop:value=move || cfg_path.get()
                                                    on:input=move |ev| cfg_path.set(event_target_value(&ev))
                                                />
                                            </label>
                                        </div>

                                        <label class="field">
                                            <span class="field-label">"Personal Access Token"</span>
                                            <div class="token-row">
                                                <input
                                                    type=move || if cfg_show_token.get() { "text" } else { "password" }
                                                    class="text-input"
                                                    placeholder="github_pat_..."
                                                    prop:value=move || cfg_token.get()
                                                    on:input=move |ev| cfg_token.set(event_target_value(&ev))
                                                />
                                                <button
                                                    type="button"
                                                    class="secondary-btn"
                                                    on:click=move |_| cfg_show_token.update(|v| *v = !*v)
                                                >
                                                    {move || if cfg_show_token.get() { "Hide" } else { "Show" }}
                                                </button>
                                            </div>
                                        </label>

                                        <div class="settings-divider"></div>

                                        <div class="settings-notif-box">
                                            <div class="settings-notif-head">
                                                <span class="field-label">"Reminders & Alerts"</span>
                                                <span class="notif-status-pill">
                                                    {move || {
                                                        match notif_perm.get() {
                                                            PermState::Unsupported => "Not supported".to_string(),
                                                            PermState::Denied => "Blocked in browser".to_string(),
                                                            PermState::Granted if notifications_enabled.get() => "Active".to_string(),
                                                            _ => "Off".to_string(),
                                                        }
                                                    }}
                                                </span>
                                            </div>
                                            <p class="settings-hint">
                                                "Priority lead times: "
                                                <strong>"High 7d"</strong>
                                                ", "
                                                <strong>"Medium 5d"</strong>
                                                ", "
                                                <strong>"Low 3d"</strong>
                                                ", "
                                                <strong>"None 1d"</strong>
                                                ". Background push when closed runs daily via "
                                                <code>"To-Do-Data"</code>
                                                " + ntfy."
                                            </p>
                                            <div class="notif-btn-row">
                                                <button
                                                    type="button"
                                                    class="secondary-btn"
                                                    on:click=move |_| toggle_notifications()
                                                >
                                                    {move || {
                                                        if notifications_enabled.get() && notif_perm.get() == PermState::Granted {
                                                            "Pause Browser Alerts"
                                                        } else {
                                                            "Enable Browser Alerts"
                                                        }
                                                    }}
                                                </button>
                                                <button
                                                    type="button"
                                                    class="secondary-btn"
                                                    on:click=move |_| {
                                                        spawn_local(async move {
                                                            if notify::permission_state() != PermState::Granted {
                                                                let p = notify::request_permission().await;
                                                                notif_perm.set(p);
                                                                if p != PermState::Granted {
                                                                    show_toast("Enable notification permission first".to_string(), None);
                                                                    return;
                                                                }
                                                            }
                                                            match notify::send_os_notification(
                                                                "Test Alert",
                                                                "Reminders ready · 7d/5d/3d/1d",
                                                                "todo-test",
                                                                "./icon-info.png",
                                                            ).await {
                                                                Ok(()) => show_toast("Test notification sent".to_string(), None),
                                                                Err(e) => show_toast(format!("Notification failed: {e}"), None),
                                                            }
                                                        });
                                                    }
                                                >
                                                    "Send Test"
                                                </button>
                                            </div>
                                        </div>

                                        <div class="modal-footer modal-footer-split">
                                            <button
                                                type="button"
                                                class="danger-btn"
                                                on:click=move |_| {
                                                    cfg_token.set(String::new());
                                                    let cleared = GitHubConfig {
                                                        owner: cfg_owner.get_untracked().trim().to_string(),
                                                        repo: cfg_repo.get_untracked().trim().to_string(),
                                                        branch: cfg_branch.get_untracked().trim().to_string(),
                                                        path: cfg_path.get_untracked().trim().to_string(),
                                                        token: String::new(),
                                                    };
                                                    storage::save_config(&cleared);
                                                    config.set(cleared);
                                                    sync_status.set(SyncStatus::Unconfigured);
                                                }
                                            >
                                                "Clear Token"
                                            </button>
                                            <div class="footer-right">
                                                <button
                                                    type="button"
                                                    class="secondary-btn"
                                                    on:click=move |_| set_modal(ModalState::Closed)
                                                >
                                                    "Cancel"
                                                </button>
                                                <button type="submit" class="primary-btn">
                                                    "Save & Sync"
                                                </button>
                                            </div>
                                        </div>
                                    </form>
                                }.into_any())
                            }
                        }}
                    </div>
                </div>
            </Show>

            // Toast notification with optional Undo
            {move || toast.get().map(|t| {
                let undo_id = t.undo_delete_id.clone();
                view! {
                    <div class="toast" role="status">
                        <span>{t.message}</span>
                        {undo_id.map(|uid| view! {
                            <button
                                type="button"
                                class="toast-undo"
                                on:click=move |_| undo_delete(uid.clone())
                            >
                                "Undo"
                            </button>
                        })}
                    </div>
                }
            })}
        </div>
    }
}
