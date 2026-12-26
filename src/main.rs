//! Run NSH Inspector on the local desktop backend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    platform::set_ui_sets(vec![
        nsh_base::registry_of([nsh_base::parts::core as nsh_base::parts::Part]),
        nsh_inspector::__nsh_native_module(),
    ]);
    let root = platform::Root::of::<nsh_inspector::App>()
        .app_id("dev.nsh.inspector")
        .app_info_json(
            r#"{"id":"dev.nsh.inspector","name":"NSH Inspector","version":"0.1.0","build":1}"#,
        )
        .capabilities_json(r#"{"windows":{"overlay":true}}"#)
        .translations_json(include_str!("../translations.json"));
    platform::run_app(
        platform::AppSource::Rust(root),
        platform::AppOptions {
            title: "NSH Inspector".to_owned(),
            app_id: "dev.nsh.inspector".to_owned(),
            size: (1180, 760),
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("NSH Inspector runs on macOS, Windows, or Linux.");
