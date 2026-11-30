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
//! — same thread, so its wndproc is ours by construction — sized to the
//! parent's client rect with `SetWindowRgn` limiting it to the resize-band
//! ring (the pane shows through everywhere else), `LWA_ALPHA` at 1/255 so the
//! band is visually the pane's own pixels, and a wndproc that answers native
//! `HT*` codes and forwards `WM_NCLBUTTONDOWN` to the parent, where Windows
//! runs its own modal resize loop. Any embedded window can do anything it
//! likes underneath; the band is always ours.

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
    fn RegisterClassW(wndclass: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(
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
    fn GetWindowRect(hwnd: isize, rect: *mut [i32; 4]) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut [i32; 4]) -> i32;
    fn CreateRectRgn(x0: i32, y0: i32, x1: i32, y1: i32) -> isize;
    fn CombineRgn(dest: isize, a: isize, b: isize, mode: i32) -> i32;
    fn DeleteObject(obj: isize) -> i32;
    fn GetParent(hwnd: isize) -> isize;
    fn SendMessageW(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
    fn ValidateRect(hwnd: isize, rect: *const [i32; 4]) -> i32;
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
const WS_EX_NOPARENTNOTIFY: u32 = 0x0000_0400;
const LWA_ALPHA: u32 = 0x2;
const RGN_DIFF: i32 = 4;
const SWP_NOACTIVATE: u32 = 0x0010;

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

unsafe extern "system" fn overlay_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        // Hit-test against the PARENT window rect (client == window rect on
        // winit undecorated windows) with the native band metric.
        WM_NCHITTEST => {
            let parent = GetParent(hwnd);
            let mut rect = [0i32; 4];
            if parent != 0 && GetWindowRect(parent, &mut rect) != 0 {
                let x = (lp & 0xFFFF) as u16 as i16 as i32;
                let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
                let band = crate::native_resize_band_px() as i32;
                let corner = (band as f32 * BAND_CORNER_FACTOR) as i32;
                let on_l = x - rect[0] < band;
                let on_r = rect[2] - x < band;
                let on_t = y - rect[1] < band;
                let on_b = rect[3] - y < band;
                let in_corner_l = x - rect[0] < corner;
                let in_corner_r = rect[2] - x < corner;
                let in_corner_t = y - rect[1] < corner;
                let in_corner_b = rect[3] - y < corner;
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
        // Invisible: never paint, never erase. The layered alpha is the
        // visibility (1/255).
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            ValidateRect(hwnd, std::ptr::null());
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// One overlay per app window. Keep it alive as long as the window; call
/// [`update`](Self::update) on every parent size change (and once after
/// creation) to track the parent and re-cut the region.
pub struct PaneEdgeOverlay {
    hwnd: isize,
}

impl PaneEdgeOverlay {
    /// Create the overlay above all other children of `window`.
    pub fn install(window: &Window) -> Option<Self> {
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
                    // NULL_BRUSH: nothing paints even without layered alpha.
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
            SetLastError(0);
            let mut hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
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
            let mut err = GetLastError();
            if hwnd == 0 {
                eprintln!(
                    "[pane-overlay] create(layered+parentnotify) FAILED err={err} parent={parent}"
                );
                SetLastError(0);
                hwnd = CreateWindowExW(
                    WS_EX_LAYERED,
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
                err = GetLastError();
            }
            if hwnd == 0 {
                eprintln!("[pane-overlay] create(layered) FAILED err={err}");
                SetLastError(0);
                hwnd = CreateWindowExW(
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
                err = GetLastError();
            }
            if hwnd == 0 {
                eprintln!("[pane-overlay] create(plain) FAILED err={err}");
                return None;
            }
            eprintln!("[pane-overlay] created hwnd={hwnd} parent={parent}");
            SetLayeredWindowAttributes(hwnd, 0, OVERLAY_ALPHA, LWA_ALPHA);
            Some(Self { hwnd })
        }
    }

    /// Track the parent: size the overlay to the parent client rect, cut the
    /// region to the band ring, and raise above the pane. Call on every parent
    /// `Resized`.
    pub fn update(&mut self) {
        unsafe {
            let parent = GetParent(self.hwnd);
            if parent == 0 {
                return;
            }
            let mut client = [0i32; 4];
            if GetClientRect(parent, &mut client) == 0 {
                return;
            }
            let w = client[2] - client[0];
            let h = client[3] - client[1];
            // HWND_TOP (0): above all siblings, i.e. above the pane.
            let pos_ok = SetWindowPos(self.hwnd, 0, 0, 0, w, h, SWP_NOACTIVATE);
            // Region: whole rect minus interior inset by the band = ring.
            let band = crate::native_resize_band_px() as i32;
            let full = CreateRectRgn(0, 0, w, h);
            let hole = CreateRectRgn(band, band, w - band, h - band);
            let ring = CreateRectRgn(0, 0, 0, 0);
            CombineRgn(ring, full, hole, RGN_DIFF);
            let region_ok = SetWindowRgn(self.hwnd, ring, 0);
            // Fail loud: a failed track means dead edges and no visible
            // signal — better one line per anomaly than silence.
            if pos_ok == 0 || region_ok == 0 {
                eprintln!(
                    "[pane-overlay] update FAILED pos_ok={pos_ok} region_ok={region_ok} client={w}x{h}"
                );
            }
            DeleteObject(full);
            DeleteObject(hole);
            // ring is owned by the window now (SetWindowRgn takes ownership).
        }
    }
}
