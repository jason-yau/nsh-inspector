//! Stack the highlight immediately above the target window, on the target's Space.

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
    #[cfg(target_os = "macos")]
    {
        macos::restack(highlight);
    }
    #[cfg(target_os = "windows")]
    {
        windows::restack(highlight);
    }
    #[cfg(target_os = "linux")]
    {
        linux::restack(highlight);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = highlight;
    }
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

    static OVERLAY_ID: Mutex<Option<i32>> = Mutex::new(None);
    static TARGET_ID: Mutex<Option<i32>> = Mutex::new(None);

    pub fn follow(highlight: Highlight) -> Option<Highlight> {
        let windows = on_screen_windows()?;
        let target = find_target(&windows, highlight)?;
        Some(highlight.moved_to(target.bounds))
    }

    pub fn restack(highlight: Highlight) {
        let Some(target_id) = target_id() else {
            return;
        };
        sync_overlay(highlight, target_id);
    }

    pub fn reset() {
        set_overlay_id(None);
        set_target_id(None);
    }

    fn sync_overlay(highlight: Highlight, target_id: i32) {
        if let Some(mtm) = MainThreadMarker::new() {
            apply_overlay(mtm, highlight, target_id);
            return;
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                apply_overlay(mtm, highlight, target_id);
            }
        });
    }

    fn apply_overlay(mtm: MainThreadMarker, highlight: Highlight, target_id: i32) {
        let Some(window) = overlay_window(mtm, highlight.rect) else {
            return;
        };
        set_overlay_id(Some(window.windowNumber() as i32));
        pin_to_current_space(&window);
        if window.level() != NSNormalWindowLevel {
            window.setLevel(NSNormalWindowLevel);
        }
        window.orderWindow_relativeTo(NSWindowOrderingMode::Above, target_id as isize);
    }

    fn pin_to_current_space(window: &NSWindow) {
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::FullScreenNone | NSWindowCollectionBehavior::IgnoresCycle,
        );
    }

    fn overlay_window(
        mtm: MainThreadMarker,
        highlight: ScreenRect,
    ) -> Option<objc2::rc::Retained<NSWindow>> {
        let app = NSApplication::sharedApplication(mtm);
        let windows = app.windows();
        if let Some(id) = overlay_id() {
            for index in 0..windows.count() {
                let window = windows.objectAtIndex(index);
                if window.windowNumber() as i32 == id {
                    return Some(window);
                }
            }
        }
        let primary_height = primary_screen_height(mtm)?;
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            if same_bounds(cg_from_ns(window.frame(), primary_height), highlight) {
                set_overlay_id(Some(window.windowNumber() as i32));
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

    fn overlay_id() -> Option<i32> {
        OVERLAY_ID.lock().ok().and_then(|id| *id)
    }

    fn target_id() -> Option<i32> {
        TARGET_ID.lock().ok().and_then(|id| *id)
    }

    fn set_overlay_id(id: Option<i32>) {
        if let Ok(mut slot) = OVERLAY_ID.lock() {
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

    static OVERLAY: Mutex<Option<isize>> = Mutex::new(None);
    static TARGET: Mutex<Option<isize>> = Mutex::new(None);

    pub fn follow(highlight: Highlight) -> Option<Highlight> {
        let windows = on_screen_windows();
        let target = find_target(&windows, highlight)?;
        Some(highlight.moved_to(target.bounds))
    }

    pub fn restack(highlight: Highlight) {
        let Some(target) = target_hwnd() else {
            return;
        };
        let Some(overlay) = overlay_hwnd(highlight.rect) else {
            return;
        };
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(overlay, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            let mut previous = GetWindow(target, GW_HWNDPREV);
            if previous == overlay {
                return;
            }
            if previous.is_null() {
                previous = HWND_TOP;
            }
            let _ = SetWindowPos(overlay, previous, 0, 0, 0, 0, flags);
        }
    }

    pub fn reset() {
        set_overlay(None);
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

    fn overlay_hwnd(highlight: ScreenRect) -> Option<HWND> {
        if let Some(hwnd) = overlay_hwnd_cached() {
            if window_bounds(hwnd).is_some() {
                return Some(hwnd);
            }
        }
        let our_pid = std::process::id();
        let found = on_screen_windows().into_iter().find(|window| {
            window.pid == our_pid && crate::stack::same_bounds(window.bounds, highlight)
        })?;
        set_overlay(Some(found.hwnd as isize));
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

    fn overlay_hwnd_cached() -> Option<HWND> {
        OVERLAY.lock().ok().and_then(|id| *id).map(|id| id as HWND)
    }

    fn target_hwnd() -> Option<HWND> {
        TARGET.lock().ok().and_then(|id| *id).map(|id| id as HWND)
    }

    fn set_overlay(hwnd: Option<isize>) {
        if let Ok(mut slot) = OVERLAY.lock() {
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

    static OVERLAY: Mutex<Option<u32>> = Mutex::new(None);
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

    pub fn restack(highlight: Highlight) {
        let Some(target) = target_id() else {
            return;
        };
        let Some(overlay) = overlay_window(highlight) else {
            return;
        };
        let Ok((conn, _)) = RustConnection::connect(None) else {
            return;
        };
        let _ = conn.configure_window(
            overlay,
            &ConfigureWindowAux::new()
                .sibling(target)
                .stack_mode(StackMode::ABOVE),
        );
        let _ = conn.flush();
        set_overlay(Some(overlay));
    }

    pub fn reset() {
        set_overlay(None);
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

    fn overlay_window(highlight: Highlight) -> Option<Window> {
        if let Some(id) = overlay_id() {
            return Some(id);
        }
        let our_pid = std::process::id();
        let windows = on_screen_windows()?;
        let window = windows.iter().rev().find(|window| {
            window.pid == our_pid && crate::stack::same_size(window.bounds, highlight.rect)
        })?;
        set_overlay(Some(window.id));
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

    fn overlay_id() -> Option<u32> {
        OVERLAY.lock().ok().and_then(|id| *id)
    }

    fn target_id() -> Option<u32> {
        TARGET.lock().ok().and_then(|id| *id)
    }

    fn set_overlay(id: Option<u32>) {
        if let Ok(mut slot) = OVERLAY.lock() {
            *slot = id;
        }
    }

    fn set_target(id: Option<u32>) {
        if let Ok(mut slot) = TARGET.lock() {
            *slot = id;
        }
    }
}
