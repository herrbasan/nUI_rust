//! Pane-edge resize overlay: the framework's answer to "edge resizing must
//! work regardless of what is embedded".
//!
//! The problem: a full-bleed pane (WebView2, CEF, any child HWND) covers the
//! window's resize band and owns the mouse there. The pane's own windows
//! cannot be subclassed from our thread (`SetWindowLongPtrW` is denied
//! cross-thread — measured: every attempt on Chromium's widget windows fails
//! with prev=0), so no guard we install on the pane can be trusted.
//!
//! The answer: never touch the pane. The shell creates its OWN child window
//! — same thread, so its wndproc is ours by construction — limited by
//! `SetWindowRgn` to the resize-band columns WITHIN the pane area (the app
//! supplies the pane's content rect; the chrome strips above and below are
//! never covered, so nothing the overlay composes can seam the chrome),
//! `LWA_ALPHA` at 1/255 so the band is visually the pane's own pixels, a fill
//! of the app's `band_color` (the pane background — invisible on the pane's
//! own edges), and a wndproc that answers native `HT*` codes and forwards
//! `WM_NCLBUTTONDOWN` to the parent, where Windows runs its own modal resize
//! loop. Any embedded window can do anything it likes underneath; the band is
//! always ours.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::OnceLock;
use winit::window::Window;

macro_rules! unicode16 {
    ($s:literal) => {{
        let mut out = [0u16; 64];
        let bytes = $s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            out[i] = bytes[i] as u16;
            i += 1;
        }
        out
    }};
}

const CLASS_NAME: &[u16] = &unicode16!("nui_pane_edge_overlay");
const OVERLAY_ALPHA: u8 = 1; // 1/255 — invisible, still hit-testable
const BAND_CORNER_FACTOR: f32 = 2.0;

#[link(name = "user32")]
extern "system" {
    fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
    fn RegisterClassW(wndclass: *const WNDCLASSW) -> u16;    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: isize,
    ) -> isize;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
    fn DefWindowProcW(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
    fn SetLayeredWindowAttributes(hwnd: isize, key: u32, alpha: u8, flags: u32) -> i32;
    fn SetWindowRgn(hwnd: isize, rgn: isize, redraw: i32) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut RECT) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut RECT) -> i32;
    fn CreateRectRgn(x0: i32, y0: i32, x1: i32, y1: i32) -> isize;
    fn CombineRgn(dest: isize, a: isize, b: isize, mode: i32) -> i32;
    fn DeleteObject(obj: isize) -> i32;
    fn GetParent(hwnd: isize) -> isize;
    fn SendMessageW(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
    fn CreateSolidBrush(color: u32) -> isize;
    fn FillRect(dc: isize, rect: *const RECT, brush: isize) -> i32;
    fn BeginPaint(hwnd: isize, paint: *mut PAINTSTRUCT) -> isize;
    fn EndPaint(hwnd: isize, paint: *const PAINTSTRUCT) -> i32;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn ValidateRect(hwnd: isize, rect: *const RECT) -> i32;
    fn InvalidateRect(hwnd: isize, rect: *const RECT, erase: i32) -> i32;
}

#[repr(C)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: isize,
    f_erase: i32,
    rc_paint: RECT,
    f_restore: i32,
    f_inc_update: i32,
    rgb_reserved: [u8; 32],
}

type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    wnd_proc: Option<WndProc>,
    cls_extra: i32,
    win_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
}

const WM_NCHITTEST: u32 = 0x0084;
const WM_NCLBUTTONDOWN: u32 = 0x00A1;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const HTTRANSPARENT: isize = -1;
const HTLEFT: isize = 10;
const HTRIGHT: isize = 11;
const HTTOP: isize = 12;
const HTTOPLEFT: isize = 13;
const HTTOPRIGHT: isize = 14;
const HTBOTTOM: isize = 15;
const HTBOTTOMLEFT: isize = 16;
const HTBOTTOMRIGHT: isize = 17;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const LWA_ALPHA: u32 = 0x2;
const GWL_EXSTYLE: i32 = -20;
const RGN_OR: i32 = 2;
const SWP_NOACTIVATE: u32 = 0x0010;
const GWLP_USERDATA: i32 = -21;

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

