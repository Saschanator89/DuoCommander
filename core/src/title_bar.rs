//! Eigene Titelleiste: Das Programm zeichnet sie, Windows bedient sie. Dazu
//! erfährt Windows, was unter der Maus liegt. Ziehen, Doppelklick, Andocken und
//! das Menü bei Rechtsklick bleiben so wie bei jedem anderen Fenster.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GetClientRect, IsZoomed, PostMessageW, SetWindowLongPtrW, GWLP_WNDPROC, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SETTINGCHANGE,
    WM_SYSCOMMAND, WNDPROC,
};

/// Höhe der Leiste und Breite eines Knopfs in Punkten.
pub const HEIGHT: f32 = 32.0;
pub const BUTTON: f32 = 46.0;
/// Rand zum Ändern der Fenstergröße, in Punkten.
const EDGE: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Bisherige Fensterfunktion, die von winit.
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Knopf unter der Maus und gedrückter Knopf, als Trefferzahl von Windows.
static HOVERED: AtomicU32 = AtomicU32::new(0);
static PRESSED: AtomicU32 = AtomicU32::new(0);
static REPAINT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Nur einmal aufrufen, im Thread des Fensters. `repaint` wird gerufen, wenn
/// sich die Leiste ändert.
pub fn take_over(window: isize, repaint: impl Fn() + Send + Sync + 'static) {
    let _ = REPAINT.set(Box::new(repaint));
    let new = window_proc as *const () as isize;
    let old = unsafe { SetWindowLongPtrW(HWND(window as *mut c_void), GWLP_WNDPROC, new) };
    PREVIOUS.store(old, Ordering::Release);
    WINDOW.store(window, Ordering::Release);
}

/// Knopf unter der Maus. egui erfährt davon nichts, weil Windows ihn bedient.
pub fn hovered() -> Option<Button> {
    match HOVERED.load(Ordering::Relaxed) {
        HTMINBUTTON => Some(Button::Minimize),
        HTMAXBUTTON => Some(Button::Maximize),
        HTCLOSE => Some(Button::Close),
        _ => None,
    }
}

/// Färbt den Fensterrahmen passend zum Design, Farben als Rot, Grün, Blau.
/// Windows 10 kennt die Farben nicht und lässt sie weg.
pub fn set_colors(dark: bool, background: [u8; 3], text: [u8; 3]) {
    let window = WINDOW.load(Ordering::Acquire);
    if window == 0 {
        return;
    }
    let set = |what: DWMWINDOWATTRIBUTE, value: u32| {
        let _ = unsafe { DwmSetWindowAttribute(HWND(window as *mut c_void), what, (&raw const value).cast(), 4) };
    };
    let color = |[r, g, b]: [u8; 3]| u32::from_le_bytes([r, g, b, 0]);
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark));
    set(DWMWA_CAPTION_COLOR, color(background));
    set(DWMWA_TEXT_COLOR, color(text));
}

/// Was an der Stelle (x, y) im Fenster liegt. Alles in Bildschirmpunkten, `scale`
/// ist die Vergrößerung in Windows.
fn hit(x: i32, y: i32, width: i32, height: i32, scale: f32, maximized: bool) -> u32 {
    let px = |points: f32| (points * scale).round() as i32;
    if !maximized {
        let edge = px(EDGE);
        let (left, right) = (x < edge, x >= width - edge);
        let (top, bottom) = (y < edge, y >= height - edge);
        match (left, right, top, bottom) {
            (true, _, true, _) => return HTTOPLEFT,
            (_, true, true, _) => return HTTOPRIGHT,
            (true, _, _, true) => return HTBOTTOMLEFT,
            (_, true, _, true) => return HTBOTTOMRIGHT,
            (true, ..) => return HTLEFT,
            (_, true, ..) => return HTRIGHT,
            (_, _, true, _) => return HTTOP,
            (.., true) => return HTBOTTOM,
            _ => {}
        }
    }
    if y >= px(HEIGHT) {
        return HTCLIENT;
    }
    match (width - 1 - x) / px(BUTTON).max(1) {
        0 => HTCLOSE,
        1 => HTMAXBUTTON,
        2 => HTMINBUTTON,
        _ => HTCAPTION,
    }
}

