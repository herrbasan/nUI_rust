//! The setup window's pages. Each function draws one page into `area` and
//! returns what the user asked for; the event loop in `mod.rs` acts on it.
//!
//! Ids start at 100: the chrome owns 1..=5.
//!
//! Every page shares one vertical rhythm, all of it derived from theme tokens:
//! `space_half` after a label and after a field, `space_double` between two
//! blocks with a hairline rule drawn at its midpoint, and one `space` between
//! the last block and the footer rule.

use nui::{ButtonVariant, FontFace, Rect, Theme, Ui};

use crate::setup::spec::SetupSpec;

pub const ID_PATH: u32 = 100;
pub const ID_BROWSE: u32 = 101;
pub const ID_FILE_TYPES: u32 = 102;
pub const ID_START_MENU: u32 = 103;
pub const ID_DESKTOP: u32 = 104;
pub const ID_INSTALL: u32 = 105;
pub const ID_CANCEL: u32 = 106;
pub const ID_FINISH: u32 = 107;
pub const ID_START_NOW: u32 = 108;
pub const ID_CLOSE: u32 = 109;
pub const ID_KEEP_SETTINGS: u32 = 110;
pub const ID_REMOVE: u32 = 111;
pub const ID_CLOSE_APP: u32 = 112;

/// What the options page returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionsAction {
    None,
    Cancel,
    Install,
    Browse,
}

/// What the user chose on the "installed" page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoneAction {
    None,
    Finish,
}

/// What the user chose on the uninstall page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UninstallAction {
    None,
    Cancel,
    Remove,
    CloseApp,
}

/// The live state of the options page.
pub struct OptionsPage {
    pub target: String,
    pub file_types: bool,
    pub start_menu: bool,
    pub desktop: bool,
}

impl OptionsPage {
    pub fn new(target: String) -> Self {
        Self { target, file_types: true, start_menu: true, desktop: false }
    }
}

/// `1_234_567` → `1.2 MB`.
pub fn size_label(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 100.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// Body-text line box height for a font size.
fn line_h(px: f32) -> f32 {
    (px * 1.45).round()
}

/// Baseline offset inside a line box that starts at its top.
fn line_base(px: f32) -> f32 {
    (px * 0.98).round()
}

fn text(ui: &mut Ui<'_>, s: &str, x: f32, baseline: f32, px: f32, max_w: f32, color: nui::widgets::Color) {
    ui.text_clipped(FontFace::Regular, ui.font_engine, s, x, baseline, px, max_w, color);
}

fn text_bold(ui: &mut Ui<'_>, s: &str, x: f32, baseline: f32, px: f32, max_w: f32, color: nui::widgets::Color) {
    ui.text_clipped(FontFace::SemiBold, ui.font_engine, s, x, baseline, px, max_w, color);
}

/// A tracked small-caps section label: `font_xsmall` in `label_upper` with the
/// letter spacing the mock-up's `INSTALL LOCATION` has. Returns the `y` after
/// the label line.
fn section_label(ui: &mut Ui<'_>, s: &str, x: f32, y: f32, w: f32) -> f32 {
    let t = ui.theme;
    let px = t.font_xsmall();
    let tracking = (t.rem * 0.07).round();
    let baseline = y + line_base(px);
    let mut cursor = x;
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let piece = ch.encode_utf8(&mut buf);
        let left = (w - (cursor - x)).max(0.0);
        ui.text_clipped(
            FontFace::Regular,
            ui.font_engine,
            piece,
            cursor,
            baseline,
            px,
            left,
            t.label_upper,
        );
        cursor += ui.text_sys.measure(FontFace::Regular, ui.font_engine, piece, px) + tracking;
    }
    y + t.label_line_height()
}

fn button_w(ui: &mut Ui<'_>, label: &str) -> f32 {
    let t = ui.theme;
    let upper = label.to_uppercase();
    let text_w = ui
        .text_sys
        .measure(FontFace::SemiBold, ui.font_engine, &upper, t.font_xsmall());
    (text_w + t.button_pad_x() * 2.0).round().max(t.button_min_width())
}