unsafe extern "system" fn overlay_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        // Hit-test against the PARENT window rect (client == window rect on
        // winit undecorated windows) with the native band metric.
        WM_NCHITTEST => {
            let parent = GetParent(hwnd);
            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if parent != 0 && GetWindowRect(parent, &mut rect) != 0 {
                let x = (lp & 0xFFFF) as u16 as i16 as i32;
                let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
                let band = crate::native_resize_band_px() as i32;
                let corner = (band as f32 * BAND_CORNER_FACTOR) as i32;
                let on_l = x - rect.left < band;
                let on_r = rect.right - x < band;
                let on_t = y - rect.top < band;
                let on_b = rect.bottom - y < band;
                let in_corner_l = x - rect.left < corner;
                let in_corner_r = rect.right - x < corner;
                let in_corner_t = y - rect.top < corner;
                let in_corner_b = rect.bottom - y < corner;
                if in_corner_l && in_corner_t {
                    return HTTOPLEFT;
                }
                if in_corner_r && in_corner_t {
                    return HTTOPRIGHT;
                }
                if in_corner_l && in_corner_b {
                    return HTBOTTOMLEFT;
                }
                if in_corner_r && in_corner_b {
                    return HTBOTTOMRIGHT;
                }
                if on_l {
                    return HTLEFT;
                }
                if on_r {
                    return HTRIGHT;
                }
                if on_t {
                    return HTTOP;
                }
                if on_b {
                    return HTBOTTOM;
                }
            }
            // Outside the band (should not happen — the region clips us — but
            // never eat a hit we can't answer natively).
            HTTRANSPARENT
        }
        // Hand the press to the parent with our HT code: DefWindowProc on the
        // parent enters the native modal resize loop (snap + animations for
        // free).
        WM_NCLBUTTONDOWN => {
            let parent = GetParent(hwnd);
            if parent != 0 {
                return SendMessageW(parent, WM_NCLBUTTONDOWN, wp, lp);
            }
            0
        }
        // Layered mode: fill with the app's band_color so the surface the
        // alpha composes is DEFINED (an unpainted layered window can compose
        // black). Plain mode: fill NOTHING — field-approved invisible; an
        // unpainted plain child composes nothing and the pane (including its
        // scrollbar) keeps every pixel, across resizes and erases alike.
        WM_ERASEBKGND => {
            let layered = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0;
            if layered {
                let brush = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if brush != 0 {
                    let dc = if wp != 0 { wp as isize } else { 0 };
                    if dc != 0 {
                        fill_client(hwnd, dc, brush);
                    }
                    return 1;
                }
            }
            1
        }
        WM_PAINT => {
            // Layered mode: paint the band_color fill so the surface the
            // alpha composes is DEFINED (an unpainted layered window can
            // compose black). Plain mode: never paint — field-approved
            // invisible; an unpainted plain child composes nothing and the
            // pane (including its scrollbar) keeps every pixel.
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED as isize != 0 {
                let brush = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if brush != 0 {
                    let mut paint = PAINTSTRUCT {
                        hdc: 0,
                        f_erase: 0,
                        rc_paint: RECT { left: 0, top: 0, right: 0, bottom: 0 },
                        f_restore: 0,
                        f_inc_update: 0,
                        rgb_reserved: [0; 32],
                    };
                    let dc = BeginPaint(hwnd, &mut paint);
                    if dc != 0 {
                        fill_client(hwnd, dc, brush);
                        EndPaint(hwnd, &paint);
                        return 0;
                    }
                }
            }
            ValidateRect(hwnd, std::ptr::null());
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn fill_client(hwnd: isize, dc: isize, brush: isize) {
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if GetClientRect(hwnd, &mut client) != 0 {
        FillRect(dc, &client, brush);
    }
}

/// One overlay per app window. Keep it alive as long as the window; call
/// [`update`](Self::update) with the pane's content rect on every parent size
/// change (and once after creation) to track the parent and re-cut the
/// region.
pub struct PaneEdgeOverlay {
    hwnd: isize,
    brush: isize,
}

impl PaneEdgeOverlay {
    /// Create the overlay above all other children of `window`. `band_color`
    /// is the pane's own background color — the strips fill with it so they
    /// read as pane pixels instead of a compositing surprise.
    pub fn install(window: &Window, band_color: (u8, u8, u8, u8)) -> Option<Self> {
        let parent = match window.window_handle() {
            Ok(wh) => match wh.as_raw() {
                RawWindowHandle::Win32(h) => h.hwnd.get() as isize,
                _ => return None,
            },
            Err(_) => return None,
        };
        unsafe {
            CLASS_REGISTERED.get_or_init(|| {
                let class = WNDCLASSW {
                    style: 0,
                    wnd_proc: Some(overlay_proc),
                    cls_extra: 0,
                    win_extra: 0,
                    instance: 0,
                    icon: 0,
                    cursor: 0,
                    // No class brush: erase is per-window via the app color.
                    background: 0,
                    menu_name: std::ptr::null(),
                    class_name: CLASS_NAME.as_ptr(),
                };
                let atom = RegisterClassW(&class);
                if atom == 0 {
                    eprintln!(
                        "[pane-overlay] RegisterClassW FAILED err={}",
                        GetLastError()
                    );
                }
            });
            let brush = CreateSolidBrush(
                band_color.0 as u32
                    | (band_color.1 as u32) << 8
                    | (band_color.2 as u32) << 16,
            );
            if brush == 0 {
                eprintln!(
                    "[pane-overlay] CreateSolidBrush FAILED err={}",
                    GetLastError()
                );
                return None;
            }
            // Post-creation layered: the defined fill composes at 0.4% alpha —
            // imperceptible; when layering fails, plain composes the same fill
            // opaquely (still the pane's own color on the pane's edges).
            SetLastError(0);
            let hwnd = CreateWindowExW(
                0,
                CLASS_NAME.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                0,
                0,
                parent,
                0,
                0,
                0,
            );
            let err = GetLastError();
            if hwnd == 0 {
                eprintln!("[pane-overlay] create(plain) FAILED err={err} parent={parent}");
                DeleteObject(brush);
                return None;
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, brush);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let mode = if SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize) != 0
                && SetLayeredWindowAttributes(hwnd, 0, OVERLAY_ALPHA, LWA_ALPHA) != 0
            {
                "layered-post"
            } else {
                // Layered style WITHOUT attributes = never rendered and
                // hit-test routing undefined. Revert so the window is a
                // genuine plain child: composes nothing (no paint in the
                // wndproc), hit-tested by its region.
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
                "plain"
            };
            eprintln!("[pane-overlay] created hwnd={hwnd} parent={parent} mode={mode}");
            Some(Self { hwnd, brush })
        }
    }

    /// Track the parent: position the overlay over the pane's vertical span
    /// (`content` = the pane's content rect in physical client px, the same
    /// rect the pane itself is sized to), cut the region to the left/right
    /// band columns, and raise above the pane. Call on every parent
    /// `Resized`.
    pub fn update(&mut self, content: (f32, f32, f32, f32)) {
        unsafe {
            let parent = GetParent(self.hwnd);
            if parent == 0 {
                return;
            }
            let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if GetClientRect(parent, &mut client) == 0 {
                return;
            }
            let w = client.right - client.left;
            let y = content.1.round() as i32;
            let h = content.3.round() as i32;
            // HWND_TOP (0): above all siblings, i.e. above the pane.
            let pos_ok = SetWindowPos(self.hwnd, 0, 0, y, w, h.max(0), SWP_NOACTIVATE);
            // Region: the band columns of the pane's own vertical span. The
            // chrome strips above/below are outside the region — no overlay
            // mode can ever compose over them.
            let band = crate::native_resize_band_px() as i32;
            let rgn = if w > 0 && h > 0 {
                let left = CreateRectRgn(0, 0, band, h);
                let right = CreateRectRgn(w - band, 0, w, h);
                let rgn = CreateRectRgn(0, 0, 0, 0);
                CombineRgn(rgn, left, right, RGN_OR);
                DeleteObject(left);
                DeleteObject(right);
                rgn
            } else {
                CreateRectRgn(0, 0, 0, 0)
            };
            let region_ok = SetWindowRgn(self.hwnd, rgn, 0);
            // Fail loud: a failed track means dead edges and no visible
            // signal — better one line per anomaly than silence.
            if pos_ok == 0 || region_ok == 0 {
                eprintln!(
                    "[pane-overlay] update FAILED pos_ok={pos_ok} region_ok={region_ok} client={w}x{h}"
                );
            }
            // rgn is owned by the window now (SetWindowRgn takes ownership).
        }
    }
    /// Swap the band fill color (e.g. when the pane's own theme flips and
    /// the strips should follow). Visible in layered mode; plain mode never
    /// composes, so this only keeps the stored color correct there.
    pub fn set_band_color(&mut self, band_color: (u8, u8, u8, u8)) {
        unsafe {
            let brush = CreateSolidBrush(
                band_color.0 as u32
                    | (band_color.1 as u32) << 8
                    | (band_color.2 as u32) << 16,
            );
            if brush == 0 {
                eprintln!(
                    "[pane-overlay] CreateSolidBrush FAILED err={}",
                    GetLastError()
                );
                return;
            }
            let old = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, brush);
            self.brush = brush;
            if old != 0 {
                DeleteObject(old);
            }
            InvalidateRect(self.hwnd, std::ptr::null(), 1);
        }
    }
}

impl Drop for PaneEdgeOverlay {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.brush);
        }
    }
}
