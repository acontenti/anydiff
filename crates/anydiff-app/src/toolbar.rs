//! The rows of a toolbar.

use egui::{Align, Id, Layout, Pos2, Rect, TextWrapMode, Ui, UiBuilder, pos2, vec2};

/// Space of a line between two groups.
const SEPARATOR_WIDTH: f32 = 6.0;

/// Places groups of buttons in rows. A group that does not fit goes to the next row as a whole.
/// Only the first row leaves place for the buttons at the right.
pub(crate) struct Rows {
    id: Id,
    /// How many groups were added.
    count: usize,
    origin: Pos2,
    width: f32,
    /// Where the next group goes.
    at: Pos2,
    /// The end of the row of the next group.
    end: f32,
    row_height: f32,
    bottom: f32,
    /// A group has another width than in the last frame.
    changed: bool,
}

impl Rows {
    /// Starts the toolbar with the buttons at the right, which `right` draws from right to left.
    pub fn new(ui: &mut Ui, id: &str, right: impl FnOnce(&mut Ui)) -> Rows {
        let origin = ui.cursor().min;
        let width = ui.available_width();
        let text = ui.text_style_height(&egui::TextStyle::Button);
        let button = text + 2.0 * ui.spacing().button_padding.y;
        let row_height = button.max(ui.spacing().interact_size.y);
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt((id, "right"))
                .max_rect(Rect::from_min_size(origin, vec2(width, row_height)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        right(&mut child);
        let used = child.min_rect();
        let taken = match used.width() > 0.0 {
            true => used.width() + 2.0 * ui.spacing().item_spacing.x,
            false => 0.0,
        };
        Rows {
            id: ui.scope_id().with(id),
            count: 0,
            origin,
            width,
            at: origin,
            end: origin.x + width - taken,
            row_height,
            bottom: used.bottom().max(origin.y + row_height),
            changed: false,
        }
    }

    /// Adds a group, which can be empty. With `line`, a line is between it and the one before it in
    /// the same row.
    pub fn group(&mut self, ui: &mut Ui, line: bool, add: impl FnOnce(&mut Ui)) {
        let id = self.id.with(self.count);
        self.count += 1;
        let last: Option<f32> = ui.data(|d| d.get_temp(id));
        let needed = last.unwrap_or(0.0);
        let gap = ui.spacing().item_spacing.x;
        let first = self.at.x <= self.origin.x;
        let before = match line && needed > 0.0 && !first {
            true => SEPARATOR_WIDTH + gap,
            false => 0.0,
        };
        if !first && self.at.x + before + needed > self.end {
            self.at = pos2(self.origin.x, self.bottom + ui.spacing().item_spacing.y);
            self.end = self.origin.x + self.width;
        } else if before > 0.0 {
            let x = self.at.x + SEPARATOR_WIDTH / 2.0;
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            let y = self.at.y..=self.at.y + self.row_height;
            ui.painter().vline(x, y, stroke);
            self.at.x += before;
        }
        let right = (self.origin.x + self.width).max(self.at.x);
        let rect = Rect::from_min_max(self.at, pos2(right, self.at.y + self.row_height));
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(id)
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.style_mut().wrap_mode = Some(TextWrapMode::Extend);
        add(&mut child);
        let used = child.min_rect();
        if used.width() > 0.0 {
            self.at.x += used.width() + gap;
            self.bottom = self.bottom.max(used.bottom());
        }
        if last.is_none_or(|last| (last - used.width()).abs() > 0.5) {
            self.changed = true;
            ui.data_mut(|d| d.insert_temp(id, used.width()));
        }
    }

    /// Draws in what is left of the row, if that is not too little.
    pub fn rest(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        const MIN_WIDTH: f32 = 80.0;
        if self.end - self.at.x < MIN_WIDTH {
            return;
        }
        let end = pos2(self.end, self.at.y + self.row_height);
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(self.id.with("rest"))
                .max_rect(Rect::from_min_max(self.at, end))
                .layout(Layout::left_to_right(Align::Center)),
        );
        add(&mut child);
        self.at.x = self.end;
    }

    /// Takes the space of the rows.
    pub fn finish(self, ui: &mut Ui) {
        let end = pos2(self.origin.x + self.width, self.bottom);
        ui.advance_cursor_after_rect(Rect::from_min_max(self.origin, end));
        if self.changed {
            ui.ctx().request_discard("new widths in a toolbar");
        }
    }
}
