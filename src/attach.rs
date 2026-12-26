//! Attach to a local NSH development session and read the control tree and
//! the selected node's styles.

use std::{
    env, fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};

use nsh_dev::{
    Attachment,
    protocol::{AccessibilityNode, LayoutNode, SpanStyle, TestStep, ViewLayout, ViewStyle},
};
use serde::Deserialize;

const STEP: Duration = Duration::from_secs(15);

/// A local development session that can be attached.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionInfo {
    pub port: u16,
    pub token: String,
    pub app: Option<PathBuf>,
}

/// One row of the control tree, flattened by depth.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreeRow {
    pub id: u32,
    pub depth: u32,
    pub kind: String,
    pub test_id: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub hidden: bool,
    pub clipped: bool,
    pub clips: bool,
    pub scroll: bool,
    pub child_count: usize,
}

/// Layout, styles, and text of the selected node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeDetail {
    pub selector: String,
    pub layout: Option<ViewLayout>,
    pub view_style: Option<ViewStyle>,
    pub span_style: Option<SpanStyle>,
    pub texts: Vec<String>,
    pub accessibility: Option<AccessibilityNode>,
    pub errors: Vec<String>,
}

/// The tree from one refresh.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub host: String,
    pub rows: Vec<TreeRow>,
}

/// A screen rectangle. Origin is the top-left of the primary display; y grows down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The selected node's highlight on screen, plus the outer bounds of its target window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Highlight {
    pub rect: ScreenRect,
    pub target: ScreenRect,
}

