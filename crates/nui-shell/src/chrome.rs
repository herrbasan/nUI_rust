//! Declarative app chrome for nui windows — the framework's standard window
//! furniture: header (menu · title · close), collapsible sidebar rail, and a
//! bottom status strip under the scrollable content region.
//!
//! Every part is optional; `ChromeSpec::default()` enables every structural
//! part (the theme toggle opts in — it is an app affordance, not furniture),
//! so a boilerplate app gets full chrome for free and opts out per part:
//!
//! ```ignore
//! let chrome = Chrome::new(ChromeSpec { status: false, ..Default::default() });
//! ```
//!
//! Chrome claims `UiState` button ids `1..=5` (menu, close, minimize,
//! maximize, theme); `ChromeAction` ids must stay outside that range — `new`
//! asserts it.

use nui::{
    ButtonVariant, FontFace, Rect, Theme, Ui, ICON_CLOSE, ICON_CONTRAST, ICON_MENU,
};

/// An app-supplied header action button, drawn left of the theme toggle.
/// `active` renders the primary (filled) variant; inactive renders a ghost
/// icon. The app flips `active` via `Chrome::set_action_active`.
#[derive(Clone, Debug)]
pub struct ChromeAction {
    pub id: u32,
    pub icon: &'static str,
    pub active: bool,
}

/// Which chrome parts are enabled. Default: all structural parts on, no title
/// text until the app supplies one.
#[derive(Clone, Debug)]
pub struct ChromeSpec {
    /// Header-left menu button; toggles the sidebar rail.
    pub menu: bool,
    /// Header title text (app-supplied).
    pub title: Option<String>,
    /// Caption buttons (Windows convention order: minimize, maximize, close).
    pub minimize: bool,
    pub maximize: bool,
    pub close: bool,
    /// Collapsible sidebar rail (12rem) left of the content region.
    pub sidebar: bool,
    /// Status strip (2rem) below the content region.
    pub status: bool,
    /// Fill for the content region + resize bands (the area between header
    /// and status strip). Set it to the pane's own background color so the
    /// resize bands read as part of the pane — e.g. a webview's page bg —
    /// instead of as chrome margins. Default: chrome page background.
    pub band_color: Option<(u8, u8, u8, u8)>,
    /// Content covers the resize band (full bleed to the window edges on
    /// left/right). Only correct when the pane cooperates with edge resizing —
    /// e.g. a WebView2 child with `install_pane_edge_resize` applied. Default:
    /// false (the band stays chrome-owned and the pane is inset).
    pub full_bleed_pane: bool,
    /// Header-right light/dark toggle button, left of the caption cluster.
    /// The app flips its theme when `ChromeFrame::theme_toggled` fires.
    /// Default: false (opt-in).
    pub theme_toggle: bool,
    /// App header action buttons, laid out right-to-left to the left of the
    /// theme toggle. Ids must not collide with the reserved chrome ids
    /// (`1..=5`); `Chrome::new` asserts that. Default: empty.
    pub actions: Vec<ChromeAction>,
}

impl Default for ChromeSpec {
    fn default() -> Self {
        Self {
            menu: true,
            title: None,
            minimize: true,
            maximize: true,
            close: true,
            sidebar: true,
            status: true,
            band_color: None,
            full_bleed_pane: false,
            theme_toggle: false,
            actions: Vec::new(),
        }
    }
}

/// Mutable chrome state — the app publishes window state here.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChromeState {
    pub sidebar_open: bool,
    /// Window has keyboard focus; unfocused chrome steps back a shade and
    /// renders dimmed foreground.
    pub focused: bool,
    /// Window is maximized; the maximize button then offers restore.
    pub maximized: bool,
}

/// Button ids claimed by the chrome in the shared `UiState` id space.
pub const CHROME_ID_MENU: u32 = 1;
pub const CHROME_ID_CLOSE: u32 = 2;
pub const CHROME_ID_MINIMIZE: u32 = 3;
pub const CHROME_ID_MAXIMIZE: u32 = 4;
pub const CHROME_ID_THEME: u32 = 5;

