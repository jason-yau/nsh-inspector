# NSH Inspector

独立的 NSH 开发会话检查器。附着本机正在跑的 NSH 应用，左侧看控件树，右侧看选中节点的布局、样式和文本；选中节点时，在目标窗口上画出高亮框。

它走 NSH 公开的开发附着协议（`nsh test --attach` 同一套 `layoutTree` / `viewStyle` / `spanStyle`），不依赖某个具体应用，也不往 NSH 里加检查器 API。

[English README](../README.md)

## 支持范围

| 场景 | 状态 |
| --- | --- |
| macOS 开发会话：树、样式、选中高亮 | 可用 |
| Windows 开发会话：树、样式、选中高亮 | 可用 |
| Linux X11 / Xwayland 开发会话：树、样式、选中高亮 | 可用 |
| Linux 纯 Wayland：树和样式 | 可用；窗口位置和高亮受合成器限制，当前不画高亮 |
| 给 Rust 应用打开检查窗口 | macOS / Windows / Linux，需要本机 `cargo`，且应用已生成 `.nsh/rust` |
| TSX 应用 | 先在该目录运行 `nsh run`，再在检查器里附着 |
| `nsh package` 正式包、商店包 | 不支持 |
| iOS、Android、Web | 不支持 |

当前按 NSH `0.11` 的附着协议编写。协议或步骤名变化后，需要一起升级检查器。

高亮框叠在目标窗口正上方：不盖住其他应用，目标被挡住的部分也不会被高亮盖住。macOS 上它留在目标所在的空间，不会跟进别的全屏空间。

## 安装

需要：

- Rust 1.97 或更新
- [NSH](https://nsh.dev/docs/installation) 的 `nsh` 命令。请用官方安装方式，不要 `cargo install nsh`：crates.io 上的 `nsh` 是另一个 shell 项目。CLI 的 crate 名是 `nsh-cli`，但 `cargo install nsh-cli` 只编译命令本身，不含应用运行时。

从 crates.io 安装：

```sh
cargo install nsh-inspector
nsh-inspector
```

从本仓库运行：

```sh
cargo run --release
```

直接启动时，检查器会声明 overlay 窗口能力，用来画选中高亮。

## 使用

1. 启动 `nsh-inspector`。工具栏里的 **English** / **中文** 可切换检查器语言。
2. 若目标已经在 `nsh run`，点「刷新会话」，再点对应会话附着。
3. 若目标是 Rust 应用，填应用目录（里面有 `nsh.json`），点「打开检查窗口」。应用需要先成功跑过一次 `nsh run`，以生成 `.nsh/rust` 开发宿主。
4. 在左侧选节点，或点「在目标上选取」，在目标窗口上移动鼠标预览控件，再点击选中。点选完成后会结束选取。右侧显示属性；桌面会话会在目标窗口上高亮该节点。

附着令牌来自 NSH 缓存目录里的 `dev-sessions/*.attach`：

- macOS：`~/Library/Caches/nsh`
- Linux：`$XDG_CACHE_HOME/nsh` 或 `~/.cache/nsh`
- Windows：`%LOCALAPPDATA%\nsh`

可用 `NSH_CACHE` 覆盖这个目录。

## 开发

```sh
cargo test
NSH_INSPECTOR_APP=/path/to/nsh-app cargo test -- --nocapture
```

后一条会为指定应用打开检查宿主，并读取控件树。默认测试不依赖任何示例应用。

## 发布

推送与 `Cargo.toml` 版本一致的 `v*` tag，例如 `v0.1.1`。[publish workflow](../.github/workflows/publish.yml) 会先测试，再发布到 crates.io。

这个 crate 已经在 crates.io 上，后续版本走 Trusted Publishing。在 crate 的 crates.io 设置页添加 GitHub publisher：仓库 `jason-yau/nsh-inspector`，workflow `publish.yml`，environment 留空。

## 许可证

Apache-2.0
