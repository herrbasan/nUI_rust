//! Declarative app chrome for nui windows — the framework's standard window
//! furniture: header (menu · title · close), collapsible sidebar rail, and a
//! bottom status strip under the scrollable content region.
//!
//! Every part is optional; `ChromeSpec::default()` enables everything, so a
//! boilerplate app gets full chrome for free and opts out per part:
//!
//! ```ignore
//! let chrome = Chrome::new(ChromeSpec { status: false, ..Default::default() });
//! ```
//!
//! Chrome claims `UiState` button ids 1 (close) and 2 (menu); apps pick other
//! ids for their own widgets.

use nui::{ButtonVariant, FontFace, Rect, Theme, Ui, ICON_CLOSE, ICON_MENU};

/// Which chrome parts are enabled. Default: all structural parts on, no title
/// text until the app supplies one.
#[derive(Clone, Debug)]
pub struct ChromeSpec {
    /// Header-left menu button; toggles the sidebar rail.
    pub menu: bool,
    /// Header title text (app-supplied).
    pub title: Option<String>,
    /// Header-right close button.
    pub close: bool,
    /// Collapsible sidebar rail (12rem) left of the content region.
    pub sidebar: bool,
    /// Status strip (2rem) below the content region.
    pub status: bool,
}

impl Default for ChromeSpec {
    fn default() -> Self {
        Self {
            menu: true,
            title: None,
            close: true,
            sidebar: true,
            status: true,
        }
    }
}

/// Mutable chrome state.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChromeState {
    pub sidebar_open: bool,
}

/// Button ids claimed by the chrome in the shared `UiState` id space.
pub const CHROME_ID_MENU: u32 = 1;
pub const CHROME_ID_CLOSE: u32 = 2;

/// Result of one chrome draw pass.
pub struct ChromeFrame {
    /// Content region (physical px, x/y/w/h): where the app draws, or where a
    /// web pane gets its bounds. Reflects the state AFTER clicks resolved in
    /// this pass.
    pub content: (f32, f32, f32, f32),
    pub close_clicked: bool,
    /// Sidebar visibility changed this pass — expect one more frame to show it.
    pub sidebar_toggled: bool,
}

struct Layout {
    header_h: f32,
    status_h: f32,
    sidebar_w: f32,
    menu_rect: Option<Rect>,
    close_rect: Option<Rect>,
}

/// Owns spec + state and draws/hit-tests the standard chrome around an app
/// content region.
#[derive(Clone, Debug)]
pub struct Chrome {
    pub spec: ChromeSpec,
    pub state: ChromeState,
}

impl Chrome {
    pub fn new(spec: ChromeSpec) -> Self {
        Self {
            spec,
            state: ChromeState::default(),
        }
    }

    fn layout(&self, pw: f32, ph: f32, rem: f32) -> Layout {
        let _ = ph;
        let header_on = self.spec.menu || self.spec.title.is_some() || self.spec.close;
        let header_h = if header_on { (rem * 3.25).round() } else { 0.0 };
        let status_h = if self.spec.status { (rem * 2.0).round() } else { 0.0 };
        let sidebar_w = if self.spec.sidebar && self.state.sidebar_open {
            (rem * 12.0).round()
        } else {
            0.0
        };

        let btn_h = (rem * 1.75).round();
        let btn_y = (header_h - btn_h) * 0.5;
        let menu_rect = self.spec.menu.then(|| {
            Rect::new((rem * 0.6).round(), btn_y, (rem * 2.1).round(), btn_h)
        });
        let icon = (rem * 2.0).round();
        let close_rect = self
            .spec
            .close
            .then(|| Rect::new(pw - rem * 0.6 - icon, btn_y, icon, icon));

        Layout {
            header_h,
            status_h,
            sidebar_w,
            menu_rect,
            close_rect,
        }
    }

    fn content_rect(l: &Layout, pw: f32, ph: f32) -> (f32, f32, f32, f32) {
        let x = l.sidebar_w;
        let y = l.header_h;
        let w = (pw - x).max(0.0);
        let h = (ph - y - l.status_h).max(0.0);
        (x, y, w, h)
    }

