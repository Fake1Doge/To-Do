mod app;
mod github;
mod models;
mod notify;
mod storage;

fn main() {
    leptos::mount::mount_to_body(app::App);
}
