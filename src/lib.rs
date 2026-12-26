//! Standalone NSH inspector: attach to a development session and show the
//! control tree plus the selected node's styles.

mod attach;
mod host;
mod i18n;
mod stack;

use std::{
    cell::RefCell,
    collections::HashSet,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use nsh_base::{button, input, theme};
use nsh_core::desktop::{
    WindowAttributes, WindowFrame, WindowKind, WindowPointerEvents, WindowPosition, Workspaces,
};
use nsh_core::element::desktop::{WindowRef, open_window, window as app_window};
use nsh_core::prelude::*;

use crate::attach::{
    Highlight, NodeDetail, ScreenRect, Session, SessionInfo, Snapshot, TreeRow, ancestors,
    hex_color, hit_test, list_sessions, session_label, visible_frame,
};
use crate::host::{default_target, open_inspectable};

#[native_module("nsh-inspector/native")]
fn ui_set(registry: &mut Registry) {
    registry.register::<App>();
}

#[derive(Clone)]
struct Model {
    sessions: Signal<Vec<SessionInfo>>,
    selected_session: Signal<Option<u16>>,
    target: Signal<String>,
    status: Signal<String>,
    host_name: Signal<String>,
    rows: Signal<Vec<TreeRow>>,
    collapsed: Signal<HashSet<u32>>,
    selected_node: Signal<Option<u32>>,
    detail: Signal<Option<NodeDetail>>,
    live: Signal<bool>,
    busy: Signal<bool>,
    picking: Signal<bool>,
    hovered: Rc<RefCell<Option<u32>>>,
    session: Arc<Mutex<Option<Session>>>,
    hosted: Arc<Mutex<Option<host::Hosted>>>,
    highlight: Rc<RefCell<Option<WindowRef>>>,
    highlight_geom: Rc<RefCell<Option<Highlight>>>,
    highlight_shown: Rc<RefCell<bool>>,
    picker: Rc<RefCell<Option<WindowRef>>>,
    picker_geom: Rc<RefCell<Option<Highlight>>>,
    picker_shown: Rc<RefCell<bool>>,
    tree_scroll: ElementRef,
}

const TREE_ROW_HEIGHT: f32 = 20.0;

impl Model {
    fn new() -> Self {
        Self {
            sessions: signal(list_sessions()),
            selected_session: signal(None),
            target: signal(default_target().display().to_string()),
            status: signal(i18n::encode("status.idle", &[])),
            host_name: signal(String::new()),
            rows: signal(Vec::new()),
            collapsed: signal(HashSet::new()),
            selected_node: signal(None),
            detail: signal(None),
            live: signal(true),
            busy: signal(false),
            picking: signal(false),
            hovered: Rc::new(RefCell::new(None)),
            session: Arc::new(Mutex::new(None)),
            hosted: Arc::new(Mutex::new(None)),
            highlight: Rc::new(RefCell::new(None)),
            highlight_geom: Rc::new(RefCell::new(None)),
            highlight_shown: Rc::new(RefCell::new(false)),
            picker: Rc::new(RefCell::new(None)),
            picker_geom: Rc::new(RefCell::new(None)),
            picker_shown: Rc::new(RefCell::new(false)),
            tree_scroll: element_ref(),
        }
    }
}

#[component]
pub fn App() -> impl IntoElement {
    let model = Model::new();
    start_live_refresh(model.clone());
    start_highlight(model.clone());
    start_picker(model.clone());
    let content = {
        let model = model.clone();
        move || inspector(model.clone())
    };
    app_window().id("main").content(content)
}

fn start_live_refresh(model: Model) {
    spawn(async move {
        loop {
            let _ = blocking(|| thread::sleep(Duration::from_millis(900))).await;
            if model.live.get_untracked() && !model.busy.get_untracked() {
                refresh_tree(model.clone(), false).await;
            }
        }
    });
}

fn start_highlight(model: Model) {
    spawn(async move {
        loop {
            let _ = blocking(|| thread::sleep(Duration::from_millis(120))).await;
            if !model.busy.get_untracked() {
                follow_highlight(model.clone());
                follow_picker(model.clone());
            }
        }
    });
}

fn start_picker(model: Model) {
    spawn(async move {
        loop {
            let _ = blocking(|| thread::sleep(Duration::from_millis(120))).await;
            if model.picking.get_untracked() && !model.busy.get_untracked() {
                update_picker(model.clone()).await;
            }
        }
    });
}

fn highlight_view() -> impl IntoElement {
    view()
        .flex_1()
        .border_2()
        .border_color(rgba(0x2563ebff))
        .bg(rgba(0x3b82f64d))
}

fn apply_highlight(model: &Model, highlight: Option<Highlight>) {
    let Some(highlight) = highlight else {
        if let Some(window) = model.highlight.borrow_mut().take() {
            window.close();
        }
        *model.highlight_geom.borrow_mut() = None;
        *model.highlight_shown.borrow_mut() = false;
        stack::reset();
        return;
    };
    *model.highlight_geom.borrow_mut() = Some(highlight);
    let Some(moved) = stack::follow(highlight) else {
        hide_highlight(model);
        return;
    };
    let rect = moved.rect;
    let frame = WindowFrame {
        x: Some(px(rect.x)),
        y: Some(px(rect.y)),
        width: Some(px(rect.width.max(1.0))),
        height: Some(px(rect.height.max(1.0))),
        animated: Some(false),
    };
    if let Some(window) = model.highlight.borrow().clone() {
        window.set_bounds(frame);
        present_highlight(model, &window);
        stack::restack(moved);
        return;
    }
    let opened = open_window(
        app_window()
            .id("highlight")
            .kind(WindowKind::Overlay)
            .attributes({
                let mut attributes = WindowAttributes::default();
                attributes.workspaces = Some(Workspaces::Current);
                attributes
            })
            .default_position(WindowPosition::At(point(px(rect.x), px(rect.y))))
            .default_size(size(px(rect.width.max(1.0)), px(rect.height.max(1.0))))
            .content(highlight_view),
    );
    if let Some(window) = opened {
        window.set_bounds(frame);
        present_highlight(model, &window);
        stack::restack(moved);
        *model.highlight.borrow_mut() = Some(window);
    }
}

fn hide_highlight(model: &Model) {
    if let Some(window) = model.highlight.borrow().clone() {
        window.hide();
    }
    *model.highlight_shown.borrow_mut() = false;
}

fn present_highlight(model: &Model, window: &WindowRef) {
    // `show` raises the window even when the inspector is in the background.
    // Call it only when the overlay is not actually visible.
    let state = window.state();
    if state.as_ref().is_some_and(|state| state.visible) {
        *model.highlight_shown.borrow_mut() = true;
        return;
    }
    let hidden = state.as_ref().is_some_and(|state| !state.visible);
    if hidden || !*model.highlight_shown.borrow() {
        window.show();
        *model.highlight_shown.borrow_mut() = true;
    }
}

fn follow_highlight(model: Model) {
    let Some(highlight) = *model.highlight_geom.borrow() else {
        return;
    };
    apply_highlight(&model, Some(highlight));
}

fn picker_view(model: Model) -> impl IntoElement {
    view()
        .flex_1()
        .cursor_pointer()
        .bg(rgba(0x2563eb14))
        .on_mouse_move({
            let model = model.clone();
            move |event: &MouseEvent| {
                hover_at(model.clone(), event.position.x.0, event.position.y.0);
            }
        })
        .on_mouse_leave({
            let model = model.clone();
            move |_: &MouseEvent| clear_hover(model.clone())
        })
        .on_press({
            let model = model.clone();
            move |event: &PressEvent| {
                pick_at(model.clone(), event.position.x.0, event.position.y.0);
            }
        })
}

fn apply_picker(model: &Model, frame: Option<Highlight>) {
    let Some(frame) = frame else {
        hide_picker(model);
        return;
    };
    *model.picker_geom.borrow_mut() = Some(frame);
    let Some(moved) = stack::follow(frame) else {
        hide_picker(model);
        return;
    };
    let rect = moved.rect;
    let window_frame = WindowFrame {
        x: Some(px(rect.x)),
        y: Some(px(rect.y)),
        width: Some(px(rect.width.max(1.0))),
        height: Some(px(rect.height.max(1.0))),
        animated: Some(false),
    };
    if let Some(window) = model.picker.borrow().clone() {
        window.set_bounds(window_frame);
        present_picker(model, &window);
        stack::restack_picker(moved);
        return;
    }
    let opened = open_window(
        app_window()
            .id("picker")
            .kind(WindowKind::Overlay)
            .attributes({
                let mut attributes = WindowAttributes::default();
                attributes.workspaces = Some(Workspaces::Current);
                attributes.pointer_events = Some(WindowPointerEvents::Auto);
                attributes
            })
            .default_position(WindowPosition::At(point(px(rect.x), px(rect.y))))
            .default_size(size(px(rect.width.max(1.0)), px(rect.height.max(1.0))))
            .content({
                let model = model.clone();
                move || picker_view(model.clone())
            }),
    );
    if let Some(window) = opened {
        window.set_bounds(window_frame);
        present_picker(model, &window);
        stack::restack_picker(moved);
        *model.picker.borrow_mut() = Some(window);
    }
}

fn hide_picker(model: &Model) {
    if let Some(window) = model.picker.borrow().clone() {
        window.hide();
    }
    *model.picker_shown.borrow_mut() = false;
    *model.hovered.borrow_mut() = None;
}

fn present_picker(model: &Model, window: &WindowRef) {
    let state = window.state();
    if state.as_ref().is_some_and(|state| state.visible) {
        *model.picker_shown.borrow_mut() = true;
        return;
    }
    let hidden = state.as_ref().is_some_and(|state| !state.visible);
    if hidden || !*model.picker_shown.borrow() {
        window.show();
        *model.picker_shown.borrow_mut() = true;
    }
}

fn follow_picker(model: Model) {
    if !model.picking.get_untracked() {
        return;
    }
    let Some(frame) = *model.picker_geom.borrow() else {
        return;
    };
    apply_picker(&model, Some(frame));
}

async fn update_picker(model: Model) {
    if !model.picking.get_untracked() || !session_connected(&model) {
        hide_picker(&model);
        return;
    }
    let session = model.session.clone();
    let frame = blocking(move || {
        let Ok(guard) = session.lock() else {
            return Ok(None);
        };
        match guard.as_ref() {
            Some(session) => session.content_frame(),
            None => Ok(None),
        }
    })
    .await;
    if !model.picking.get_untracked() {
        // pick_at hides the overlay after the click finishes.
        return;
    }
    match frame {
        Ok(Ok(frame)) => apply_picker(&model, frame),
        _ => hide_picker(&model),
    }
}

fn hover_at(model: Model, x: f32, y: f32) {
    if !model.picking.get_untracked() {
        return;
    }
    let id = hit_test(&model.rows.get_untracked(), x, y);
    if *model.hovered.borrow() == id {
        return;
    }
    *model.hovered.borrow_mut() = id;
    if id.is_some() {
        show_hover_highlight(&model);
    } else {
        spawn(async move {
            update_highlight(model).await;
        });
    }
}

fn clear_hover(model: Model) {
    if model.hovered.borrow().is_none() {
        return;
    }
    *model.hovered.borrow_mut() = None;
    spawn(async move {
        update_highlight(model).await;
    });
}

fn show_hover_highlight(model: &Model) {
    let Some(id) = *model.hovered.borrow() else {
        return;
    };
    if let Some(highlight) = hover_highlight(model, id) {
        apply_highlight(model, Some(highlight));
    }
}

fn hover_highlight(model: &Model, id: u32) -> Option<Highlight> {
    let frame = (*model.picker_geom.borrow())?;
    let (x, y, right, bottom) = visible_frame(&model.rows.get_untracked(), id)?;
    let width = right - x;
    let height = bottom - y;
    if width < 1.0 || height < 1.0 {
        return None;
    }
    Some(Highlight {
        rect: ScreenRect {
            x: frame.rect.x + x,
            y: frame.rect.y + y,
            width,
            height,
        },
        target: frame.target,
    })
}

fn pick_at(model: Model, x: f32, y: f32) {
    let rows = model.rows.get_untracked();
    let Some(id) = hit_test(&rows, x, y) else {
        model.status.set(i18n::encode("pick_missed", &[]));
        return;
    };
    model.collapsed.update(|collapsed| {
        for ancestor in ancestors(&rows, id) {
            collapsed.remove(&ancestor);
        }
    });
    *model.hovered.borrow_mut() = None;
    model.picking.set(false);
    // Keep the overlay up until the click finishes so the target does not
    // receive the same press.
    let hide = model.clone();
    spawn(async move {
        let _ = blocking(|| thread::sleep(Duration::from_millis(80))).await;
        hide_picker(&hide);
    });
    model
        .status
        .set(i18n::encode("picked_node", &[("id", id.to_string())]));
    let reveal = model.clone();
    select_node(model, id);
    reveal_tree_selection(reveal, id);
}

fn toggle_picking(model: Model) {
    if !session_connected(&model) {
        model.status.set(i18n::encode("not_attached", &[]));
        return;
    }
    let picking = !model.picking.get_untracked();
    model.picking.set(picking);
    if picking {
        model.status.set(i18n::encode("pick_hint", &[]));
        spawn(async move {
            update_picker(model).await;
        });
    } else {
        hide_picker(&model);
        model.status.set(i18n::encode("pick_stopped", &[]));
        spawn(async move {
            update_highlight(model).await;
        });
    }
}

async fn update_highlight(model: Model) {
    if model.picking.get_untracked()
        && let Some(id) = *model.hovered.borrow()
    {
        if let Some(highlight) = hover_highlight(&model, id) {
            apply_highlight(&model, Some(highlight));
            return;
        }
    }
    let Some(id) = model.selected_node.get_untracked() else {
        apply_highlight(&model, None);
        return;
    };
    if !session_connected(&model) {
        apply_highlight(&model, None);
        return;
    }
    let session = model.session.clone();
    let highlight = blocking(move || {
        let Ok(guard) = session.lock() else {
            return Ok(None);
        };
        match guard.as_ref() {
            Some(session) => session.highlight(id),
            None => Ok(None),
        }
    })
    .await;
    if model.selected_node.get_untracked() != Some(id) {
        return;
    }
    match highlight {
        Ok(Ok(highlight)) => apply_highlight(&model, highlight),
        _ => apply_highlight(&model, None),
    }
}

fn session_connected(model: &Model) -> bool {
    model
        .session
        .lock()
        .ok()
        .is_some_and(|guard| guard.is_some())
}

fn inspector(model: Model) -> impl IntoElement {
    view()
        .flex_1()
        .flex_col()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(toolbar(model.clone()))
        .child(
            view()
                .flex_1()
                .flex_row()
                .child(tree_pane(model.clone()))
                .child(detail_pane(model)),
        )
}

fn toolbar(model: Model) -> impl IntoElement {
    view()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text("NSH Inspector")
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    text(move || model.host_name.get())
                        .text_size(px(12.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(view().flex_1())
                .child(action_button(move || nsh_core::t!("refresh_sessions"), {
                    let model = model.clone();
                    move || {
                        model.sessions.set(list_sessions());
                        model.status.set(i18n::encode(
                            "sessions_found",
                            &[("count", model.sessions.get_untracked().len().to_string())],
                        ));
                    }
                }))
                .child(action_button(move || nsh_core::t!("refresh_tree"), {
                    let model = model.clone();
                    move || refresh_now(model.clone(), true)
                }))
                .child(action_button(
                    move || {
                        if model.live.get() {
                            nsh_core::t!("pause_refresh")
                        } else {
                            nsh_core::t!("resume_refresh")
                        }
                    },
                    {
                        let model = model.clone();
                        move || model.live.update(|live| *live = !*live)
                    },
                ))
                .child(action_button(
                    move || {
                        if model.picking.get() {
                            nsh_core::t!("stop_pick")
                        } else {
                            nsh_core::t!("pick_on_target")
                        }
                    },
                    {
                        let model = model.clone();
                        move || toggle_picking(model.clone())
                    },
                ))
                .child(language_switch()),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    input()
                        .flex_1()
                        .value(move || model.target.get())
                        .placeholder(move || nsh_core::t!("target_placeholder"))
                        .on_change({
                            let model = model.clone();
                            move |value: &str| model.target.set(value.to_owned())
                        }),
                )
                .child(action_button(move || nsh_core::t!("open_inspectable"), {
                    let model = model.clone();
                    move || open_target(model.clone())
                })),
        )
        .child(session_row(model.clone()))
        .child(
            text(move || i18n::localize(&model.status.get()))
                .text_size(px(12.0))
                .text_color(move || theme().muted_foreground),
        )
}

fn session_row(model: Model) -> impl IntoElement {
    view().flex_row().flex_wrap().gap_2().child(each(
        move || model.sessions.get(),
        |info: &SessionInfo| info.port,
        {
            let model = model.clone();
            move |info, _| {
                let info: SessionInfo = info.get();
                let port = info.port;
                let selected = model.selected_session.get() == Some(port);
                let info_for_label = info.clone();
                button()
                    .selected(selected)
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(move || {
                        if selected {
                            theme().primary
                        } else {
                            theme().secondary
                        }
                    })
                    .on_press({
                        let model = model.clone();
                        let info = info.clone();
                        move || attach_session(model.clone(), info.clone())
                    })
                    .child(
                        text(move || session_label(&info_for_label, &nsh_core::t!("session")))
                            .text_size(px(12.0))
                            .text_color(move || {
                                if selected {
                                    theme().primary_foreground
                                } else {
                                    theme().foreground
                                }
                            }),
                    )
            }
        },
    ))
}

fn tree_pane(model: Model) -> impl IntoElement {
    view()
        .w(px(460.0))
        .flex_col()
        .border_r_1()
        .border_color(move || theme().border)
        .child(
            view().h(px(32.0)).px_3().flex_row().items_center().child(
                text(move || nsh_core::t!("tree_heading", count = model.rows.get().len()))
                    .text_size(px(12.0))
                    .text_color(move || theme().muted_foreground),
            ),
        )
        .child(
            scroll()
                .flex_1()
                .element_ref(&model.tree_scroll)
                .child(view().flex_col().child(each(
                    move || visible_rows(&model.rows.get(), &model.collapsed.get()),
                    |row: &TreeRow| row.id,
                    {
                        let model = model.clone();
                        move |row, _| tree_row(model.clone(), row)
                    },
                ))),
        )
}

fn visible_rows(rows: &[TreeRow], collapsed: &HashSet<u32>) -> Vec<TreeRow> {
    let mut visible = Vec::new();
    let mut hide_below = None;
    for row in rows {
        if let Some(depth) = hide_below {
            if row.depth > depth {
                continue;
            }
            hide_below = None;
        }
        visible.push(row.clone());
        if row.child_count > 0 && collapsed.contains(&row.id) {
            hide_below = Some(row.depth);
        }
    }
    visible
}

fn tree_row(model: Model, row: ReadSignal<TreeRow>) -> impl IntoElement {
    let id = row.get_untracked().id;
    let folder = row.get_untracked().child_count > 0;
    view()
        .flex_row()
        .items_center()
        .h(px(TREE_ROW_HEIGHT))
        .pl(move || px(6.0 + row.get().depth as f32 * 12.0))
        .pr_2()
        .bg({
            let model = model.clone();
            move || {
                if model.selected_node.get() == Some(id) {
                    theme().accent
                } else {
                    theme().background
                }
            }
        })
        .hover(|style| style.bg(theme().secondary))
        .on_press({
            let model = model.clone();
            move || select_node(model.clone(), id)
        })
        .child(
            view()
                .w(px(18.0))
                .h(px(TREE_ROW_HEIGHT))
                .items_center()
                .justify_center()
                .when(folder, {
                    let model = model.clone();
                    move |el| {
                        let model_for_press = model.clone();
                        el.on_press(move || toggle_collapsed(model_for_press.clone(), id))
                            .child(
                                text(move || {
                                    if model.collapsed.get().contains(&id) {
                                        "▸"
                                    } else {
                                        "▾"
                                    }
                                })
                                .text_size(px(14.0))
                                .text_color(move || theme().muted_foreground),
                            )
                    }
                }),
        )
        .child(
            text(move || {
                let row = row.get();
                match &row.test_id {
                    Some(test_id) => format!("{}  #{test_id}", row.kind),
                    None => format!("{}  view:{}", row.kind, row.id),
                }
            })
            .flex_1()
            .text_size(px(11.0))
            .font_weight(if row.get_untracked().test_id.is_some() {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            }),
        )
        .child(
            text(move || {
                let row = row.get();
                format!(
                    "{}×{}  @ {},{}{}{}",
                    row.width,
                    row.height,
                    row.x,
                    row.y,
                    if row.hidden { "  hidden" } else { "" },
                    if row.clipped { "  clipped" } else { "" },
                )
            })
            .text_size(px(10.0))
            .text_color(move || theme().muted_foreground),
        )
}

fn toggle_collapsed(model: Model, id: u32) {
    model.collapsed.update(|collapsed| {
        if !collapsed.remove(&id) {
            collapsed.insert(id);
        }
    });
}

fn detail_pane(model: Model) -> impl IntoElement {
    scroll().flex_1().child(
        view()
            .flex_col()
            .gap_3()
            .p_3()
            .child(
                text(move || nsh_core::t!("properties"))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(dynamic({
                let model = model.clone();
                move || detail_content(model.clone())
            })),
    )
}

fn detail_content(model: Model) -> AnyElement {
    if model.selected_node.get().is_none() {
        return text(move || nsh_core::t!("pick_node"))
            .text_size(px(12.0))
            .text_color(move || theme().muted_foreground)
            .into_element();
    }
    if model.detail.get().is_none() {
        return text(move || nsh_core::t!("loading_style"))
            .text_size(px(12.0))
            .text_color(move || theme().muted_foreground)
            .into_element();
    }
    detail_body(model).into_element()
}

fn detail_body(model: Model) -> impl IntoElement {
    let detail = model.detail.get().unwrap_or_default();
    let row = model
        .selected_node
        .get()
        .and_then(|id| model.rows.get().into_iter().find(|row| row.id == id));
    let mut lines = Vec::new();
    if let Some(row) = row {
        lines.push((
            nsh_core::t!("node"),
            format!("{}  view:{}", row.kind, row.id),
        ));
        lines.push((
            "testID".to_owned(),
            row.test_id.clone().unwrap_or_else(|| nsh_core::t!("none")),
        ));
        lines.push((
            "frame".to_owned(),
            format!(
                "x {}  y {}  w {}  h {}",
                row.x, row.y, row.width, row.height
            ),
        ));
        lines.push((
            nsh_core::t!("state"),
            format!(
                "hidden={}  clipped={}  clips={}  scroll={}  children={}",
                row.hidden, row.clipped, row.clips, row.scroll, row.child_count
            ),
        ));
    }
    lines.push(("selector".to_owned(), detail.selector.clone()));
    if let Some(layout) = &detail.layout {
        lines.push((
            "layout".to_owned(),
            format!(
                "x {:.1}  y {:.1}  w {:.1}  h {:.1}  hidden={}  clipped={}",
                layout.x, layout.y, layout.width, layout.height, layout.hidden, layout.clipped
            ),
        ));
    }
    if let Some(style) = &detail.view_style {
        lines.push((
            "background".to_owned(),
            style
                .background_color
                .map(hex_color)
                .unwrap_or_else(|| "transparent".to_owned()),
        ));
        lines.push((
            "opacity".to_owned(),
            format!(
                "{:.2}  effective {:.2}",
                style.opacity, style.effective_opacity
            ),
        ));
        lines.push((
            "cornerRadii".to_owned(),
            format!("{:?}", style.corner_radii),
        ));
        lines.push((
            "borderWidths".to_owned(),
            format!("{:?}", style.border_widths),
        ));
        lines.push((
            "borderColors".to_owned(),
            style
                .border_colors
                .iter()
                .map(|color| hex_color(*color))
                .collect::<Vec<_>>()
                .join("  "),
        ));
        if !style.box_shadow.is_empty() {
            lines.push((
                "boxShadow".to_owned(),
                style
                    .box_shadow
                    .iter()
                    .map(|shadow| {
                        format!(
                            "{} {},{} blur {} spread {}{}",
                            hex_color(shadow.color),
                            shadow.x,
                            shadow.y,
                            shadow.blur,
                            shadow.spread,
                            if shadow.inset { " inset" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" | "),
            ));
        }
    }
    if !detail.texts.is_empty() {
        lines.push(("texts".to_owned(), detail.texts.join(" | ")));
    }
    if let Some(span) = &detail.span_style {
        lines.push((
            "span".to_owned(),
            format!(
                "color {}  size {:.1}  weight {}  italic={}  underline={}  lineThrough={}  family {}",
                hex_color(span.color),
                span.font_size,
                span.font_weight,
                span.italic,
                span.underline,
                span.line_through,
                span.font_family.clone().unwrap_or_else(|| "system".to_owned())
            ),
        ));
    }
    if let Some(ax) = &detail.accessibility {
        lines.push((
            "accessibility".to_owned(),
            format!(
                "role {}  label {}  name {}  disabled={}  selected={}",
                ax.role.clone().unwrap_or_else(|| "-".to_owned()),
                ax.label.clone().unwrap_or_else(|| "-".to_owned()),
                ax.name,
                ax.disabled,
                ax.selected
            ),
        ));
    }
    for err in &detail.errors {
        lines.push((nsh_core::t!("read_failed"), i18n::localize(err)));
    }

    view()
        .flex_col()
        .gap_2()
        .children(lines.into_iter().map(|(key, value)| {
            view()
                .flex_col()
                .gap_1()
                .child(
                    text(key)
                        .text_size(px(11.0))
                        .text_color(move || theme().muted_foreground),
                )
                .child(text(value).text_size(px(12.0)))
        }))
}

fn language_switch() -> impl IntoElement {
    view()
        .flex_row()
        .gap_1()
        .child(language_button("lang.en", false))
        .child(language_button("lang.zh", true))
}

fn language_button(key: &'static str, chinese: bool) -> impl IntoElement {
    button()
        .selected(move || i18n::is_chinese() == chinese)
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .bg(move || {
            if i18n::is_chinese() == chinese {
                theme().primary
            } else {
                theme().secondary
            }
        })
        .on_press(move || {
            if chinese {
                i18n::use_chinese();
            } else {
                i18n::use_english();
            }
        })
        .child(
            text(move || nsh_core::t!(key))
                .text_size(px(12.0))
                .text_color(move || {
                    if i18n::is_chinese() == chinese {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                }),
        )
}

fn action_button(
    label: impl IntoReactive<SharedString> + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .bg(move || theme().secondary)
        .on_press(on_press)
        .child(text(label).text_size(px(12.0)))
}

fn attach_session(model: Model, info: SessionInfo) {
    model.busy.set(true);
    model.status.set(i18n::encode(
        "attaching",
        &[("port", info.port.to_string())],
    ));
    spawn(async move {
        let result = blocking({
            let info = info.clone();
            move || Session::connect(&info)
        })
        .await;
        match result {
            Ok(Ok(session)) => {
                model.selected_session.set(Some(info.port));
                model.collapsed.set(HashSet::new());
                if let Ok(mut slot) = model.session.lock() {
                    *slot = Some(session);
                }
                refresh_tree(model.clone(), true).await;
            }
            Ok(Err(err)) => {
                model.status.set(err);
                model.busy.set(false);
            }
            Err(err) => {
                model.status.set(err.to_string());
                model.busy.set(false);
            }
        }
    });
}

fn open_target(model: Model) {
    model.busy.set(true);
    model.status.set(i18n::encode("opening_inspectable", &[]));
    spawn(async move {
        let dir = model.target.get_untracked();
        let result = blocking(move || open_inspectable(std::path::Path::new(&dir))).await;
        match result {
            Ok(Ok(hosted)) => {
                let info = hosted.info.clone();
                if let Ok(mut slot) = model.hosted.lock() {
                    *slot = Some(hosted);
                }
                model.sessions.set(list_sessions());
                attach_session(model, info);
            }
            Ok(Err(err)) => {
                model.status.set(err);
                model.busy.set(false);
            }
            Err(err) => {
                model.status.set(err.to_string());
                model.busy.set(false);
            }
        }
    });
}

fn refresh_now(model: Model, announce: bool) {
    spawn(async move {
        refresh_tree(model, announce).await;
    });
}

async fn refresh_tree(model: Model, announce: bool) {
    if !session_connected(&model) {
        if announce {
            model.status.set(i18n::encode("not_attached", &[]));
        }
        hide_picker(&model);
        model.busy.set(false);
        return;
    }
    let session = model.session.clone();
    let snapshot = blocking(move || {
        let Ok(guard) = session.lock() else {
            return Err(i18n::encode("lock_failed", &[]));
        };
        match guard.as_ref() {
            Some(session) => session.snapshot(),
            None => Err(i18n::encode("not_attached", &[])),
        }
    })
    .await;
    match snapshot {
        Ok(Ok(Snapshot { host, rows })) => {
            let selected = model.selected_node.get_untracked();
            model.host_name.set(host.clone());
            model.rows.set(rows.clone());
            if announce {
                model.status.set(i18n::encode(
                    "read_nodes",
                    &[("host", host.clone()), ("count", rows.len().to_string())],
                ));
            }
            let keep = selected.filter(|id| rows.iter().any(|row| row.id == *id));
            let next = keep.or_else(|| {
                rows.iter()
                    .find(|row| row.width > 0 && row.height > 0)
                    .map(|row| row.id)
            });
            if let Some(id) = next {
                if selected != Some(id) {
                    model.selected_node.set(Some(id));
                    load_detail(model.clone(), id).await;
                } else {
                    update_highlight(model.clone()).await;
                }
            } else {
                model.selected_node.set(None);
                apply_highlight(&model, None);
            }
        }
        Ok(Err(err)) => {
            if announce || model.live.get_untracked() {
                model.status.set(err);
            }
        }
        Err(err) => {
            if announce {
                model.status.set(err.to_string());
            }
        }
    }
    model.busy.set(false);
}

fn tree_reveal_offset(index: usize, count: usize, viewport: f32) -> f32 {
    let item_top = index as f32 * TREE_ROW_HEIGHT;
    let content = count as f32 * TREE_ROW_HEIGHT;
    let centered = item_top - (viewport - TREE_ROW_HEIGHT) / 2.0;
    let max_offset = (content - viewport).max(0.0);
    centered.clamp(0.0, max_offset)
}

fn reveal_tree_selection(model: Model, id: u32) {
    spawn(async move {
        let mut last = None;
        // Keep adjusting briefly: expanding ancestors or a refresh can
        // change the selected row's place in the tree.
        for _ in 0..70 {
            let _ = blocking(|| thread::sleep(Duration::from_millis(16))).await;
            if model.selected_node.get_untracked() != Some(id) {
                return;
            }
            let Some(measurement) = model.tree_scroll.measure().await else {
                continue;
            };
            let viewport = measurement.frame.size.height.0;
            if viewport < TREE_ROW_HEIGHT {
                continue;
            }
            let rows = visible_rows(
                &model.rows.get_untracked(),
                &model.collapsed.get_untracked(),
            );
            let Some(index) = rows.iter().position(|row| row.id == id) else {
                continue;
            };
            let stamp = (index, rows.len(), viewport.round() as i32);
            if last == Some(stamp) {
                continue;
            }
            let animate = last.is_none();
            last = Some(stamp);
            let offset = tree_reveal_offset(index, rows.len(), viewport);
            model
                .tree_scroll
                .scroll_to(point(px(0.0), px(offset)), animate);
        }
    });
}

fn select_node(model: Model, id: u32) {
    model.selected_node.set(Some(id));
    model.detail.set(None);
    spawn(async move {
        load_detail(model, id).await;
    });
}

async fn load_detail(model: Model, id: u32) {
    let session = model.session.clone();
    let detail = blocking(move || {
        let Ok(guard) = session.lock() else {
            return None;
        };
        guard.as_ref().map(|session| session.detail(id))
    })
    .await;
    if model.selected_node.get_untracked() != Some(id) {
        return;
    }
    if let Ok(Some(detail)) = detail {
        model.detail.set(Some(detail));
    }
    update_highlight(model).await;
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::attach::{Session, TreeRow};
    use crate::host::open_inspectable;

    use super::{TREE_ROW_HEIGHT, tree_reveal_offset, visible_rows};

    fn row(id: u32, depth: u32, child_count: usize) -> TreeRow {
        TreeRow {
            id,
            depth,
            kind: "view".to_owned(),
            test_id: None,
            x: 0,
            y: 0,
            width: 10,
            height: 10,
            hidden: false,
            clipped: false,
            clips: false,
            scroll: false,
            child_count,
        }
    }

    #[test]
    fn collapsed_nodes_hide_their_descendants() {
        let rows = vec![
            row(1, 0, 2),
            row(2, 1, 1),
            row(3, 2, 0),
            row(4, 1, 0),
            row(5, 0, 0),
        ];
        let collapsed = HashSet::from([1]);
        let visible: Vec<u32> = visible_rows(&rows, &collapsed)
            .into_iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(visible, vec![1, 5]);

        let collapsed = HashSet::from([2]);
        let visible: Vec<u32> = visible_rows(&rows, &collapsed)
            .into_iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(visible, vec![1, 2, 4, 5]);
    }

    #[test]
    fn picked_tree_row_centers_or_stays_visible() {
        let viewport = TREE_ROW_HEIGHT * 10.0;
        assert_eq!(tree_reveal_offset(20, 40, viewport), TREE_ROW_HEIGHT * 15.5);
        assert_eq!(tree_reveal_offset(1, 40, viewport), 0.0);
        assert_eq!(
            tree_reveal_offset(39, 40, viewport),
            TREE_ROW_HEIGHT * 40.0 - viewport
        );
        assert_eq!(tree_reveal_offset(3, 6, viewport), 0.0);
    }

    #[test]
    fn reads_layout_tree_from_an_inspectable_host() {
        let Some(root) = std::env::var_os("NSH_INSPECTOR_APP") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let hosted = open_inspectable(&root).expect("open inspectable app");
        let log_path = root.join("target/nsh-inspector-host.log");
        let session = Session::connect(&hosted.info).unwrap_or_else(|err| {
            let log = std::fs::read_to_string(&log_path).unwrap_or_default();
            panic!("attach: {err}\nhost log:\n{log}");
        });
        let snapshot = session.snapshot().unwrap_or_else(|err| {
            let log = std::fs::read_to_string(&log_path).unwrap_or_default();
            panic!("layout tree: {err}\nhost log:\n{log}");
        });
        assert!(
            snapshot.rows.len() > 3,
            "expected a populated tree, got {} nodes from {}",
            snapshot.rows.len(),
            snapshot.host
        );
        let id = snapshot
            .rows
            .iter()
            .find(|row| row.width > 0 && row.height > 0)
            .map(|row| row.id)
            .expect("a visible node");
        let detail = session.detail(id);
        assert!(
            detail.layout.is_some() && detail.view_style.is_some(),
            "visible node view:{id} should report layout and style: {detail:?}"
        );
        let highlight = session
            .highlight(id)
            .unwrap_or_else(|err| panic!("highlight view:{id}: {err}"));
        let highlight = highlight.expect("visible node should map onto the target window");
        assert!(
            highlight.rect.width >= 1.0 && highlight.rect.height >= 1.0,
            "highlight for view:{id} should have a size: {highlight:?}"
        );
        assert!(
            highlight.target.width >= 1.0 && highlight.target.height >= 1.0,
            "target window for view:{id} should have a size: {highlight:?}"
        );
    }
}