/// Result of one chrome draw pass.
pub struct ChromeFrame {
    /// Content region (physical px, x/y/w/h): where the app draws, or where a
    /// web pane gets its bounds. Reflects the state AFTER clicks resolved in
    /// this pass.
    pub content: (f32, f32, f32, f32),
    pub close_clicked: bool,
    pub minimize_clicked: bool,
    pub maximize_clicked: bool,
    pub theme_toggled: bool,
    /// Sidebar visibility changed this pass — expect one more frame to show it.
    pub sidebar_toggled: bool,
    /// A `ChromeAction` button was clicked this pass.
    pub action_clicked: Option<u32>,
}

struct Layout {
    header_h: f32,
    status_h: f32,
    sidebar_w: f32,
    menu_rect: Option<Rect>,
    min_rect: Option<Rect>,
    max_rect: Option<Rect>,
    close_rect: Option<Rect>,
    mode_rect: Option<Rect>,
    action_rects: Vec<(u32, Rect)>,
    /// Leftmost x of the right-side control cluster — the right edge of the
    /// header drag strip and the title clip.
    right_controls_x: f32,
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
        assert!(
            spec.actions.iter().all(|a| a.id > CHROME_ID_THEME),
            "ChromeAction id collides with a reserved chrome id (1..=5)"
        );
        Self {
            spec,
            state: ChromeState::default(),
        }
    }

    /// Set the `active` flag of the action with `id`. Panics when no such
    /// action exists — a silent no-op would hide an app/spec mismatch.
    pub fn set_action_active(&mut self, id: u32, active: bool) {
        self.spec
            .actions
            .iter_mut()
            .find(|a| a.id == id)
            .expect("set_action_active: unknown ChromeAction id")
            .active = active;
    }

    fn layout(&self, pw: f32, ph: f32, rem: f32) -> Layout {
        let _ = ph;
        let header_on = self.spec.menu
            || self.spec.title.is_some()
            || self.spec.minimize
            || self.spec.maximize
            || self.spec.close
            || self.spec.theme_toggle
            || !self.spec.actions.is_empty();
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

        // Caption cluster, right to left: close, maximize, minimize.
        let cap_w = (rem * 2.0).round();
        let cap_h = (rem * 2.0).round();
        let cap_y = (header_h - cap_h) * 0.5;
        let gap = (rem * 0.25).round();
        let mut rx = pw - rem * 0.6 - cap_w;
        let close_rect = self
            .spec
            .close
            .then(|| Rect::new(rx, cap_y, cap_w, cap_h));
        if self.spec.close {
            rx -= cap_w + gap;
        }
        let max_rect = self
            .spec
            .maximize
            .then(|| Rect::new(rx, cap_y, cap_w, cap_h));
        if self.spec.maximize {
            rx -= cap_w + gap;
        }
        let min_rect = self
            .spec
            .minimize
            .then(|| Rect::new(rx, cap_y, cap_w, cap_h));
        if self.spec.minimize {
            rx -= cap_w + gap;
        }
        let mode_rect = self
            .spec
            .theme_toggle
            .then(|| Rect::new(rx, cap_y, cap_w, cap_h));
        if self.spec.theme_toggle {
            rx -= cap_w + gap;
        }
        let mut action_rects = Vec::with_capacity(self.spec.actions.len());
        for action in &self.spec.actions {
            action_rects.push((action.id, Rect::new(rx, cap_y, cap_w, cap_h)));
            rx -= cap_w + gap;
        }
        let right_controls_x = action_rects
            .last()
            .map(|(_, r)| r.x)
            .or(mode_rect.map(|r| r.x))
            .or(min_rect.map(|r| r.x))
            .or(max_rect.map(|r| r.x))
            .or(close_rect.map(|r| r.x))
            .unwrap_or(pw);

        Layout {
            header_h,
            status_h,
            sidebar_w,
            menu_rect,
            min_rect,
            max_rect,
            close_rect,
            mode_rect,
            action_rects,
            right_controls_x,
        }
    }

    fn content_rect(l: &Layout, pw: f32, ph: f32, full_bleed: bool) -> (f32, f32, f32, f32) {
        // The resize band stays chrome-owned on every window edge: a pane
        // (especially a WebView2 child HWND) covering the band would swallow
        // the mouse there and the edge could never be grabbed — unless the
        // pane cooperates (`install_pane_edge_resize`), then `full_bleed` lets
        // it reach the window edges. Bottom overlaps the status strip, which
        // is chrome anyway.
        let band = if full_bleed { 0.0 } else { crate::native_resize_band_px() };
        let x = l.sidebar_w.max(band);
        let y = l.header_h;
        let w = (pw - x - band).max(0.0);
        let h = (ph - y - l.status_h).max(0.0);
        (x, y, w, h)
    }

    /// Chrome surface (header/status) background + foreground for the current
    /// theme and focus state — the pair `draw` shades with. Dark theme steps
    /// one shade darker when focused; light theme uses the deeper ladder
    /// steps — the 250/240 band sits too close to the white window
    /// background to read at all. Light focused flips the foreground to
    /// white: a dark strip with dark text would be unreadable. Exposed so
    /// apps whose own headers predate full chrome adoption shade identically.
    pub fn surface_colors(&self, theme: &Theme) -> ((u8, u8, u8, u8), (u8, u8, u8, u8)) {
        match (theme.dark, self.state.focused) {
            (true, true) => (theme.shade1, theme.text),
            (true, false) => (theme.shade2, theme.text_muted),
            (false, true) => (theme.shade5, theme.base),
            (false, false) => (theme.shade4, theme.text_muted),
        }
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
        let mut minimize_clicked = false;
        let mut maximize_clicked = false;
        let mut theme_toggled = false;
        let mut sidebar_toggled = false;
        let mut action_clicked = None;

        let (chrome_bg, fg) = self.surface_colors(&theme);

        if l.header_h > 0.0 {
            ui.scene.rect(0.0, 0.0, pw, l.header_h, chrome_bg);
            ui.scene.rect(0.0, l.header_h - 1.0, pw, 1.0, theme.border2);

            if let Some(r) = l.menu_rect {
                let clicked = ghost_icon(ui, CHROME_ID_MENU, r, ICON_MENU, fg);
                if clicked {
                    self.state.sidebar_open = !self.state.sidebar_open;
                    l = self.layout(pw, ph, rem);
                    sidebar_toggled = true;
                }
            }

            if let Some(title) = &self.spec.title {
                let fs = theme.font_small();
                let x = if self.spec.menu { rem * 3.1 } else { rem * 0.8 };
                // Long titles stop at the right-side controls instead of
                // running under them.
                ui.scene.push_clip(
                    x,
                    0.0,
                    (l.right_controls_x - rem * 0.6 - x).max(0.0),
                    l.header_h,
                );
                let _ = ui.scene.text(
                    ui.text_sys,
                    FontFace::Regular,
                    ui.font_engine,
                    title,
                    x.round(),
                    (l.header_h * 0.5 + fs * 0.34).round(),
                    fs,
                    fg,
                );
                ui.scene.pop_clip();
            }

            if let Some(r) = l.min_rect {
                if ui.button(CHROME_ID_MINIMIZE, r, "", "", ButtonVariant::Ghost) {
                    minimize_clicked = true;
                }
                caption_glyph(ui, CaptionGlyph::Minimize, r, rem, fg);
            }

            if let Some(r) = l.max_rect {
                let kind = if self.state.maximized {
                    CaptionGlyph::Restore
                } else {
                    CaptionGlyph::Maximize
                };
                if ui.button(CHROME_ID_MAXIMIZE, r, "", "", ButtonVariant::Ghost) {
                    maximize_clicked = true;
                }
                caption_glyph(ui, kind, r, rem, fg);
            }

            if let Some(r) = l.mode_rect {
                if ghost_icon(ui, CHROME_ID_THEME, r, ICON_CONTRAST, fg) {
                    theme_toggled = true;
                }
            }

            for (action, (_, r)) in self.spec.actions.iter().zip(l.action_rects.iter()) {
                let clicked = if action.active {
                    ui.button(action.id, *r, "", action.icon, ButtonVariant::Primary)
                } else {
                    ghost_icon(ui, action.id, *r, action.icon, fg)
                };
                if clicked {
                    action_clicked = Some(action.id);
                }
            }

            if let Some(r) = l.close_rect {
                if ghost_icon(ui, CHROME_ID_CLOSE, r, ICON_CLOSE, fg) {
                    close_clicked = true;
                }
            }
        }

        // Content region + bands fill: the pane's own background, so the
        // resize bands read as part of the pane rather than as margins.
        if let Some(c) = self.spec.band_color {
            let fill_h = (ph - l.header_h - l.status_h).max(0.0);
            ui.scene.rect(0.0, l.header_h, pw, fill_h, c);
        }

        if l.sidebar_w > 0.0 {
            let rail_h = (ph - l.header_h - l.status_h).max(0.0);
            ui.scene.rect(0.0, l.header_h, l.sidebar_w, rail_h, theme.shade2);
            ui.scene.rect(l.sidebar_w, l.header_h, 1.0, rail_h, theme.border2);
        }

        if self.spec.status {
            ui.scene.rect(0.0, ph - l.status_h, pw, l.status_h, chrome_bg);
            ui.scene.rect(0.0, ph - l.status_h, pw, 1.0, theme.border2);
            let fs = theme.font_small();
            let baseline = (ph - l.status_h * 0.5 + fs * 0.34).round();
            let (left, right) = status.unwrap_or(("Ready", ""));
            let status_fg = if !theme.dark && self.state.focused {
                theme.base
            } else {
                theme.text_dim
            };
            let _ = ui.scene.text(
                ui.text_sys,
                FontFace::Regular,
                ui.font_engine,
                left,
                (rem * 0.8).round(),
                baseline,
                fs,
                status_fg,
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
                    status_fg,
                );
            }
        }

        ChromeFrame {
            content: Self::content_rect(&l, pw, ph, self.spec.full_bleed_pane),
            close_clicked,
            minimize_clicked,
            maximize_clicked,
            theme_toggled,
            sidebar_toggled,
            action_clicked,
        }
    }

    /// Content region in physical px without a `Ui` at hand (e.g. for sizing a
    /// webview in `about_to_wait`).
    pub fn content_rect_px(&self, win_w: u32, win_h: u32, scale: f32) -> (f32, f32, f32, f32) {
        let rem = (16.0 * scale).round();
        let l = self.layout(win_w as f32, win_h as f32, rem);
        Self::content_rect(&l, win_w as f32, win_h as f32, self.spec.full_bleed_pane)
    }

    /// True when a press at `cursor` lands on a chrome control (menu/caption
    /// buttons) and must be routed into the `UiState` press path instead of the
    /// drag zone.
    pub fn over_control(&self, cursor: (f32, f32), pw: f32, ph: f32, rem: f32) -> bool {
        let l = self.layout(pw, ph, rem);
        l.menu_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.min_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.max_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.close_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.mode_rect.is_some_and(|r| r.contains(cursor.0, cursor.1))
            || l.action_rects
                .iter()
                .any(|(_, r)| r.contains(cursor.0, cursor.1))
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
        let right = l.right_controls_x;
        cursor.0 >= left && cursor.0 < right
    }
}

