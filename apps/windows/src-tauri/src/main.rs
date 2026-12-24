#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let started_autostart = memoweave_desktop::has_autostart_arg(&args);
        let core = memoweave_app_runtime::desktop_root::startup(
            args,
            std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from),
        );
        memoweave_desktop::run_with_options(core, started_autostart);
    }
}