impl Highlight {
    /// Keep the highlight in the same place relative to the target after the window moves.
    pub fn moved_to(self, target: ScreenRect) -> Self {
        Self {
            rect: ScreenRect {
                x: self.rect.x + target.x - self.target.x,
                y: self.rect.y + target.y - self.target.y,
                width: self.rect.width,
                height: self.rect.height,
            },
            target,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowStateWire {
    visible: bool,
    bounds: BoundsWire,
    content_bounds: BoundsWire,
}

#[derive(Debug, Clone, Deserialize)]
struct BoundsWire {
    origin: PointWire,
    size: SizeWire,
}

#[derive(Debug, Clone, Deserialize)]
struct PointWire {
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, Deserialize)]
struct SizeWire {
    width: f32,
    height: f32,
}

impl BoundsWire {
    fn screen_rect(&self) -> ScreenRect {
        ScreenRect {
            x: self.origin.x,
            y: self.origin.y,
            width: self.size.width,
            height: self.size.height,
        }
    }
}

pub struct Session {
    attachment: Attachment,
    host_id: u64,
    host_name: String,
}

impl Session {
    pub fn connect(info: &SessionInfo) -> Result<Self, String> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, info.port));
        let (attachment, hosts) = Attachment::connect(addr, &info.token)?;
        let host = hosts.iter().rev().find(|host| host.steps).ok_or_else(|| {
            if hosts.is_empty() {
                crate::i18n::encode("error.no_host_window", &[])
            } else {
                crate::i18n::encode(
                    "error.hosts_no_steps",
                    &[(
                        "hosts",
                        hosts
                            .iter()
                            .map(|host| host.device.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                    )],
                )
            }
        })?;
        let session = Self {
            host_id: host.id,
            host_name: host.device.clone(),
            attachment,
        };
        session
            .attachment
            .step(
                session.host_id,
                TestStep::Ready { timeout_ms: 12_000 },
                Duration::from_secs(15),
            )
            .map_err(|err| crate::i18n::encode("error.host_not_ready", &[("error", err)]))?;
        Ok(session)
    }

    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let value = self
            .attachment
            .step(self.host_id, TestStep::LayoutTree, STEP)?;
        let nodes: Vec<LayoutNode> = serde_json::from_value(value).map_err(|err| {
            crate::i18n::encode("error.layout_tree", &[("error", err.to_string())])
        })?;
        Ok(Snapshot {
            host: self.host_name.clone(),
            rows: flatten(&nodes),
        })
    }

    pub fn detail(&self, id: u32) -> NodeDetail {
        let selector = format!("view:{id}");
        let mut detail = NodeDetail {
            selector: selector.clone(),
            ..NodeDetail::default()
        };
        match self.query::<Option<ViewLayout>>(TestStep::Layout {
            selector: selector.clone(),
        }) {
            Ok(layout) => detail.layout = layout,
            Err(err) => detail.errors.push(format!("layout: {err}")),
        }
        match self.query::<Option<ViewStyle>>(TestStep::ViewStyle {
            selector: selector.clone(),
        }) {
            Ok(style) => detail.view_style = style,
            Err(err) => detail.errors.push(format!("viewStyle: {err}")),
        }
        match self.query::<Vec<String>>(TestStep::Texts {
            selector: Some(selector.clone()),
        }) {
            Ok(texts) => detail.texts = texts,
            Err(err) => detail.errors.push(format!("texts: {err}")),
        }
        match self.query::<SpanStyle>(TestStep::SpanStyle {
            selector: selector.clone(),
        }) {
            Ok(style) => detail.span_style = Some(style),
            Err(_) => {}
        }
        match self.query::<Option<AccessibilityNode>>(TestStep::Accessibility {
            selector: Some(selector),
        }) {
            Ok(node) => detail.accessibility = node,
            Err(err) => detail.errors.push(format!("accessibility: {err}")),
        }
        detail
    }

    /// The target window's content area, used to place the pick overlay.
    pub fn content_frame(&self) -> Result<Option<Highlight>, String> {
        let Some(window) = self.target_window()? else {
            return Ok(None);
        };
        if !window.visible {
            return Ok(None);
        }
        let rect = window.content_bounds.screen_rect();
        if rect.width < 1.0 || rect.height < 1.0 {
            return Ok(None);
        }
        Ok(Some(Highlight {
            rect,
            target: window.bounds.screen_rect(),
        }))
    }

    /// Map the selected node's layout onto screen coordinates in the target window's content area.
    pub fn highlight(&self, id: u32) -> Result<Option<Highlight>, String> {
        let Some(window) = self.target_window()? else {
            return Ok(None);
        };
        if !window.visible {
            return Ok(None);
        }
        let selector = format!("view:{id}");
        let layout = self.query::<Option<ViewLayout>>(TestStep::Layout { selector })?;
        let Some(layout) = layout else {
            return Ok(None);
        };
        if layout.hidden || layout.width < 1.0 || layout.height < 1.0 {
            return Ok(None);
        }
        Ok(Some(Highlight {
            rect: ScreenRect {
                x: window.content_bounds.origin.x + layout.x,
                y: window.content_bounds.origin.y + layout.y,
                width: layout.width,
                height: layout.height,
            },
            target: window.bounds.screen_rect(),
        }))
    }

    fn target_window(&self) -> Result<Option<WindowStateWire>, String> {
        if let Some(state) = self.window_state("main")? {
            return Ok(Some(state));
        }
        let ids = self.query::<Vec<String>>(TestStep::WindowIds)?;
        for id in ids {
            if id == "main" {
                continue;
            }
            if let Some(state) = self.window_state(&id)? {
                return Ok(Some(state));
            }
        }
        Ok(None)
    }

    fn window_state(&self, id: &str) -> Result<Option<WindowStateWire>, String> {
        self.query(TestStep::WindowState { id: id.to_owned() })
    }

    fn query<T: serde::de::DeserializeOwned>(&self, step: TestStep) -> Result<T, String> {
        let value = self.attachment.step(self.host_id, step, STEP)?;
        serde_json::from_value(value)
            .map_err(|err| crate::i18n::encode("error.bad_value", &[("error", err.to_string())]))
    }
}

pub fn list_sessions() -> Vec<SessionInfo> {
    let dir = cache_dir().join("dev-sessions");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut sessions: Vec<SessionInfo> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let port: u16 = name.to_str()?.strip_suffix(".attach")?.parse().ok()?;
            let token = fs::read_to_string(entry.path()).ok()?;
            let app = fs::read(dir.join(format!("{port}.app")))
                .ok()
                .map(|bytes| PathBuf::from(String::from_utf8_lossy(&bytes).into_owned()));
            Some(SessionInfo {
                port,
                token: token.trim().to_owned(),
                app,
            })
        })
        .collect();
    sessions.sort_by_key(|session| session.port);
    sessions
}