/// Top of the footer button row. The bottom inset matches the page's side
/// inset, so the footer sits on the same margin on both axes.
fn footer_y(t: &Theme, area: &Rect) -> f32 {
    area.y + area.h - t.page_pad_x() - t.button_height()
}

/// Top of a page whose content is shorter than the space above the footer.
///
/// The window is sized for the roomiest page, so a three-line terminal page left
/// on the normal top padding reads as a half-empty window. Centering the block
/// in the space it has is the difference between "roomy" and "unfinished"; tall
/// content has no slack and keeps the plain top padding.
fn content_top(t: &Theme, area: &Rect, content_h: f32) -> f32 {
    let top = area.y + t.page_pad_y();
    let limit = footer_y(t, area) - t.space();
    let slack = ((limit - top) - content_h).max(0.0);
    (top + (slack * 0.5).round()).min(limit)
}

/// How many characters of `px` text fit `max_w`, measured rather than guessed.
fn chars_per_line(ui: &mut Ui<'_>, px: f32, max_w: f32) -> usize {
    const SAMPLE: &str = "the quick brown fox jumps over the lazy dog ";
    let w = ui
        .text_sys
        .measure(FontFace::Regular, ui.font_engine, SAMPLE, px);
    let per_char = (w / SAMPLE.len() as f32).max(1.0);
    ((max_w / per_char).floor() as usize).max(20)
}

