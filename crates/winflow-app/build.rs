//! Embeds Win32 icon, `VS_VERSION_INFO`, and application manifest into `winflow-app.exe`.

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let resources = rune_update::win_install::resources::Resources::new(
            std::path::Path::new("assets/winflow.ico"),
            std::path::Path::new("assets/winflow.manifest"),
            "winflow-app.exe",
            env!("CARGO_PKG_VERSION"),
        )
        .names(
            "Win-Flow — Offline Hindi, Hinglish & English Voice Dictation",
            "Win-Flow",
            "Win-Flow Contributors",
        );

        if let Err(err) = rune_update::win_install::resources::embed(&resources) {
            eprintln!("winflow-app build resource error: {err}");
            std::process::exit(1);
        }
    }
}
