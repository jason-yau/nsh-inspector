//! Open an inspectable window for a Rust app that has no development server.

use std::{
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use nsh_dev::DevServer;

use crate::attach::SessionInfo;

const CONNECT: Duration = Duration::from_secs(45);

pub struct Hosted {
    pub info: SessionInfo,
    _server: DevServer,
    child: Child,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn default_target() -> PathBuf {
    let cwd = env_dir();
    if is_app_dir(&cwd) && !is_inspector_dir(&cwd) {
        return cwd;
    }
    PathBuf::new()
}

pub fn open_inspectable(app_dir: &Path) -> Result<Hosted, String> {
    let app_dir = app_dir.canonicalize().map_err(|err| {
        crate::i18n::encode(
            "error.missing_dir",
            &[
                ("path", app_dir.display().to_string()),
                ("error", err.to_string()),
            ],
        )
    })?;
    if !is_app_dir(&app_dir) {
        return Err(crate::i18n::encode(
            "error.no_nsh_json",
            &[("path", app_dir.display().to_string())],
        ));
    }
    if !is_rust_app(&app_dir) {
        return Err(crate::i18n::encode("error.tsx_app", &[]));
    }
    let host = ensure_host(&app_dir)?;

    let token = random_token()?;
    let server = DevServer::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        // An empty version makes the development server send JS source, so the
        // inspector does not hard-code an engine bytecode version.
        "",
        Some(app_dir.clone()),
        |_| {},
    )
    .map_err(|err| crate::i18n::encode("error.dev_server", &[("error", err.to_string())]))?;
    server.set_attach_token(Some(token.clone()));
    server.publish_root();

    let url = format!("ws://{}{}", server.local_addr(), nsh_dev::protocol::WS_PATH);
    let log = app_dir.join("target/nsh-inspector-host.log");
    let _ = fs::create_dir_all(app_dir.join("target"));
    let log_file = fs::File::create(&log).ok();
    let mut command = Command::new(&host);
    command
        .env("NSH_DEV_APP_DIR", &app_dir)
        .args(["--dev-server", &url])
        .args(["--name", "NSH Inspector Target"])
        .stdin(Stdio::null());
    #[cfg(target_os = "macos")]
    command.args(["-ApplePersistenceIgnoreState", "YES"]);
    if let Some(file) = log_file {
        if let Ok(err) = file.try_clone() {
            command.stderr(Stdio::from(err));
        }
        command.stdout(Stdio::from(file));
    }
    let mut child = command.spawn().map_err(|err| {
        crate::i18n::encode(
            "error.spawn_host",
            &[
                ("path", host.display().to_string()),
                ("error", err.to_string()),
            ],
        )
    })?;

    let deadline = Instant::now() + CONNECT;
    while server.clients() == 0 {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(crate::i18n::encode(
                "error.host_exited",
                &[("status", status.to_string())],
            ));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(crate::i18n::encode("error.host_timeout", &[]));
        }
        thread::sleep(Duration::from_millis(40));
    }
    // The host still has to mount the root component after connecting; wait a
    // moment before attaching.
    thread::sleep(Duration::from_millis(1200));

    Ok(Hosted {
        info: SessionInfo {
            port: server.local_addr().port(),
            token,
            app: Some(app_dir),
        },
        _server: server,
        child,
    })
}

pub fn ensure_host(app_dir: &Path) -> Result<PathBuf, String> {
    let kind = host_kind();
    let manifest = app_dir.join(".nsh/rust/Cargo.toml");
    if !manifest.exists() {
        return find_host(app_dir).ok_or_else(|| crate::i18n::encode("error.no_workspace", &[]));
    }
    let package = host_package(app_dir).ok_or_else(|| {
        crate::i18n::encode("error.no_host_package", &[("kind", kind.to_owned())])
    })?;
    // Always rebuild: an older host (for example nsh 0.10) still
    // answers Ready, then drops LayoutTree as an unknown step.
    let status = Command::new("cargo")
        .args([
            "build",
            "--manifest-path",
            manifest
                .to_str()
                .ok_or_else(|| crate::i18n::encode("error.path_not_utf8", &[]))?,
            "-p",
            &package,
        ])
        .current_dir(app_dir)
        .status()
        .map_err(|err| crate::i18n::encode("error.build_host", &[("error", err.to_string())]))?;
    if !status.success() {
        return Err(crate::i18n::encode(
            "error.build_failed",
            &[("kind", kind.to_owned())],
        ));
    }
    find_host(app_dir)
        .ok_or_else(|| crate::i18n::encode("error.host_missing", &[("kind", kind.to_owned())]))
}

fn find_host(app_dir: &Path) -> Option<PathBuf> {
    let kind = host_kind();
    let mut dirs = vec![
        app_dir.join("target/debug"),
        app_dir.join(".nsh/rust/target/debug"),
    ];
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        dirs.push(PathBuf::from(target).join("debug"));
    }
    let mut matches: Vec<PathBuf> = dirs
        .into_iter()
        .filter_map(|debug| fs::read_dir(debug).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_host_binary(path, kind))
        .collect();
    matches.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    matches.pop()
}

fn is_host_binary(path: &Path, kind: &str) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name.ends_with(".d") || name.ends_with(".pdb") {
        return false;
    }
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    stem.contains(kind)
}

fn host_package(app_dir: &Path) -> Option<String> {
    let cargo = fs::read_to_string(
        app_dir
            .join(".nsh/rust")
            .join(host_kind())
            .join("Cargo.toml"),
    )
    .ok()?;
    cargo.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix("name = \"")
            .and_then(|rest| rest.strip_suffix('"'))
            .map(str::to_owned)
    })
}

fn host_kind() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos-host"
    } else if cfg!(target_os = "windows") {
        "windows-host"
    } else {
        "linux-host"
    }
}

fn is_app_dir(dir: &Path) -> bool {
    dir.join("nsh.json").is_file()
}

fn is_inspector_dir(dir: &Path) -> bool {
    fs::read_to_string(dir.join("nsh.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("id")?
                .as_str()
                .map(|id| id == "dev.nsh.inspector")
        })
        .unwrap_or(false)
}

fn is_rust_app(dir: &Path) -> bool {
    fs::read_to_string(dir.join("nsh.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.get("rust").cloned())
        .is_some()
}

fn env_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|err| crate::i18n::encode("error.token", &[("error", err.to_string())]))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
