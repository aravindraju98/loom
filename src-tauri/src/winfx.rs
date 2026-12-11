//! Frosted-glass window: the Frosted glass theme lets the desktop show through, blurred and tinted, behind the app.
//! Windows draws that; the web page just has to be see-through (see `<html data-os-glass>` in styles.css).
//!
//! Two ways to get it:
//! - **own tint** (default): the compositor's acrylic blur with a tint colour and strength the app chooses, so the
//!   Windows accent colour plays no part;
//! - **system**: Windows 11's own backdrop material. Windows picks its tint; dragging and resizing stay smoothest.

/// "#rrggbb" (or "rrggbb") as red, green, blue.
pub fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// The tint as RGBA: the colour (dark grey when it doesn't parse) at `strength` percent, 0-90.
pub fn tint_rgba(color: &str, strength: u8) -> (u8, u8, u8, u8) {
    let (r, g, b) = parse_hex(color).unwrap_or((10, 11, 14));
    let a = (u32::from(strength.min(90)) * 255 / 100) as u8;
    (r, g, b, a)
}

/// Windows 11's own translucent backdrop (acrylic, dark): the blur and tint are drawn by the desktop compositor, so
/// dragging and resizing stay smooth. Needs Windows 11 22621 or newer.
#[cfg(windows)]
fn system_backdrop(window: &tauri::WebviewWindow, on: bool) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE};
    use windows::Win32::UI::Controls::MARGINS;
    let hwnd = HWND(window.hwnd().map_err(|e| e.to_string())?.0);
    // 3 = DWMSBT_TRANSIENTWINDOW (acrylic), 1 = DWMSBT_NONE
    let kind: i32 = if on { 3 } else { 1 };
    let dark: i32 = 1;
    let edge: i32 = if on { -1 } else { 0 };
    let margins = MARGINS { cxLeftWidth: edge, cxRightWidth: edge, cyTopHeight: edge, cyBottomHeight: edge };
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const i32 as *const _, 4);
        DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const i32 as *const _, 4).map_err(|e| format!("system backdrop: {e}"))?;
        DwmExtendFrameIntoClientArea(hwnd, &margins).map_err(|e| format!("extend frame: {e}"))?;
    }
    Ok(())
}

/// With the glass on, the whole window is DWM frame (see `system_backdrop`), and DWM draws its own minimize,
/// maximize and close buttons in a frame whenever the window has a system menu: they showed under the app's
/// see-through title bar buttons, doubled. So while the glass is on the window has no `WS_SYSMENU`; a subclass keeps it
/// off when tao rewrites the style (maximize, restore). Snap, the taskbar and Alt+F4 keep working.
#[cfg(windows)]
mod caption {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        WM_STYLECHANGING, WS_SYSMENU,
    };

    static HIDE: AtomicBool = AtomicBool::new(false);
    static HOOKED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn keep_hidden(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if msg == WM_STYLECHANGING && wp.0 as i32 == GWL_STYLE.0 && HIDE.load(Ordering::Relaxed) && lp.0 != 0 {
            let s = &mut *(lp.0 as *mut STYLESTRUCT);
            s.styleNew &= !WS_SYSMENU.0;
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }

    /// Hide (or bring back) DWM's caption buttons. Call on the window's own thread.
    pub fn hide(hwnd: HWND, on: bool) {
        HIDE.store(on, Ordering::Relaxed);
        unsafe {
            if on && !HOOKED.load(Ordering::Relaxed) && SetWindowSubclass(hwnd, Some(keep_hidden), 0x4841_524e, 0).as_bool() {
                HOOKED.store(true, Ordering::Relaxed);
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let sys = WS_SYSMENU.0 as isize;
            let new = if on { style & !sys } else { style | sys };
            if new != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, new);
                let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
        }
    }
}

/// `caption::hide` on the window's thread (a subclass can only be set from there).
#[cfg(windows)]
fn hide_caption_buttons(window: &tauri::WebviewWindow, on: bool) {
    let Ok(h) = window.hwnd() else { return };
    let raw = h.0 as isize;
    let _ = window.run_on_main_thread(move || caption::hide(windows::Win32::Foundation::HWND(raw as *mut _), on));
}

/// Turn the blur-behind effect on or off. Returns which one is now active: "own" (the app's tint), "system"
/// (Windows' backdrop and tint) or "none".
#[tauri::command]
pub fn window_glass(window: tauri::WebviewWindow, on: bool, own_tint: Option<bool>, color: Option<String>, strength: Option<u8>) -> Result<String, String> {
    let r = apply_glass(&window, on, own_tint, color, strength);
    #[cfg(windows)]
    hide_caption_buttons(&window, r.as_deref().is_ok_and(|m| m != "none"));
    r
}

fn apply_glass(window: &tauri::WebviewWindow, on: bool, own_tint: Option<bool>, color: Option<String>, strength: Option<u8>) -> Result<String, String> {
    #[cfg(windows)]
    {
        use window_vibrancy::{apply_acrylic, apply_mica, clear_acrylic, clear_mica};
        let _ = clear_mica(window);
        if !on {
            let _ = system_backdrop(window, false);
            let _ = clear_acrylic(window);
            crate::log::info("window", "frosted glass off");
            return Ok("none".into());
        }
        let rgba = tint_rgba(color.as_deref().unwrap_or(""), strength.unwrap_or(55));
        if own_tint.unwrap_or(true) {
            let _ = system_backdrop(window, false);
            match apply_acrylic(window, Some(rgba)) {
                Ok(()) => {
                    crate::log::info("window", &format!("frosted glass on (own tint rgba{rgba:?})"));
                    return Ok("own".into());
                }
                Err(e) => crate::log::write("warn", "window", &format!("own tint not available ({e}); using the Windows backdrop"), None, None),
            }
        } else {
            let _ = clear_acrylic(window);
        }
        let first = match system_backdrop(window, true) {
            Ok(()) => {
                crate::log::info("window", "frosted glass on (Windows system backdrop, acrylic)");
                return Ok("system".into());
            }
            Err(e) => e,
        };
        // older Windows: the compositor's acrylic, then Mica
        if apply_acrylic(window, Some(rgba)).is_ok() {
            crate::log::info("window", &format!("frosted glass on (acrylic fallback; system backdrop said: {first})"));
            return Ok("own".into());
        }
        if apply_mica(window, Some(true)).is_ok() {
            crate::log::info("window", &format!("frosted glass on (Mica fallback; system backdrop said: {first})"));
            return Ok("system".into());
        }
        crate::log::write("warn", "window", &format!("frosted glass unavailable: {first}"), None, None);
        Err(format!("this version of Windows has no blur-behind effect ({first})"))
    }
    #[cfg(not(windows))]
    {
        let _ = (window, on, own_tint, color, strength);
        Ok("none".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_colours() {
        assert_eq!(parse_hex("#1e3a5f"), Some((0x1e, 0x3a, 0x5f)));
        assert_eq!(parse_hex("FFFFFF"), Some((255, 255, 255)));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        assert_eq!(tint_rgba("#000000", 50), (0, 0, 0, 127));
        // capped at 90 percent, and a bad colour falls back to dark grey
        assert_eq!(tint_rgba("nope", 200), (10, 11, 14, 229));
    }
}