/// Caption-button glyphs drawn as vector primitives — geometric symbols that
/// native chrome draws itself, not icon-font glyphs.
enum CaptionGlyph {
    Minimize,
    Maximize,
    Restore,
}

/// Ghost hit target + icon drawn in the chrome's own foreground color — the
/// button's `Ghost` variant picks its icon color from the theme, which goes
/// dark-on-dark when the light theme's focused strip flips to white text.
/// Public for the same reason: apps with custom headers shade their ghost
/// buttons with `surface_colors` fg through this helper.
pub fn ghost_icon(ui: &mut Ui, id: u32, r: Rect, icon: &str, fg: (u8, u8, u8, u8)) -> bool {
    let clicked = ui.button(id, r, "", "", ButtonVariant::Ghost);
    let fs = ui.theme.font_xsmall();
    let icon_sz = (fs * 1.2).round();
    let cx = r.x + (r.w - icon_sz) * 0.5 + icon_sz * 0.5;
    let cy = r.y + r.h * 0.5;
    ui.scene.icon_centered(ui.text_sys, icon, cx, cy, icon_sz, fg);
    clicked
}

fn caption_glyph(ui: &mut Ui, kind: CaptionGlyph, r: Rect, rem: f32, color: (u8, u8, u8, u8)) {
    let t = (rem * 0.08).round().max(1.0);
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    let s = (rem * 0.625).round();
    let h = s * 0.5;

    match kind {
        CaptionGlyph::Minimize => {
            ui.scene.line(cx - h, cy, cx + h, cy, t, color);
        }
        CaptionGlyph::Maximize => {
            square_outline(ui, cx - h, cy - h, s, s, t, color);
        }
        CaptionGlyph::Restore => {
            let o = (rem * 0.14).round();
            // Back square (up-right), then front square (down-left) over it.
            square_outline(ui, cx - h + o, cy - h - o, s - o, s - o, t, color);
            square_outline(ui, cx - h, cy - h + o, s - o, s - o, t, color);
        }
    }
}

