//! Stack the highlight and pick overlay immediately above the target window, on the target's Space.

use crate::attach::Highlight;

/// If the target is on the current Space, return the highlight after following its move.
pub fn follow(highlight: Highlight) -> Option<Highlight> {
    #[cfg(target_os = "macos")]
    {
        macos::follow(highlight)
    }
    #[cfg(target_os = "windows")]
    {
        windows::follow(highlight)
    }
    #[cfg(target_os = "linux")]
    {
        linux::follow(highlight)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Some(highlight)
    }
}

/// Restack a visible highlight immediately above the target window.
pub fn restack(highlight: Highlight) {
    restack_overlay(highlight, Overlay::Highlight);
}

/// Restack the pick overlay above the highlight, still immediately over the target.
pub fn restack_picker(frame: Highlight) {
    restack_overlay(frame, Overlay::Picker);
}

fn restack_overlay(frame: Highlight, overlay: Overlay) {
    #[cfg(target_os = "macos")]
    {
        macos::restack(frame, overlay);
    }
    #[cfg(target_os = "windows")]
    {
        windows::restack(frame, overlay);
    }
    #[cfg(target_os = "linux")]
    {
        linux::restack(frame, overlay);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (frame, overlay);
    }
}

#[derive(Clone, Copy)]
enum Overlay {
    Highlight,
    Picker,
}

/// Drop cached window ids after the highlight is closed.
pub fn reset() {
    #[cfg(target_os = "macos")]
    {
        macos::reset();
    }
    #[cfg(target_os = "windows")]
    {
        windows::reset();
    }
    #[cfg(target_os = "linux")]
    {
        linux::reset();
    }
}