    /// Draw all enabled chrome around the content region. Returns the content
    /// rect plus click outcomes resolved from `UiState` release state.
    pub fn draw(
        &mut self,
        ui: &mut Ui,
        pw: f32,
        ph: f32,
        status: Option<(&str, &str)>,
    ) -> ChromeFrame {
        let theme: Theme = ui.theme;
        let rem = theme.rem;
        let mut l = self.layout(pw, ph, rem);
        let mut close_clicked = false;
        let mut sidebar_toggled = false;

        if l.header_h > 0.0 {
            ui.scene.rect(0.0, 0.0, pw, l.header_h, theme.shade2);
            ui.scene.rect(0.0, l.header_h - 1.0, pw, 1.0, theme.border2);

            if let Some(r) = l.menu_rect {
                if ui.button(CHROME_ID_MENU, r, "", ICON_MENU, ButtonVariant::Ghost) {
                    self.state.sidebar_open = !self.state.sidebar_open;
                    l = self.layout(pw, ph, rem);
                    sidebar_toggled = true;
                }
            }

            if let Some(title) = &self.spec.title {
                let fs = theme.font_medium();
                let x = if self.spec.menu { rem * 3.1 } else { rem * 0.8 };
                let _ = ui.scene.text(
                    ui.text_sys,
                    FontFace::Regular,
                    ui.font_engine,
                    title,
                    x.round(),
                    (l.header_h * 0.5 + fs * 0.34).round(),
                    fs,
                    theme.text,
                );
            }

            if let Some(r) = l.close_rect {
                if ui.button(CHROME_ID_CLOSE, r, "", ICON_CLOSE, ButtonVariant::Ghost) {
                    close_clicked = true;
                }
            }
        }

        if l.sidebar_w > 0.0 {
            let rail_h = (ph - l.header_h - l.status_h).max(0.0);
            ui.scene.rect(0.0, l.header_h, l.sidebar_w, rail_h, theme.shade2);
            ui.scene.rect(l.sidebar_w, l.header_h, 1.0, rail_h, theme.border2);
        }

        if self.spec.status {
            ui.scene.rect(0.0, ph - l.status_h, pw, l.status_h, theme.shade2);
            ui.scene.rect(0.0, ph - l.status_h, pw, 1.0, theme.border2);
            let fs = theme.font_small();
            let baseline = (ph - l.status_h * 0.5 + fs * 0.34).round();
            let (left, right) = status.unwrap_or(("Ready", ""));
            let _ = ui.scene.text(
                ui.text_sys,
                FontFace::Regular,
                ui.font_engine,
                left,
                (rem * 0.8).round(),
                baseline,
                fs,
                theme.text_dim,
            );
            if !right.is_empty() {
                let adv = ui.text_sys.measure(FontFace::Regular, ui.font_engine, right, fs);
                let _ = ui.scene.text(
                    ui.text_sys,
                    FontFace::Regular,
                    ui.font_engine,
                    right,
                    pw - rem * 0.8 - adv,
                    baseline,
                    fs,
                    theme.text_dim,
                );
            }
        }

        ChromeFrame {
            content: Self::content_rect(&l, pw, ph),
            close_clicked,
            sidebar_toggled,
        }
    }

    /// Content region in physical px without a `Ui` at hand (e.g. for sizing a
    /// webview in `about_to_wait`).
    pub fn content_rect_px(&self, win_w: u32, win_h: u32, scale: f32) -> (f32, f32, f32, f32) {
        let rem = (16.0 * scale).round();
        let l = self.layout(win_w as f32, win_h as f32, rem);
        Self::content_rect(&l, win_w as f32, win_h as f32)
    }

    /// True when a press at `cursor` lands on a chrome control (menu/close) and
    /// must be routed into the `UiState` press path instead of the drag zone.
    pub fn over_control(&self, cursor: (f32, f32), pw: f32, ph: f32, rem: f32) -> bool {
        let l = self.layout(pw, ph, rem);
        l.menu_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.close_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
    }

    /// True when a press at `cursor` lands on the header drag strip (excluding
    /// controls and the title run).
    pub fn in_drag_zone(&self, cursor: (f32, f32), pw: f32, ph: f32, rem: f32) -> bool {
        let l = self.layout(pw, ph, rem);
        if l.header_h == 0.0 || cursor.1 >= l.header_h {
            return false;
        }
        let left = l
            .menu_rect
            .map(|r| r.x + r.w)
            .unwrap_or(rem * 0.6);
        let right = l.close_rect.map(|r| r.x).unwrap_or(pw);
        cursor.0 >= left && cursor.0 < right
    }
}
