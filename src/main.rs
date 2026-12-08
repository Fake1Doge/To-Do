mod app;
mod github;
mod models;
mod storage;

fn main() {
    leptos::mount::mount_to_body(app::App);
}