pub fn cache_dir() -> PathBuf {
    if let Some(dir) = env::var_os("NSH_CACHE") {
        return PathBuf::from(dir);
    }
    platform_cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nsh")
}

fn platform_cache_dir() -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home.map(|home| home.join("Library/Caches"))
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|home| home.join(".cache")))
    }
}

pub fn session_label(info: &SessionInfo, unnamed: &str) -> String {
    match &info.app {
        Some(app) => format!("{}  ·  :{}", app_name(app), info.port),
        None => format!("{unnamed}  ·  :{}", info.port),
    }
}

fn app_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn flatten(nodes: &[LayoutNode]) -> Vec<TreeRow> {
    let mut children = vec![0usize; nodes.len()];
    let index: std::collections::HashMap<u32, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id, i))
        .collect();
    for node in nodes {
        if let Some(&parent) = index.get(&node.parent) {
            children[parent] += 1;
        }
    }
    let mut depth_of = std::collections::HashMap::new();
    let mut clip_of: std::collections::HashMap<u32, Option<(f32, f32, f32, f32)>> =
        std::collections::HashMap::new();
    nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let depth = index
                .get(&node.parent)
                .and_then(|parent| depth_of.get(&nodes[*parent].id).copied())
                .map(|depth: u32| depth + 1)
                .unwrap_or(0);
            depth_of.insert(node.id, depth);
            let parent_clip = index
                .get(&node.parent)
                .and_then(|parent| clip_of.get(&nodes[*parent].id).copied())
                .flatten();
            let clipped = parent_clip.is_some_and(|(l, t, r, b)| {
                node.x < l || node.y < t || node.x + node.width > r || node.y + node.height > b
            });
            let own = if node.clips || node.scroll {
                let rect = (node.x, node.y, node.x + node.width, node.y + node.height);
                Some(parent_clip.map_or(rect, |(l, t, r, b)| {
                    (l.max(rect.0), t.max(rect.1), r.min(rect.2), b.min(rect.3))
                }))
            } else {
                parent_clip
            };
            clip_of.insert(node.id, own);
            TreeRow {
                id: node.id,
                depth,
                kind: node.kind.clone(),
                test_id: node.test_id.clone(),
                x: node.x.round() as i32,
                y: node.y.round() as i32,
                width: node.width.round() as i32,
                height: node.height.round() as i32,
                hidden: node.hidden,
                clipped,
                clips: node.clips,
                scroll: node.scroll,
                child_count: children[i],
            }
        })
        .collect()
}

pub fn hex_color(color: u32) -> String {
    format!("#{color:08x}")
}

/// Deepest visible node under a point in the target window's content area.
pub fn hit_test(rows: &[TreeRow], x: f32, y: f32) -> Option<u32> {
    let visible = visible_hit_rects(rows);
    rows.iter()
        .zip(visible)
        .rev()
        .find_map(|(row, rect)| rect.filter(|rect| contains(*rect, x, y)).map(|_| row.id))
}

/// Visible, clip-aware frame of `id` in the target window's content area.
pub fn visible_frame(rows: &[TreeRow], id: u32) -> Option<(f32, f32, f32, f32)> {
    let visible = visible_hit_rects(rows);
    rows.iter()
        .zip(visible)
        .find(|(row, _)| row.id == id)
        .and_then(|(_, rect)| rect)
}

/// Ancestor ids of `id`, from the root down to its parent.
pub fn ancestors(rows: &[TreeRow], id: u32) -> Vec<u32> {
    let mut stack = Vec::new();
    for row in rows {
        stack.truncate(row.depth as usize);
        if row.id == id {
            return stack;
        }
        stack.push(row.id);
    }
    Vec::new()
}

