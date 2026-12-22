use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    Low,
    Medium,
    High,
}

impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Priority::Low => "Low",
            Priority::Medium => "Medium",
            Priority::High => "High",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Priority::High => 3,
            Priority::Medium => 2,
            Priority::Low => 1,
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Priority::High => "priority-high",
            Priority::Medium => "priority-medium",
            Priority::Low => "priority-low",
        }
    }

    pub fn reminder_days(self) -> i64 {
        match self {
            Priority::High => 7,
            Priority::Medium => 5,
            Priority::Low => 3,
        }
    }
}

pub fn reminder_lead_days(priority: Option<Priority>) -> i64 {
    match priority {
        Some(p) => p.reminder_days(),
        None => 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Manual,
    DueDate,
    Priority,
    Newest,
}

impl SortMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SortMode::Manual => "manual",
            SortMode::DueDate => "due_date",
            SortMode::Priority => "priority",
            SortMode::Newest => "newest",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "due_date" => SortMode::DueDate,
            "priority" => SortMode::Priority,
            "newest" => SortMode::Newest,
            _ => SortMode::Manual,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub priority: Option<Priority>,
    #[serde(default)]
    pub order: f64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TodoStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub items: Vec<TodoItem>,
}

impl Default for TodoStore {
    fn default() -> Self {
        Self {
            version: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubConfig {
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub path: String,
    pub token: String,
}

impl Default for GitHubConfig {
    fn default() -> Self {
        Self {
            owner: "Fake1Doge".to_string(),
            repo: "To-Do-Data".to_string(),
            branch: "main".to_string(),
            path: "todos.json".to_string(),
            token: String::new(),
        }
    }
}

impl GitHubConfig {
    pub fn is_configured(&self) -> bool {
        !self.owner.trim().is_empty()
            && !self.repo.trim().is_empty()
            && !self.branch.trim().is_empty()
            && !self.path.trim().is_empty()
            && !self.token.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncStatus {
    Unconfigured,
    Idle,
    Syncing,
    Synced(i64),
    Offline,
    Error(String),
}

/// Deterministic merge of local and remote stores on a per-task basis.
/// Newer `updated_at` wins; on exact timestamp ties, `deleted` wins.
pub fn merge_stores(local: &TodoStore, remote: &TodoStore) -> TodoStore {
    let mut map: HashMap<String, TodoItem> = HashMap::new();

    for item in &remote.items {
        map.insert(item.id.clone(), item.clone());
    }

    for local_item in &local.items {
        match map.get(&local_item.id) {
            Some(remote_item) => {
                let take_local = if local_item.updated_at != remote_item.updated_at {
                    local_item.updated_at > remote_item.updated_at
                } else {
                    local_item.deleted && !remote_item.deleted
                };
                if take_local {
                    map.insert(local_item.id.clone(), local_item.clone());
                }
            }
            None => {
                map.insert(local_item.id.clone(), local_item.clone());
            }
        }
    }

    let mut items: Vec<TodoItem> = map.into_values().collect();
    items.sort_by(|a, b| {
        a.order
            .partial_cmp(&b.order)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    TodoStore {
        version: local.version.max(remote.version).max(1),
        items,
    }
}

pub fn sort_active_items(items: &[TodoItem], mode: SortMode) -> Vec<TodoItem> {
    let mut active: Vec<TodoItem> = items
        .iter()
        .filter(|item| !item.deleted && !item.completed)
        .cloned()
        .collect();

    active.sort_by(|a, b| match mode {
        SortMode::Manual => a
            .order
            .partial_cmp(&b.order)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id)),
        SortMode::DueDate => match (&a.due_date, &b.due_date) {
            (Some(da), Some(db)) => da
                .cmp(db)
                .then_with(|| a.order.partial_cmp(&b.order).unwrap_or(Ordering::Equal)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a
                .order
                .partial_cmp(&b.order)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.created_at.cmp(&b.created_at)),
        },
        SortMode::Priority => {
            let ra = a.priority.map(|p| p.rank()).unwrap_or(0);
            let rb = b.priority.map(|p| p.rank()).unwrap_or(0);
            rb.cmp(&ra)
                .then_with(|| a.order.partial_cmp(&b.order).unwrap_or(Ordering::Equal))
                .then_with(|| a.created_at.cmp(&b.created_at))
        }
        SortMode::Newest => b
            .created_at
            .cmp(&a.created_at)
            .then_with(|| a.order.partial_cmp(&b.order).unwrap_or(Ordering::Equal)),
    });

    active
}

pub fn completed_items(items: &[TodoItem]) -> Vec<TodoItem> {
    let mut done: Vec<TodoItem> = items
        .iter()
        .filter(|item| !item.deleted && item.completed)
        .cloned()
        .collect();

    done.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    done
}

pub fn next_order_for_new_item(items: &[TodoItem]) -> f64 {
    items
        .iter()
        .filter(|i| !i.deleted && !i.completed)
        .map(|i| i.order)
        .reduce(f64::min)
        .map(|min_ord| min_ord - 1000.0)
        .unwrap_or(1000.0)
}

/// Reorders active tasks in manual order by moving `from_id` to `to_id`'s position.
/// Reassigns sequential `order` values and bumps `updated_at` for changed items.
pub fn reorder_active_items(
    store: &mut TodoStore,
    from_id: &str,
    to_id: &str,
    now: i64,
) -> bool {
    if from_id == to_id {
        return false;
    }

    let mut ordered = sort_active_items(&store.items, SortMode::Manual);
    let Some(from_idx) = ordered.iter().position(|i| i.id == from_id) else {
        return false;
    };
    let Some(to_idx) = ordered.iter().position(|i| i.id == to_id) else {
        return false;
    };

    let moved = ordered.remove(from_idx);
    ordered.insert(to_idx, moved);

    let new_orders: HashMap<String, f64> = ordered
        .into_iter()
        .enumerate()
        .map(|(idx, item)| (item.id, (idx as f64 + 1.0) * 1000.0))
        .collect();

    let mut any_changed = false;
    for item in &mut store.items {
        if let Some(&new_ord) = new_orders.get(&item.id) {
            if (item.order - new_ord).abs() > f64::EPSILON || item.id == from_id {
                item.order = new_ord;
                item.updated_at = now;
                any_changed = true;
            }
        }
    }

    any_changed
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReminderEntry {
    pub item: TodoItem,
    pub days_left: i64,
    pub lead_days: i64,
}

/// Converts a `YYYY-MM-DD` civil date to days since 1970-01-01.
pub fn parse_ymd_days(ymd: &str) -> Option<i64> {
    let mut parts = ymd.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y_adj = y - i64::from(m <= 2);
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

pub fn days_until_due(due_ymd: &str, today_ymd: &str) -> Option<i64> {
    Some(parse_ymd_days(due_ymd)? - parse_ymd_days(today_ymd)?)
}

pub fn format_reminder_timing(days_left: i64) -> String {
    if days_left < 0 {
        let overdue = -days_left;
        if overdue == 1 {
            "Overdue by 1 day".to_string()
        } else {
            format!("Overdue by {overdue} days")
        }
    } else if days_left == 0 {
        "Due today".to_string()
    } else if days_left == 1 {
        "Due tomorrow".to_string()
    } else {
        format!("Due in {days_left} days")
    }
}

pub fn format_short_ymd(ymd: &str) -> String {
    let mut parts = ymd.trim().split('-');
    let (Some(_y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return ymd.to_string();
    };
    let month = match m {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        "12" => "Dec",
        _ => return ymd.to_string(),
    };
    let day_num = d.parse::<u32>().map(|n| n.to_string()).unwrap_or_else(|_| d.to_string());
    format!("{month} {day_num}")
}

/// Formats a compact, front-loaded notification `(title, body)` so the task name
/// and timing/priority fit cleanly even in collapsed Android/HyperOS notifications.
pub fn format_notification_text(
    title: &str,
    days_left: i64,
    due_ymd: &str,
    priority: Option<Priority>,
    details: &str,
) -> (String, String) {
    let when = if days_left < 0 {
        format!("Overdue {}d", -days_left)
    } else if days_left == 0 {
        "Due today".to_string()
    } else if days_left == 1 {
        "Tomorrow".to_string()
    } else {
        format!("In {days_left}d")
    };

    let short_date = format_short_ymd(due_ymd);
    let prio_short = priority.map(|p| match p {
        Priority::High => "High",
        Priority::Medium => "Med",
        Priority::Low => "Low",
    });

    let summary = match prio_short {
        Some(p) => format!("{when} · {short_date} · {p}"),
        None => format!("{when} · {short_date}"),
    };

    let trimmed_details = details.trim();
    let body = if trimmed_details.is_empty() {
        summary
    } else {
        let preview: String = trimmed_details.chars().take(100).collect();
        format!("{summary}\n{preview}")
    };

    (title.to_string(), body)
}

/// Returns active tasks currently within their priority-based reminder window:
/// High = 7d, Medium = 5d, Low = 3d, None = 1d.
pub fn due_reminders(items: &[TodoItem], today_ymd: &str) -> Vec<ReminderEntry> {
    let mut reminders: Vec<ReminderEntry> = items
        .iter()
        .filter(|item| !item.deleted && !item.completed)
        .filter_map(|item| {
            let due = item.due_date.as_deref()?;
            let days_left = days_until_due(due, today_ymd)?;
            let lead_days = reminder_lead_days(item.priority);
            if days_left <= lead_days {
                Some(ReminderEntry {
                    item: item.clone(),
                    days_left,
                    lead_days,
                })
            } else {
                None
            }
        })
        .collect();

    reminders.sort_by(|a, b| {
        a.days_left
            .cmp(&b.days_left)
            .then_with(|| {
                let ra = a.item.priority.map(|p| p.rank()).unwrap_or(0);
                let rb = b.item.priority.map(|p| p.rank()).unwrap_or(0);
                rb.cmp(&ra)
            })
            .then_with(|| {
                a.item
                    .order
                    .partial_cmp(&b.item.order)
                    .unwrap_or(Ordering::Equal)
            })
    });

    reminders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_item(
        id: &str,
        title: &str,
        order: f64,
        created_at: i64,
        updated_at: i64,
    ) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            title: title.to_string(),
            details: String::new(),
            completed: false,
            due_date: None,
            priority: None,
            order,
            created_at,
            updated_at,
            deleted: false,
        }
    }

    #[test]
    fn deserialize_handles_missing_optional_fields() {
        let json = r#"{"items":[{"id":"1","title":"Buy milk"}]}"#;
        let store: TodoStore = serde_json::from_str(json).expect("valid json");
        assert_eq!(store.version, 1);
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].title, "Buy milk");
        assert!(!store.items[0].completed);
        assert!(!store.items[0].deleted);
        assert_eq!(store.items[0].due_date, None);
        assert_eq!(store.items[0].priority, None);
    }

    #[test]
    fn merge_stores_combines_disjoint_and_picks_newest() {
        let mut local_a = make_item("a", "Local A newer", 1000.0, 10, 200);
        local_a.details = "updated details".to_string();
        let local_only = make_item("c", "Local only", 3000.0, 30, 30);

        let remote_a = make_item("a", "Remote A older", 1000.0, 10, 100);
        let mut remote_b = make_item("b", "Remote B deleted", 2000.0, 20, 250);
        remote_b.deleted = true;
        let local_b = make_item("b", "Local B older", 2000.0, 20, 150);

        let local = TodoStore {
            version: 1,
            items: vec![local_a, local_b, local_only],
        };
        let remote = TodoStore {
            version: 1,
            items: vec![remote_a, remote_b],
        };

        let merged = merge_stores(&local, &remote);
        assert_eq!(merged.items.len(), 3);

        let a = merged.items.iter().find(|i| i.id == "a").unwrap();
        assert_eq!(a.title, "Local A newer");
        assert_eq!(a.details, "updated details");

        let b = merged.items.iter().find(|i| i.id == "b").unwrap();
        assert!(b.deleted);

        let c = merged.items.iter().find(|i| i.id == "c").unwrap();
        assert_eq!(c.title, "Local only");
    }

    #[test]
    fn merge_stores_tie_prefers_delete_and_newer_edit_resurrects() {
        let mut local_del = make_item("x", "Task X", 1000.0, 10, 100);
        local_del.deleted = true;
        let remote_keep = make_item("x", "Task X", 1000.0, 10, 100);

        let merged_tie = merge_stores(
            &TodoStore {
                version: 1,
                items: vec![local_del.clone()],
            },
            &TodoStore {
                version: 1,
                items: vec![remote_keep],
            },
        );
        assert!(merged_tie.items[0].deleted);

        let remote_newer = make_item("x", "Task X edited", 1000.0, 10, 200);
        let merged_resurrect = merge_stores(
            &TodoStore {
                version: 1,
                items: vec![local_del],
            },
            &TodoStore {
                version: 1,
                items: vec![remote_newer],
            },
        );
        assert!(!merged_resurrect.items[0].deleted);
        assert_eq!(merged_resurrect.items[0].title, "Task X edited");
    }

    #[test]
    fn sort_active_items_supports_all_modes() {
        let mut a = make_item("a", "No meta", 1000.0, 100, 100);
        a.priority = None;
        a.due_date = None;

        let mut b = make_item("b", "High later", 2000.0, 200, 200);
        b.priority = Some(Priority::High);
        b.due_date = Some("2026-12-20".to_string());

        let mut c = make_item("c", "Low soon", 3000.0, 300, 300);
        c.priority = Some(Priority::Low);
        c.due_date = Some("2026-12-10".to_string());

        let mut done = make_item("d", "Done", 500.0, 400, 400);
        done.completed = true;

        let items = vec![a, b, c, done];

        let manual: Vec<_> = sort_active_items(&items, SortMode::Manual)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(manual, vec!["a", "b", "c"]);

        let by_due: Vec<_> = sort_active_items(&items, SortMode::DueDate)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(by_due, vec!["c", "b", "a"]);

        let by_prio: Vec<_> = sort_active_items(&items, SortMode::Priority)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(by_prio, vec!["b", "c", "a"]);

        let by_newest: Vec<_> = sort_active_items(&items, SortMode::Newest)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(by_newest, vec!["c", "b", "a"]);
    }

    #[test]
    fn reorder_active_items_moves_up_and_down_and_preserves_completed() {
        let a = make_item("a", "A", 1000.0, 1, 1);
        let b = make_item("b", "B", 2000.0, 2, 2);
        let c = make_item("c", "C", 3000.0, 3, 3);
        let mut d = make_item("d", "Done", 4000.0, 4, 4);
        d.completed = true;

        let mut store = TodoStore {
            version: 1,
            items: vec![a, b, c, d],
        };

        assert!(reorder_active_items(&mut store, "c", "a", 500));
        let active: Vec<_> = sort_active_items(&store.items, SortMode::Manual)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(active, vec!["c", "a", "b"]);

        let done = completed_items(&store.items);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, "d");
        assert_eq!(done[0].updated_at, 4);

        assert!(reorder_active_items(&mut store, "c", "b", 600));
        let active2: Vec<_> = sort_active_items(&store.items, SortMode::Manual)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(active2, vec!["a", "b", "c"]);
    }

    #[test]
    fn parse_ymd_days_handles_leap_years_and_year_rollover() {
        let feb29 = parse_ymd_days("2024-02-29").unwrap();
        let mar01 = parse_ymd_days("2024-03-01").unwrap();
        assert_eq!(mar01 - feb29, 1);

        let dec31 = parse_ymd_days("2026-12-31").unwrap();
        let jan01 = parse_ymd_days("2027-01-01").unwrap();
        assert_eq!(jan01 - dec31, 1);

        assert_eq!(parse_ymd_days("bad-date"), None);
    }

    #[test]
    fn due_reminders_respects_priority_lead_windows() {
        let today = "2026-12-13";

        let mut none_1d = make_item("n1", "None 1d", 1000.0, 1, 1);
        none_1d.due_date = Some("2026-12-14".to_string());

        let mut none_2d = make_item("n2", "None 2d", 2000.0, 2, 2);
        none_2d.due_date = Some("2026-12-15".to_string());

        let mut low_3d = make_item("l3", "Low 3d", 3000.0, 3, 3);
        low_3d.priority = Some(Priority::Low);
        low_3d.due_date = Some("2026-12-16".to_string());

        let mut low_4d = make_item("l4", "Low 4d", 4000.0, 4, 4);
        low_4d.priority = Some(Priority::Low);
        low_4d.due_date = Some("2026-12-17".to_string());

        let mut med_5d = make_item("m5", "Med 5d", 5000.0, 5, 5);
        med_5d.priority = Some(Priority::Medium);
        med_5d.due_date = Some("2026-12-18".to_string());

        let mut med_6d = make_item("m6", "Med 6d", 6000.0, 6, 6);
        med_6d.priority = Some(Priority::Medium);
        med_6d.due_date = Some("2026-12-19".to_string());

        let mut high_7d = make_item("h7", "High 7d", 7000.0, 7, 7);
        high_7d.priority = Some(Priority::High);
        high_7d.due_date = Some("2026-12-20".to_string());

        let mut high_8d = make_item("h8", "High 8d", 8000.0, 8, 8);
        high_8d.priority = Some(Priority::High);
        high_8d.due_date = Some("2026-12-21".to_string());

        let mut done = make_item("done", "Done soon", 9000.0, 9, 9);
        done.priority = Some(Priority::High);
        done.due_date = Some("2026-12-13".to_string());
        done.completed = true;

        let reminders = due_reminders(
            &[
                none_1d, none_2d, low_3d, low_4d, med_5d, med_6d, high_7d, high_8d, done,
            ],
            today,
        );
        let ids: Vec<_> = reminders.iter().map(|r| r.item.id.as_str()).collect();
        assert_eq!(ids, vec!["n1", "l3", "m5", "h7"]);
        assert_eq!(reminders[0].days_left, 1);
        assert_eq!(reminders[0].lead_days, 1);
        assert_eq!(reminders[3].days_left, 7);
        assert_eq!(reminders[3].lead_days, 7);
    }

    #[test]
    fn format_notification_text_is_concise_and_front_loaded() {
        let (title, body) = format_notification_text(
            "CCA201 Asgmt",
            1,
            "2026-12-23",
            Some(Priority::Medium),
            "Submit PDF before midnight",
        );
        assert_eq!(title, "CCA201 Asgmt");
        assert_eq!(body, "Tomorrow · Dec 23 · Med\nSubmit PDF before midnight");

        let (title2, body2) = format_notification_text(
            "Pay rent",
            0,
            "2026-01-05",
            None,
            "",
        );
        assert_eq!(title2, "Pay rent");
        assert_eq!(body2, "Due today · Jan 5");
    }
}