/// The options page: where to install, and what to register.
#[allow(clippy::too_many_arguments)]
pub fn draw_options(
    ui: &mut Ui<'_>,
    area: Rect,
    spec: &SetupSpec,
    version: &str,
    payload_bytes: u64,
    page: &mut OptionsPage,
    problem: Option<&str>,
    icon: Option<&crate::png::Image>,
) -> OptionsAction {
    let t = ui.theme;
    let x = area.x + t.page_pad_x();
    let right = area.x + area.w - t.page_pad_x();
    let width = (right - x).max(0.0);

    // Rhythm: `gap` follows a label and a field, `sect` separates two blocks.
    let gap = t.space_half();
    let sect = t.space_double();
    let row = t.control_height() + t.space_quarter();
    // Floors, so a short window compresses the rhythm instead of clipping.
    let gap_min = t.label_gap();
    let sect_min = t.space_quarter();
    let row_min = t.icon_size() + t.space_eighth();

    // Block heights.
    let icon_side = (t.rem * 2.2).round();
    let name_px = t.font_large();
    let ver_px = t.font_small();
    let name_lh = line_h(name_px);
    let ver_lh = line_h(ver_px);
    // Align the icon with the visible cap top, not the text's taller line box.
    let icon_top = (line_base(name_px) - name_px * 0.72).round().max(0.0);
    let ident_h = (name_lh + t.label_gap() + ver_lh).max(icon_top + icon_side);

    let lbl_h = t.label_line_height();
    let field_h = t.control_height();
    let note_px = t.font_xsmall();
    let note_h = line_h(note_px);
    let has_problem = problem.is_some();

    // Two gaps follow the section labels. A target problem adds one message and
    // its gap; the routine admin/predecessor notes are intentionally absent.
    let gaps = if has_problem { 3.0 } else { 2.0 };
    let fixed = ident_h + lbl_h * 2.0 + field_h + if has_problem { note_h } else { 0.0 };

    let top = area.y + t.page_pad_y();
    let btn_h = t.button_height();
    let btn_y = footer_y(&t, &area);
    let footer_gap = t.space();
    // Content must stop half a space above the footer row.
    let avail = (btn_y - footer_gap - t.space_half() - top).max(0.0);

    // Only the gaps and the checkbox rows flex; the blocks themselves are fixed.
    let total_at = |k: f32| {
        fixed
            + (sect * k).max(sect_min) * 2.0
            + (gap * k).max(gap_min) * gaps
            + (row * k).max(row_min) * 3.0
    };
    let mut sect = sect;
    let mut gap = gap;
    let mut row = row;
    if total_at(1.0) > avail {
        // Bisect for the largest uniform compression that still fits.
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        for _ in 0..24 {
            let mid = (lo + hi) * 0.5;
            if total_at(mid) > avail {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        sect = (sect * lo).max(sect_min);
        gap = (gap * lo).max(gap_min);
        row = (row * lo).max(row_min);
    } else {
        // Room to spare goes into the block separators, never into a void.
        sect = (sect + (avail - total_at(1.0)) * 0.5).min(t.space_triple() + t.space_double());
    }

    let mut y = top;

    // App identity: the icon and the two lines read as one block.
    let icon_y = y + icon_top;
    match icon {
        Some(_) => ui.scene.image_quad(x, icon_y, icon_side, icon_side),
        None => {
            let tile = (t.rem * 2.0).round();
            let tile_y = (y + (ident_h - tile) * 0.5).round();
            ui.scene.rounded_rect(
                x,
                tile_y,
                tile,
                tile,
                t.radius2(),
                t.highlight,
                (0, 0, 0, 0),
                0.0,
            );
            ui.scene.icon_centered(
                ui.text_sys,
                nui::ICON_EQ,
                x + tile * 0.5,
                tile_y + tile * 0.5,
                tile * 0.6,
                (255, 255, 255, 255),
            );
        }
    }
    let tx = x + icon_side + t.space();
    text(ui, spec.display_name, tx, y + line_base(name_px), name_px, right - tx, t.highlight);
    text(
        ui,
        version,
        tx,
        y + name_px + t.space_eighth() + line_base(ver_px),
        ver_px,
        right - tx,
        t.text_dim,
    );
    y += ident_h;

    y += sect;

    // Install location: the field and the Browse button share one row.
    y = section_label(ui, "INSTALL LOCATION", x, y, width);
    y += gap;
    let browse_w = button_w(ui, "Browse…");
    let path_w = (width - browse_w - t.button_gap()).max(0.0);
    ui.text_input(ID_PATH, Rect::new(x, y, path_w, field_h), "", &mut page.target);
    if ui.button(
        ID_BROWSE,
        Rect::new(x + path_w + t.button_gap(), y, browse_w, field_h),
        "Browse…",
        "",
        ButtonVariant::Outline,
    ) {
        return OptionsAction::Browse;
    }
    y += field_h;
    if let Some(problem) = problem {
        y += gap;
        text(
            ui,
            problem,
            x,
            y + line_base(note_px),
            note_px,
            width,
            t.palette_alert_hi,
        );
        y += note_h;
    }

    y += sect;

    // Options.
    y = section_label(ui, "OPTIONS", x, y, width);
    y += gap;
    ui.checkbox(
        ID_FILE_TYPES,
        Rect::new(x, y, width, row),
        &format!("Register {} for its file types", spec.display_name),
        &mut page.file_types,
    );
    y += row;
    ui.checkbox(ID_START_MENU, Rect::new(x, y, width, row), "Start menu shortcut", &mut page.start_menu);
    y += row;
    ui.checkbox(ID_DESKTOP, Rect::new(x, y, width, row), "Desktop shortcut", &mut page.desktop);

    // Footer: primary last, on its own line below the content.
    let install_w = button_w(ui, "Install");
    let install_x = right - install_w;
    let enabled = problem.is_none();
    let install = ui.button(
        ID_INSTALL,
        Rect::new(install_x, btn_y, install_w, btn_h),
        "Install",
        "",
        if enabled { ButtonVariant::Primary } else { ButtonVariant::Outline },
    );
    let cancel_w = button_w(ui, "Cancel");
    let cancel = ui.button(
        ID_CANCEL,
        Rect::new(install_x - t.button_gap() - cancel_w, btn_y, cancel_w, btn_h),
        "Cancel",
        "",
        ButtonVariant::Outline,
    );
    let _ = payload_bytes;
    if install && enabled {
        return OptionsAction::Install;
    }
    if cancel {
        return OptionsAction::Cancel;
    }
    OptionsAction::None
}

/// The progress page.
pub fn draw_progress(ui: &mut Ui<'_>, area: Rect, title: &str, step: &str, fraction: f32, steps: &[(&str, bool)]) {
    let t = ui.theme;
    let x = area.x + t.page_pad_x();
    let right = area.x + area.w - t.page_pad_x();
    let width = (right - x).max(0.0);
    let gap = t.space_half();
    let sect = t.space_double();
    let name_px = t.font_large();
    let px = t.font_small();
    let bar_h = (t.rem * 0.5).round();
    let row = t.control_height();
    let content_h = line_h(name_px)
        + gap
        + bar_h
        + gap
        + line_h(px)
        + sect
        + row * steps.len() as f32;
    let mut y = content_top(&t, &area, content_h);

    text_bold(ui, title, x, y + line_base(name_px), name_px, width, t.text);
    y += line_h(name_px) + gap;

    // A bar, drawn from primitives: the track, then the filled part.
    let filled = fraction.clamp(0.0, 1.0);
    ui.scene.rounded_rect(x, y, width, bar_h, bar_h * 0.5, t.shade3, (0, 0, 0, 0), 0.0);
    if filled > 0.0 {
        ui.scene
            .rounded_rect(x, y, (width * filled).max(bar_h), bar_h, bar_h * 0.5, t.highlight, (0, 0, 0, 0), 0.0);
    }
    y += bar_h + gap;

    text(ui, step, x, y + line_base(px), px, width, t.text_dim);
    y += line_h(px) + sect;

    // Step list: a filled tick for a finished step, an empty ring for the rest.
    let dot = (t.rem * 1.1).round();
    let tx = x + dot + t.space_half();
    let text_w = (right - tx).max(0.0);
    for (name, done) in steps {
        let cy = y + row * 0.5;
        let dy = (cy - dot * 0.5).round();
        if *done {
            ui.scene
                .rounded_rect(x, dy, dot, dot, dot * 0.5, t.palette_activate, (0, 0, 0, 0), 0.0);
            ui.scene.icon_centered(
                ui.text_sys,
                nui::ICON_CHECK,
                x + dot * 0.5,
                cy,
                dot * 0.62,
                (255, 255, 255, 255),
            );
        } else {
            ui.scene
                .rounded_rect(x, dy, dot, dot, dot * 0.5, (0, 0, 0, 0), t.border4, 1.5);
        }
        text(ui, name, tx, cy + px * 0.33, px, text_w, if *done { t.text } else { t.text_muted });
        y += row;
    }
}

/// The "installed" page.
pub fn draw_done(
    ui: &mut Ui<'_>,
    area: Rect,
    spec: &SetupSpec,
    version: &str,
    file_types: bool,
    start_now: &mut bool,
) -> DoneAction {
    let t = ui.theme;
    let x = area.x + t.page_pad_x();
    let right = area.x + area.w - t.page_pad_x();
    let width = (right - x).max(0.0);
    let gap = t.space_half();
    let sect = t.space_double();

    // Identity block: the tick and the two lines are one unit.
    let mark = t.space_double();
    let name_px = t.font_large();
    let sub_px = t.font_small();
    let name_lh = line_h(name_px);
    let sub_lh = line_h(sub_px);
    let ident_h = (name_lh + t.label_gap() + sub_lh).max(mark);
    let mut y = content_top(
        &t,
        &area,
        ident_h + sect + if file_types { sub_lh * 2.0 + gap } else { 0.0 } + t.control_height(),
    );
    let mark_y = (y + (ident_h - mark) * 0.5).round();
    ui.scene
        .rounded_rect(x, mark_y, mark, mark, mark * 0.5, t.palette_activate, (0, 0, 0, 0), 0.0);
    ui.scene.icon_centered(
        ui.text_sys,
        nui::ICON_CHECK,
        x + mark * 0.5,
        mark_y + mark * 0.5,
        mark * 0.6,
        (255, 255, 255, 255),
    );
    let tx = x + mark + t.space();
    text_bold(
        ui,
        &format!("{} {} is installed", spec.display_name, version),
        tx,
        y + line_base(name_px),
        name_px,
        right - tx,
        t.text,
    );
    text(
        ui,
        "It now appears under Open with for its file types.",
        tx,
        y + name_lh + t.label_gap() + line_base(sub_px),
        sub_px,
        right - tx,
        t.text_dim,
    );
    y += ident_h + sect;

    if file_types {
        text(
            ui,
            "Windows only lets you choose the default player.",
            x,
            y + line_base(sub_px),
            sub_px,
            width,
            t.text_dim,
        );
        y += sub_lh;
        text(
            ui,
            "Open Default apps, then pick it for your file types.",
            x,
            y + line_base(sub_px),
            sub_px,
            width,
            t.text_muted,
        );
        y += sub_lh + gap;
    }

    ui.checkbox(
        ID_START_NOW,
        Rect::new(x, y, width, t.control_height()),
        &format!("Start {} now", spec.display_name),
        start_now,
    );

    let btn_h = t.button_height();
    let btn_y = footer_y(&t, &area);
    let w = button_w(ui, "Finish");
    if ui.button(ID_FINISH, Rect::new(right - w, btn_y, w, btn_h), "Finish", "", ButtonVariant::Primary) {
        return DoneAction::Finish;
    }
    DoneAction::None
}

/// The error page. Returns `true` when the user closes it.
pub fn draw_error(ui: &mut Ui<'_>, area: Rect, title: &str, message: &str, unchanged: bool, log: &str) -> bool {
    let t = ui.theme;
    let x = area.x + t.page_pad_x();
    let right = area.x + area.w - t.page_pad_x();
    let width = (right - x).max(0.0);
    let gap = t.space_half();
    let sect = t.space_double();
    let px = t.font_small();
    let per_line = chars_per_line(ui, px, width);
    let lines = wrap(message, per_line);
    let log_px = t.font_xsmall();

    // Identity block: the alert mark and the title are one unit.
    let mark = t.space_double();
    let name_px = t.font_medium();
    let name_lh = line_h(name_px);
    let ident_h = name_lh.max(mark);
    let content_h = ident_h
        + sect
        + lines.len() as f32 * line_h(px)
        + gap
        + line_h(px)
        + gap
        + line_h(log_px);
    let mut y = content_top(&t, &area, content_h);
    let mark_y = (y + (ident_h - mark) * 0.5).round();
    ui.scene
        .rounded_rect(x, mark_y, mark, mark, mark * 0.5, t.palette_alert, (0, 0, 0, 0), 0.0);
    text(ui, "!", x + mark * 0.42, mark_y + mark * 0.74, t.font_large(), mark, (255, 255, 255, 255));
    let tx = x + mark + t.space();
    text_bold(ui, title, tx, y + line_base(name_px), name_px, right - tx, t.text);
    y += ident_h + sect;

    // Wrap by hand: a clipped single line would hide the reason.
    for line in &lines {
        text(ui, line, x, y + line_base(px), px, width, t.text_dim);
        y += line_h(px);
    }
    y += gap;
    text(
        ui,
        if unchanged { "Nothing was changed." } else { "Some changes may remain." },
        x,
        y + line_base(px),
        px,
        width,
        if unchanged { t.text_muted } else { t.palette_alert_hi },
    );
    y += line_h(px) + gap;
    text(ui, log, x, y + line_base(log_px), log_px, width, t.text_muted);

    let btn_h = t.button_height();
    let btn_y = footer_y(&t, &area);
    let w = button_w(ui, "Close");
    ui.button(ID_CLOSE, Rect::new(right - w, btn_y, w, btn_h), "Close", "", ButtonVariant::Primary)
}

/// The uninstall confirmation. `running` is set when the app is still open.
pub fn draw_uninstall(
    ui: &mut Ui<'_>,
    area: Rect,
    spec: &SetupSpec,
    version: &str,
    keep_settings: &mut bool,
    running: Option<u32>,
) -> UninstallAction {
    let t = ui.theme;
    let x = area.x + t.page_pad_x();
    let right = area.x + area.w - t.page_pad_x();
    let width = (right - x).max(0.0);
    let gap = t.space_half();
    let sect = t.space_double();

    let name_px = t.font_large();
    let note_px = t.font_xsmall();
    let run_px = t.font_small();
    let mut content_h = line_h(name_px) + sect + t.control_height() + gap + line_h(note_px);
    if running.is_some() {
        content_h += sect + line_h(run_px) + gap + t.button_height();
    }
    let mut y = content_top(&t, &area, content_h);

    text_bold(
        ui,
        &format!("Remove {} {}?", spec.display_name, version),
        x,
        y + line_base(name_px),
        name_px,
        width,
        t.text,
    );
    y += line_h(name_px) + sect;

    ui.checkbox(
        ID_KEEP_SETTINGS,
        Rect::new(x, y, width, t.control_height()),
        "Keep my settings",
        keep_settings,
    );
    y += t.control_height() + gap;
    // Indented to the checkbox label's own left edge.
    let indent = (t.rem * 1.22).round() + t.checkbox_gap();
    text(
        ui,
        "This also keeps any SoundFonts you added there.",
        x + indent,
        y + line_base(note_px),
        note_px,
        (width - indent).max(0.0),
        t.text_muted,
    );
    y += line_h(note_px);

    if let Some(pid) = running {
        y += sect;
        text(
            ui,
            &format!("{} is running (process {pid}).", spec.display_name),
            x,
            y + line_base(run_px),
            run_px,
            width,
            t.palette_alert_hi,
        );
        y += line_h(run_px) + gap;
        let w = button_w(ui, "Close it");
        if ui.button(
            ID_CLOSE_APP,
            Rect::new(x, y, w, t.button_height()),
            "Close it",
            "",
            ButtonVariant::Outline,
        ) {
            return UninstallAction::CloseApp;
        }
    }

    let btn_h = t.button_height();
    let btn_y = footer_y(&t, &area);
    let remove_w = button_w(ui, "Remove");
    let remove_x = right - remove_w;
    if ui.button(
        ID_REMOVE,
        Rect::new(remove_x, btn_y, remove_w, btn_h),
        "Remove",
        "",
        if running.is_some() { ButtonVariant::Outline } else { ButtonVariant::Danger },
    ) && running.is_none()
    {
        return UninstallAction::Remove;
    }
    let cancel_w = button_w(ui, "Cancel");
    if ui.button(
        ID_CANCEL,
        Rect::new(remove_x - t.button_gap() - cancel_w, btn_y, cancel_w, btn_h),
        "Cancel",
        "",
        ButtonVariant::Outline,
    ) {
        return UninstallAction::Cancel;
    }
    UninstallAction::None
}

/// Split `message` into lines of at most `per_line` characters, on spaces.
fn wrap(message: &str, per_line: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in message.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > per_line {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size_label(0), "0.0 MB");
        assert_eq!(size_label(1_500_000), "1.4 MB");
        assert_eq!(size_label(124_000_000), "118 MB");
    }

    #[test]
    fn long_messages_wrap_on_spaces() {
        let lines = wrap("This folder needs administrator rights. Choose a folder under your user profile.", 28);
        assert!(lines.len() >= 3);
        assert!(lines.iter().all(|l| l.len() <= 28 || !l.contains(' ')));
        assert_eq!(lines.join(" "), "This folder needs administrator rights. Choose a folder under your user profile.");
    }
}