fn visible_hit_rects(rows: &[TreeRow]) -> Vec<Option<(f32, f32, f32, f32)>> {
    let mut clip_at_depth: Vec<Option<(f32, f32, f32, f32)>> = Vec::new();
    let mut visible = Vec::with_capacity(rows.len());
    for row in rows {
        clip_at_depth.truncate(row.depth as usize);
        let parent_clip = clip_at_depth.last().copied().flatten();
        let frame = frame_of(row);
        let shown = if row.hidden || row.width <= 0 || row.height <= 0 {
            None
        } else {
            intersect(frame, parent_clip)
        };
        visible.push(shown);
        let own_clip = if row.clips || row.scroll {
            intersect(frame, parent_clip)
        } else {
            parent_clip
        };
        clip_at_depth.push(own_clip);
    }
    visible
}

fn frame_of(row: &TreeRow) -> (f32, f32, f32, f32) {
    (
        row.x as f32,
        row.y as f32,
        (row.x + row.width) as f32,
        (row.y + row.height) as f32,
    )
}

fn intersect(
    frame: (f32, f32, f32, f32),
    clip: Option<(f32, f32, f32, f32)>,
) -> Option<(f32, f32, f32, f32)> {
    let Some((cl, ct, cr, cb)) = clip else {
        return Some(frame);
    };
    let rect = (
        frame.0.max(cl),
        frame.1.max(ct),
        frame.2.min(cr),
        frame.3.min(cb),
    );
    (rect.0 < rect.2 && rect.1 < rect.3).then_some(rect)
}

fn contains(rect: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= rect.0 && y >= rect.1 && x < rect.2 && y < rect.3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_follows_the_target_window() {
        let highlight = Highlight {
            rect: ScreenRect {
                x: 120.0,
                y: 80.0,
                width: 40.0,
                height: 20.0,
            },
            target: ScreenRect {
                x: 100.0,
                y: 50.0,
                width: 800.0,
                height: 600.0,
            },
        };
        let moved = highlight.moved_to(ScreenRect {
            x: 140.0,
            y: 90.0,
            width: 800.0,
            height: 600.0,
        });
        assert_eq!(moved.rect.x, 160.0);
        assert_eq!(moved.rect.y, 120.0);
        assert_eq!(moved.rect.width, 40.0);
        assert_eq!(moved.target.x, 140.0);
    }

    #[test]
    fn cache_dir_ends_with_nsh() {
        assert!(cache_dir().ends_with("nsh"));
    }

    fn hit_row(
        id: u32,
        depth: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        clips: bool,
    ) -> TreeRow {
        TreeRow {
            id,
            depth,
            kind: "view".to_owned(),
            test_id: None,
            x,
            y,
            width,
            height,
            hidden: false,
            clipped: false,
            clips,
            scroll: false,
            child_count: 0,
        }
    }

    #[test]
    fn hit_test_picks_the_deepest_visible_node() {
        let rows = vec![
            hit_row(1, 0, 0, 0, 100, 100, false),
            hit_row(2, 1, 10, 10, 40, 40, false),
            hit_row(3, 2, 12, 12, 10, 10, false),
            hit_row(4, 1, 60, 10, 20, 20, false),
        ];
        assert_eq!(hit_test(&rows, 15.0, 15.0), Some(3));
        assert_eq!(hit_test(&rows, 25.0, 25.0), Some(2));
        assert_eq!(hit_test(&rows, 65.0, 15.0), Some(4));
        assert_eq!(hit_test(&rows, 90.0, 90.0), Some(1));
        assert_eq!(hit_test(&rows, 120.0, 10.0), None);
        assert_eq!(ancestors(&rows, 3), vec![1, 2]);
        assert_eq!(visible_frame(&rows, 3), Some((12.0, 12.0, 22.0, 22.0)));
    }

    #[test]
    fn hit_test_ignores_points_clipped_by_an_ancestor() {
        let rows = vec![
            hit_row(1, 0, 0, 0, 50, 50, true),
            hit_row(2, 1, 40, 40, 30, 30, false),
        ];
        assert_eq!(hit_test(&rows, 45.0, 45.0), Some(2));
        assert_eq!(hit_test(&rows, 60.0, 60.0), None);
    }
}