fn same_bounds(expected: crate::attach::ScreenRect, actual: crate::attach::ScreenRect) -> bool {
    (expected.x - actual.x).abs()
        + (expected.y - actual.y).abs()
        + (expected.width - actual.width).abs()
        + (expected.height - actual.height).abs()
        <= 8.0
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn same_size(expected: crate::attach::ScreenRect, actual: crate::attach::ScreenRect) -> bool {
    (expected.width - actual.width).abs() + (expected.height - actual.height).abs() <= 8.0
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{ffi::c_void, sync::Mutex};

    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSNormalWindowLevel, NSScreen, NSWindow, NSWindowCollectionBehavior,
        NSWindowOrderingMode,
    };
    use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFRetained, CGRect};
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
        kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
    };

    use crate::attach::{Highlight, ScreenRect};

    static HIGHLIGHT_ID: Mutex<Option<i32>> = Mutex::new(None);
    static PICKER_ID: Mutex<Option<i32>> = Mutex::new(None);
    static TARGET_ID: Mutex<Option<i32>> = Mutex::new(None);

    pub fn follow(highlight: Highlight) -> Option<Highlight> {
        let windows = on_screen_windows()?;
        let target = find_target(&windows, highlight)?;
        Some(highlight.moved_to(target.bounds))
    }

    pub fn restack(frame: Highlight, overlay: super::Overlay) {
        let Some(target_id) = target_id() else {
            return;
        };
        sync_overlay(frame, overlay, target_id);
    }

    pub fn reset() {
        set_overlay_id(super::Overlay::Highlight, None);
        set_overlay_id(super::Overlay::Picker, None);
        set_target_id(None);
    }

    fn sync_overlay(frame: Highlight, overlay: super::Overlay, target_id: i32) {
        if let Some(mtm) = MainThreadMarker::new() {
            apply_overlay(mtm, frame, overlay, target_id);
            return;
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                apply_overlay(mtm, frame, overlay, target_id);
            }
        });
    }

    fn apply_overlay(
        mtm: MainThreadMarker,
        frame: Highlight,
        overlay: super::Overlay,
        target_id: i32,
    ) {
        let Some(window) = overlay_window(mtm, frame.rect, overlay) else {
            return;
        };
        set_overlay_id(overlay, Some(window.windowNumber() as i32));
        pin_to_current_space(&window);
        if window.level() != NSNormalWindowLevel {
            window.setLevel(NSNormalWindowLevel);
        }
        let relative = match overlay {
            super::Overlay::Picker => overlay_id(super::Overlay::Highlight).unwrap_or(target_id),
            super::Overlay::Highlight => target_id,
        };
        window.orderWindow_relativeTo(NSWindowOrderingMode::Above, relative as isize);
    }

    fn pin_to_current_space(window: &NSWindow) {
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::FullScreenNone | NSWindowCollectionBehavior::IgnoresCycle,
        );
    }

    fn overlay_window(
        mtm: MainThreadMarker,
        bounds: ScreenRect,
        overlay: super::Overlay,
    ) -> Option<objc2::rc::Retained<NSWindow>> {
        let app = NSApplication::sharedApplication(mtm);
        let windows = app.windows();
        if let Some(id) = overlay_id(overlay) {
            for index in 0..windows.count() {
                let window = windows.objectAtIndex(index);
                if window.windowNumber() as i32 == id {
                    return Some(window);
                }
            }
        }
        let primary_height = primary_screen_height(mtm)?;
        let other = overlay_id(other_overlay(overlay));
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            let id = window.windowNumber() as i32;
            if other == Some(id) {
                continue;
            }
            if same_bounds(cg_from_ns(window.frame(), primary_height), bounds) {
                set_overlay_id(overlay, Some(id));
                return Some(window);
            }
        }
        None
    }

    fn primary_screen_height(mtm: MainThreadMarker) -> Option<f64> {
        let screens = NSScreen::screens(mtm);
        if screens.count() == 0 {
            return None;
        }
        Some(screens.objectAtIndex(0).frame().size.height)
    }

    fn cg_from_ns(frame: objc2_foundation::NSRect, primary_height: f64) -> ScreenRect {
        ScreenRect {
            x: frame.origin.x as f32,
            y: (primary_height - frame.origin.y - frame.size.height) as f32,
            width: frame.size.width as f32,
            height: frame.size.height as f32,
        }
    }

    struct WindowInfo {
        id: i32,
        pid: i32,
        layer: i32,
        bounds: ScreenRect,
    }

    fn find_target(windows: &[WindowInfo], highlight: Highlight) -> Option<&WindowInfo> {
        let our_pid = std::process::id() as i32;
        if let Some(window) = windows.iter().find(|window| {
            window.pid != our_pid
                && window.layer == 0
                && same_bounds(window.bounds, highlight.target)
        }) {
            set_target_id(Some(window.id));
            return Some(window);
        }
        // Attach bounds can lag a move; keep the previously confirmed window id.
        let id = target_id()?;
        windows.iter().find(|window| {
            window.id == id
                && window.pid != our_pid
                && window.layer == 0
                && (window.bounds.width - highlight.target.width).abs()
                    + (window.bounds.height - highlight.target.height).abs()
                    <= 8.0
        })
    }

    fn on_screen_windows() -> Option<Vec<WindowInfo>> {
        let info = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            kCGNullWindowID,
        )?;
        let mut windows = Vec::new();
        for index in 0..info.count() {
            if let Some(window) = window_info(&info, index) {
                windows.push(window);
            }
        }
        Some(windows)
    }

    fn window_info(
        info: &CFRetained<objc2_core_foundation::CFArray>,
        index: isize,
    ) -> Option<WindowInfo> {
        let dict = unsafe { info.value_at_index(index) as *const CFDictionary };
        if dict.is_null() {
            return None;
        }
        let dict = unsafe { &*dict };
        Some(WindowInfo {
            id: dict_i32(dict, unsafe { kCGWindowNumber })?,
            pid: dict_i32(dict, unsafe { kCGWindowOwnerPID })?,
            layer: dict_i32(dict, unsafe { kCGWindowLayer }).unwrap_or(0),
            bounds: dict_rect(dict)?,
        })
    }

    fn dict_i32(dict: &CFDictionary, key: &objc2_core_foundation::CFString) -> Option<i32> {
        let value = unsafe { dict.value(key as *const _ as *const c_void) };
        if value.is_null() {
            return None;
        }
        let number = unsafe { &*(value as *const CFNumber) };
        let mut out = 0i32;
        let ok = unsafe {
            number.value(
                CFNumberType::SInt32Type,
                &mut out as *mut i32 as *mut c_void,
            )
        };
        ok.then_some(out)
    }

    fn dict_rect(dict: &CFDictionary) -> Option<ScreenRect> {
        let value = unsafe { dict.value(kCGWindowBounds as *const _ as *const c_void) };
        if value.is_null() {
            return None;
        }
        let bounds = unsafe { &*(value as *const CFDictionary) };
        let mut rect = CGRect::default();
        if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) } {
            return None;
        }
        Some(ScreenRect {
            x: rect.origin.x as f32,
            y: rect.origin.y as f32,
            width: rect.size.width as f32,
            height: rect.size.height as f32,
        })
    }

    fn same_bounds(expected: ScreenRect, actual: ScreenRect) -> bool {
        crate::stack::same_bounds(expected, actual)
    }

    fn overlay_id(overlay: super::Overlay) -> Option<i32> {
        overlay_slot(overlay).lock().ok().and_then(|id| *id)
    }

    fn overlay_slot(overlay: super::Overlay) -> &'static Mutex<Option<i32>> {
        match overlay {
            super::Overlay::Highlight => &HIGHLIGHT_ID,
            super::Overlay::Picker => &PICKER_ID,
        }
    }

    fn other_overlay(overlay: super::Overlay) -> super::Overlay {
        match overlay {
            super::Overlay::Highlight => super::Overlay::Picker,
            super::Overlay::Picker => super::Overlay::Highlight,
        }
    }

    fn target_id() -> Option<i32> {
        TARGET_ID.lock().ok().and_then(|id| *id)
    }

    fn set_overlay_id(overlay: super::Overlay, id: Option<i32>) {
        if let Ok(mut slot) = overlay_slot(overlay).lock() {
            *slot = id;
        }
    }

    fn set_target_id(id: Option<i32>) {
        if let Ok(mut slot) = TARGET_ID.lock() {
            *slot = id;
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_HWNDPREV, GetWindow, GetWindowRect, GetWindowThreadProcessId,
        HWND_NOTOPMOST, HWND_TOP, IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowPos,
    };

    use crate::attach::{Highlight, ScreenRect};

    static HIGHLIGHT: Mutex<Option<isize>> = Mutex::new(None);
    static PICKER: Mutex<Option<isize>> = Mutex::new(None);
    static TARGET: Mutex<Option<isize>> = Mutex::new(None);

    pub fn follow(highlight: Highlight) -> Option<Highlight> {
        let windows = on_screen_windows();
        let target = find_target(&windows, highlight)?;
        Some(highlight.moved_to(target.bounds))
    }

    pub fn restack(frame: Highlight, overlay: super::Overlay) {
        let Some(target) = target_hwnd() else {
            return;
        };
        let Some(hwnd) = overlay_hwnd(frame.rect, overlay) else {
            return;
        };
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            let anchor = match overlay {
                super::Overlay::Picker => overlay_hwnd_cached(super::Overlay::Highlight)
                    .filter(|highlight| !highlight.is_null())
                    .unwrap_or(target),
                super::Overlay::Highlight => target,
            };
            let mut previous = GetWindow(anchor, GW_HWNDPREV);
            if previous == hwnd {
                return;
            }
            if previous.is_null() {
                previous = HWND_TOP;
            }
            let _ = SetWindowPos(hwnd, previous, 0, 0, 0, 0, flags);
        }
    }

    pub fn reset() {
        set_overlay(super::Overlay::Highlight, None);
        set_overlay(super::Overlay::Picker, None);
        set_target(None);
    }

    struct WindowInfo {
        hwnd: HWND,
        pid: u32,
        bounds: ScreenRect,
    }

    fn find_target(windows: &[WindowInfo], highlight: Highlight) -> Option<&WindowInfo> {
        let our_pid = std::process::id();
        if let Some(window) = windows.iter().find(|window| {
            window.pid != our_pid && crate::stack::same_bounds(window.bounds, highlight.target)
        }) {
            set_target(Some(window.hwnd as isize));
            return Some(window);
        }
        let hwnd = target_hwnd()?;
        windows.iter().find(|window| {
            window.hwnd == hwnd
                && window.pid != our_pid
                && crate::stack::same_size(window.bounds, highlight.target)
        })
    }

    fn overlay_hwnd(bounds: ScreenRect, overlay: super::Overlay) -> Option<HWND> {
        if let Some(hwnd) = overlay_hwnd_cached(overlay) {
            if window_bounds(hwnd).is_some() {
                return Some(hwnd);
            }
        }
        let our_pid = std::process::id();
        let other = overlay_hwnd_cached(other_overlay(overlay));
        let found = on_screen_windows().into_iter().find(|window| {
            window.pid == our_pid
                && other != Some(window.hwnd)
                && crate::stack::same_bounds(window.bounds, bounds)
        })?;
        set_overlay(overlay, Some(found.hwnd as isize));
        Some(found.hwnd)
    }

    fn on_screen_windows() -> Vec<WindowInfo> {
        let mut windows = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(enum_window), &mut windows as *mut _ as LPARAM);
        }
        windows
    }

    unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let windows = unsafe { &mut *(lparam as *mut Vec<WindowInfo>) };
        if unsafe { IsWindowVisible(hwnd) } == 0 || cloaked(hwnd) {
            return TRUE;
        }
        let Some(bounds) = window_bounds(hwnd) else {
            return TRUE;
        };
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return TRUE;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        windows.push(WindowInfo { hwnd, pid, bounds });
        TRUE
    }

    fn window_bounds(hwnd: HWND) -> Option<ScreenRect> {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let framed = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                &mut rect as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if framed < 0 && unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        Some(ScreenRect {
            x: rect.left as f32 / scale,
            y: rect.top as f32 / scale,
            width: (rect.right - rect.left) as f32 / scale,
            height: (rect.bottom - rect.top) as f32 / scale,
        })
    }

    fn cloaked(hwnd: HWND) -> bool {
        let mut cloaked = 0u32;
        let ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
        };
        ok >= 0 && cloaked != 0
    }

    fn overlay_hwnd_cached(overlay: super::Overlay) -> Option<HWND> {
        overlay_slot(overlay)
            .lock()
            .ok()
            .and_then(|id| *id)
            .map(|id| id as HWND)
    }

    fn overlay_slot(overlay: super::Overlay) -> &'static Mutex<Option<isize>> {
        match overlay {
            super::Overlay::Highlight => &HIGHLIGHT,
            super::Overlay::Picker => &PICKER,
        }
    }

    fn other_overlay(overlay: super::Overlay) -> super::Overlay {
        match overlay {
            super::Overlay::Highlight => super::Overlay::Picker,
            super::Overlay::Picker => super::Overlay::Highlight,
        }
    }

    fn target_hwnd() -> Option<HWND> {
        TARGET.lock().ok().and_then(|id| *id).map(|id| id as HWND)
    }

    fn set_overlay(overlay: super::Overlay, hwnd: Option<isize>) {
        if let Ok(mut slot) = overlay_slot(overlay).lock() {
            *slot = hwnd;
        }
    }

    fn set_target(hwnd: Option<isize>) {
        if let Ok(mut slot) = TARGET.lock() {
            *slot = hwnd;
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::Mutex;

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt, StackMode, Window};
    use x11rb::rust_connection::RustConnection;

    use crate::attach::{Highlight, ScreenRect};

    static HIGHLIGHT: Mutex<Option<u32>> = Mutex::new(None);
    static PICKER: Mutex<Option<u32>> = Mutex::new(None);
    static TARGET: Mutex<Option<u32>> = Mutex::new(None);

    pub fn follow(highlight: Highlight) -> Option<Highlight> {
        let windows = on_screen_windows()?;
        let target = find_target(&windows, highlight)?;
        Some(Highlight {
            rect: ScreenRect {
                x: target.bounds.x + highlight.rect.x,
                y: target.bounds.y + highlight.rect.y,
                width: highlight.rect.width,
                height: highlight.rect.height,
            },
            target: target.bounds,
        })
    }

    pub fn restack(frame: Highlight, overlay: super::Overlay) {
        let Some(target) = target_id() else {
            return;
        };
        let Some(window) = overlay_window(frame, overlay) else {
            return;
        };
        let Ok((conn, _)) = RustConnection::connect(None) else {
            return;
        };
        let sibling = match overlay {
            super::Overlay::Picker => overlay_id(super::Overlay::Highlight).unwrap_or(target),
            super::Overlay::Highlight => target,
        };
        let _ = conn.configure_window(
            window,
            &ConfigureWindowAux::new()
                .sibling(sibling)
                .stack_mode(StackMode::ABOVE),
        );
        let _ = conn.flush();
        set_overlay(overlay, Some(window));
    }

    pub fn reset() {
        set_overlay(super::Overlay::Highlight, None);
        set_overlay(super::Overlay::Picker, None);
        set_target(None);
    }

    struct WindowInfo {
        id: Window,
        pid: u32,
        bounds: ScreenRect,
    }

    fn find_target(windows: &[WindowInfo], highlight: Highlight) -> Option<&WindowInfo> {
        let our_pid = std::process::id();
        if let Some(id) = target_id() {
            if let Some(window) = windows.iter().find(|window| {
                window.id == id
                    && window.pid != our_pid
                    && crate::stack::same_size(window.bounds, highlight.target)
            }) {
                return Some(window);
            }
        }
        // GTK 4 does not report a window's screen position, so attach bounds
        // start at the origin. Match the target by size.
        let window = windows.iter().rev().find(|window| {
            window.pid != our_pid && crate::stack::same_size(window.bounds, highlight.target)
        })?;
        set_target(Some(window.id));
        Some(window)
    }

    fn overlay_window(frame: Highlight, overlay: super::Overlay) -> Option<Window> {
        if let Some(id) = overlay_id(overlay) {
            return Some(id);
        }
        let our_pid = std::process::id();
        let other = overlay_id(other_overlay(overlay));
        let windows = on_screen_windows()?;
        let window = windows.iter().rev().find(|window| {
            window.pid == our_pid
                && other != Some(window.id)
                && crate::stack::same_size(window.bounds, frame.rect)
        })?;
        set_overlay(overlay, Some(window.id));
        Some(window.id)
    }

    fn on_screen_windows() -> Option<Vec<WindowInfo>> {
        if std::env::var_os("DISPLAY").is_none() {
            return None;
        }
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let root = conn.setup().roots.get(screen_num)?.root;
        let stacking = atom(&conn, b"_NET_CLIENT_LIST_STACKING")
            .or_else(|| atom(&conn, b"_NET_CLIENT_LIST"))?;
        let pid_atom = atom(&conn, b"_NET_WM_PID");
        let reply = conn
            .get_property(false, root, stacking, AtomEnum::WINDOW, 0, 1024)
            .ok()?
            .reply()
            .ok()?;
        let mut windows = Vec::new();
        for id in reply.value32()? {
            if let Some(window) = window_info(&conn, root, id, pid_atom) {
                windows.push(window);
            }
        }
        Some(windows)
    }

    fn window_info(
        conn: &RustConnection,
        root: Window,
        id: Window,
        pid_atom: Option<u32>,
    ) -> Option<WindowInfo> {
        let geom = conn.get_geometry(id).ok()?.reply().ok()?;
        let origin = conn
            .translate_coordinates(id, root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let pid = pid_atom
            .and_then(|atom| {
                conn.get_property(false, id, atom, AtomEnum::CARDINAL, 0, 1)
                    .ok()?
                    .reply()
                    .ok()?
                    .value32()?
                    .next()
            })
            .unwrap_or(0);
        Some(WindowInfo {
            id,
            pid,
            bounds: ScreenRect {
                x: f32::from(origin.dst_x),
                y: f32::from(origin.dst_y),
                width: f32::from(geom.width),
                height: f32::from(geom.height),
            },
        })
    }

    fn atom(conn: &RustConnection, name: &[u8]) -> Option<u32> {
        Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
    }

    fn overlay_id(overlay: super::Overlay) -> Option<u32> {
        overlay_slot(overlay).lock().ok().and_then(|id| *id)
    }

    fn overlay_slot(overlay: super::Overlay) -> &'static Mutex<Option<u32>> {
        match overlay {
            super::Overlay::Highlight => &HIGHLIGHT,
            super::Overlay::Picker => &PICKER,
        }
    }

    fn other_overlay(overlay: super::Overlay) -> super::Overlay {
        match overlay {
            super::Overlay::Highlight => super::Overlay::Picker,
            super::Overlay::Picker => super::Overlay::Highlight,
        }
    }

    fn target_id() -> Option<u32> {
        TARGET.lock().ok().and_then(|id| *id)
    }

    fn set_overlay(overlay: super::Overlay, id: Option<u32>) {
        if let Ok(mut slot) = overlay_slot(overlay).lock() {
            *slot = id;
        }
    }

    fn set_target(id: Option<u32>) {
        if let Ok(mut slot) = TARGET.lock() {
            *slot = id;
        }
    }
}