fn square_outline(
    ui: &mut Ui,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    t: f32,
    color: (u8, u8, u8, u8),
) {
    ui.scene.line(x, y, x + w, y, t, color);
    ui.scene.line(x, y + h, x + w, y + h, t, color);
    ui.scene.line(x, y, x, y + h, t, color);
    ui.scene.line(x + w, y, x + w, y + h, t, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    const REM: f32 = 16.0;
    const PW: f32 = 900.0;
    const PH: f32 = 600.0;

    fn full_spec() -> ChromeSpec {
        ChromeSpec {
            menu: true,
            title: Some("A deliberately long window title".to_string()),
            minimize: true,
            maximize: true,
            close: true,
            sidebar: false,
            status: false,
            theme_toggle: true,
            actions: vec![
                ChromeAction {
                    id: 98,
                    icon: "settings",
                    active: false,
                },
                ChromeAction {
                    id: 91,
                    icon: "tune",
                    active: true,
                },
            ],
            ..ChromeSpec::default()
        }
    }

    fn center(r: Rect) -> (f32, f32) {
        (r.x + r.w * 0.5, r.y + r.h * 0.5)
    }

    #[test]
    fn controls_are_hit_tests_not_drag_zone() {
        let chrome = Chrome::new(full_spec());
        let l = chrome.layout(PW, PH, REM);

        let mut controls: Vec<Rect> = Vec::new();
        controls.extend(l.menu_rect);
        controls.extend(l.min_rect);
        controls.extend(l.max_rect);
        controls.extend(l.close_rect);
        controls.extend(l.mode_rect);
        controls.extend(l.action_rects.iter().map(|(_, r)| *r));
        assert_eq!(controls.len(), 7, "all controls must be laid out");

        for r in &controls {
            let c = center(*r);
            assert!(chrome.over_control(c, PW, PH, REM), "control at {c:?}");
            assert!(!chrome.in_drag_zone(c, PW, PH, REM), "drag excluded at {c:?}");
        }

        // Empty middle strip between the menu button and the right cluster.
        let left = l.menu_rect.expect("menu").x + l.menu_rect.expect("menu").w;
        let mid = ((left + l.right_controls_x) * 0.5, l.header_h * 0.5);
        assert!(!chrome.over_control(mid, PW, PH, REM));
        assert!(chrome.in_drag_zone(mid, PW, PH, REM));
    }

    #[test]
    #[should_panic]
    fn reserved_action_id_panics() {
        Chrome::new(ChromeSpec {
            actions: vec![ChromeAction {
                id: CHROME_ID_THEME,
                icon: "x",
                active: false,
            }],
            ..ChromeSpec::default()
        });
    }

    #[test]
    fn set_action_active_updates_action() {
        let mut chrome = Chrome::new(full_spec());
        chrome.set_action_active(98, true);
        assert!(chrome.spec.actions[0].active);
        assert!(chrome.spec.actions[1].active);
        chrome.set_action_active(98, false);
        assert!(!chrome.spec.actions[0].active);
    }

    #[test]
    #[should_panic]
    fn set_action_active_unknown_id_panics() {
        let mut chrome = Chrome::new(full_spec());
        chrome.set_action_active(7777, true);
    }
}
