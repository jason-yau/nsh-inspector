# NSH Inspector

A standalone inspector for local NSH development sessions. Attach to a running NSH app, browse the control tree on the left, and inspect the selected node's layout, styles, and text on the right. Selecting a node also draws a highlight on the target window.

It uses NSH's public attach protocol — the same `layoutTree` / `viewStyle` / `spanStyle` steps as `nsh test --attach`. It does not depend on a particular app, and it does not add inspector APIs to NSH.

[中文说明](docs/README.zh-CN.md)

## Support

| Scenario | Status |
| --- | --- |
| macOS development session: tree, styles, selection highlight | Supported |
| Windows development session: tree, styles, selection highlight | Supported |
| Linux X11 / Xwayland development session: tree, styles, selection highlight | Supported |
| Linux Wayland without Xwayland: tree and styles | Supported; window position and highlight are limited by the compositor, so highlight is currently off |
| Open an inspectable window for a Rust app | macOS / Windows / Linux; needs local `cargo`, and the app must already have generated `.nsh/rust` |
| TSX apps | Run `nsh run` in that directory first, then attach from the inspector |
| `nsh package` release builds and store packages | Not supported |
| iOS, Android, Web | Not supported |

The inspector currently follows the NSH `0.11` attach protocol. If the protocol or step names change, upgrade the inspector with NSH.

The highlight sits immediately above the target window. It does not cover other apps, and it does not paint over parts of the target that another window already covers. On macOS it stays on the target's Space and does not follow into another fullscreen Space.

## Install

You need:

- Rust 1.97 or newer
- The `nsh` command from [NSH](https://nsh.dev/docs/installation). Use the official installers. Do not `cargo install nsh`: that crates.io name belongs to a different shell project. NSH's CLI crate is `nsh-cli`, but `cargo install nsh-cli` builds the command alone, without the runtimes apps need.

Install from crates.io:

```sh
cargo install nsh-inspector
nsh-inspector
```

Run from this repository:

```sh
cargo run --release
```

A direct launch declares the overlay window capability used to draw the selection highlight.

## Usage

1. Start `nsh-inspector`. Use **English** or **中文** in the toolbar to switch the inspector language.
2. If the target is already running under `nsh run`, click **Refresh sessions**, then click that session to attach.
3. If the target is a Rust app, enter the app directory (the one that contains `nsh.json`) and click **Open inspectable window**. The app needs one successful `nsh run` first so `.nsh/rust` exists.
4. Select a node on the left, or click **Pick on target**, move over the target window to preview a control, then click to select it. Picking ends after that click. The right pane shows its properties; a desktop session also highlights that node on the target window.

Attach tokens come from `dev-sessions/*.attach` in the NSH cache directory:

- macOS: `~/Library/Caches/nsh`
- Linux: `$XDG_CACHE_HOME/nsh` or `~/.cache/nsh`
- Windows: `%LOCALAPPDATA%\nsh`

Set `NSH_CACHE` to override that directory.

## Development

```sh
cargo test
NSH_INSPECTOR_APP=/path/to/nsh-app cargo test -- --nocapture
```

The second command opens an inspectable host for the given app and reads its control tree. Default tests do not depend on a sample app.

## Release

Push a `v*` tag whose version matches `Cargo.toml`, for example `v0.1.1`. The [publish workflow](.github/workflows/publish.yml) tests the crate and publishes it to crates.io.

The crate is already on crates.io, so later releases use Trusted Publishing. On the crate's crates.io settings page, add a GitHub publisher for `jason-yau/nsh-inspector` and workflow `publish.yml`. Leave the environment empty.

## License

Apache-2.0
