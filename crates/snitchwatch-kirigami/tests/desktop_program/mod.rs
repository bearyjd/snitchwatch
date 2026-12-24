//! Not in `common`: the library's own tests include that, and would link the
//! library twice.

/// Names `/opt/chromium/chromium` by a desktop file, with the app index ready
/// before any row is drawn.
pub fn name_a_program_by_desktop_file() {
    let data = std::env::var_os("XDG_DATA_HOME").expect("isolated XDG_DATA_HOME");
    let apps = std::path::Path::new(&data).join("applications");
    std::fs::create_dir_all(&apps).expect("applications dir");
    std::fs::write(
        apps.join("chromium.desktop"),
        "[Desktop Entry]\nType=Application\nName=Chromium Web Browser\n\
         Exec=/opt/chromium/chromium %U\nIcon=chromium\n",
    )
    .expect("desktop file");
    let (ready, waited) = std::sync::mpsc::channel();
    snitchwatch_kirigami::app_icons::when_ready(move || {
        let _ = ready.send(());
    });
    snitchwatch_kirigami::app_icons::prewarm();
    waited
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("app index");
}
