//! What the graphical front-ends share: the installer (`manifest-gui`) and
//! System Snapshots (`manifest-snapshots`).

use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;

/// Run `job` on a worker thread, then `done` with its result on the GTK main
/// loop, so the window never freezes on something slow.
pub fn background<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    glib::spawn_future_local(async move {
        if let Ok(value) = gtk::gio::spawn_blocking(job).await {
            done(value);
        }
    });
}

pub fn toast(toasts: &adw::ToastOverlay, text: &str) {
    toasts.add_toast(adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(5).build());
}

pub fn info_row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).subtitle_selectable(true).build()
}