fn hit_test(window: HWND, l: LPARAM) -> u32 {
    // Auf Bildschirmen links vom Hauptbildschirm sind die Werte negativ.
    let (x, y) = (i32::from(l.0 as i16), i32::from((l.0 >> 16) as i16));
    // Nicht das ganze Fenster: Maximiert ragt es über den Bildschirm hinaus.
    let (mut r, mut corner) = (RECT::default(), POINT::default());
    unsafe {
        let _ = GetClientRect(window, &mut r);
        let _ = ClientToScreen(window, &mut corner);
    }
    let scale = unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0;
    hit(x - corner.x, y - corner.y, r.right, r.bottom, scale, unsafe { IsZoomed(window) }.as_bool())
}

fn is_button(code: u32) -> bool {
    matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
}

fn hover(code: u32) {
    let code = if is_button(code) { code } else { 0 };
    if HOVERED.swap(code, Ordering::Relaxed) != code {
        if let Some(repaint) = REPAINT.get() {
            repaint();
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let previous = PREVIOUS.load(Ordering::Acquire);
    let code = w.0 as u32;
    match message {
        // Damit färbt winit 0.30 den Rahmen nach dem Design von Windows um, auch
        // wenn das Programm ein anderes gewählt hat. Sonst tut es damit nichts.
        WM_SETTINGCHANGE => return unsafe { DefWindowProcW(window, message, w, l) },
        WM_NCHITTEST => return LRESULT(hit_test(window, l) as isize),
        WM_NCMOUSEMOVE => {
            hover(code);
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut track) };
        }
        WM_NCMOUSELEAVE | WM_MOUSEMOVE => hover(0),
        // Die Knöpfe selbst bedienen, sonst malt Windows dort seine alten.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            PRESSED.store(code, Ordering::Relaxed);
            if is_button(code) {
                return LRESULT(0);
            }
        }
        WM_NCLBUTTONUP if is_button(code) => {
            if PRESSED.swap(0, Ordering::Relaxed) == code {
                let command = match code {
                    HTMINBUTTON => SC_MINIMIZE,
                    HTCLOSE => SC_CLOSE,
                    _ if unsafe { IsZoomed(window) }.as_bool() => SC_RESTORE,
                    _ => SC_MAXIMIZE,
                };
                hover(0);
                let _ = unsafe { PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0)) };
            }
            return LRESULT(0);
        }
        _ => {}
    }
    if previous == 0 {
        return unsafe { DefWindowProcW(window, message, w, l) };
    }
    // Der Wert stammt von `SetWindowLongPtrW` und ist eine Fensterfunktion.
    let previous = unsafe { std::mem::transmute::<isize, WNDPROC>(previous) };
    unsafe { CallWindowProcW(previous, window, message, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_in_the_window() {
        let at = |x, y| hit(x, y, 1000, 600, 1.0, false);
        assert_eq!([at(990, 15), at(940, 15), at(900, 15)], [HTCLOSE, HTMAXBUTTON, HTMINBUTTON]);
        assert_eq!([at(500, 15), at(500, 31), at(500, 32)], [HTCAPTION, HTCAPTION, HTCLIENT]);
        assert_eq!([at(0, 300), at(999, 300), at(500, 0), at(500, 599)], [HTLEFT, HTRIGHT, HTTOP, HTBOTTOM]);
        assert_eq!([at(1, 1), at(998, 1), at(1, 598), at(998, 598)], [HTTOPLEFT, HTTOPRIGHT, HTBOTTOMLEFT, HTBOTTOMRIGHT]);
        // Maximiert gibt es keinen Rand, die oberste Ecke gehört dem X.
        assert_eq!(hit(999, 0, 1000, 600, 1.0, true), HTCLOSE);
        assert_eq!(hit(0, 300, 1000, 600, 1.0, true), HTCLIENT);
        // Bei 150 % ist alles entsprechend größer.
        assert_eq!([hit(935, 40, 1000, 600, 1.5, false), hit(925, 40, 1000, 600, 1.5, false)], [HTCLOSE, HTMAXBUTTON]);
    }
}
