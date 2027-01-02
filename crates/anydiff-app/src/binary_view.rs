//! The comparison of two files that are not text: images side by side or their difference,
//! and the bytes of any file in hexadecimal.

use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Color32, FontId, Pos2, Rect, Sense, TextFormat, Ui, Vec2, pos2, vec2};

use crate::colors::Palette;
use crate::notice::Notice;
use crate::toolbar::Rows;
use crate::tools::{NARROW_TOOLBAR, Tool, Tools};

/// Bytes in one row of the hexadecimal view.
const ROW_BYTES: usize = 16;

/// Images with more pixels are not decoded.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryMode {
    /// The two images side by side.
    Images,
    /// One image over the other, with a line between the left and the right one.
    Swipe,
    /// One image that marks the pixels that differ.
    Difference,
    /// The bytes in hexadecimal.
    Hex,
}

/// The width of a separator of egui.
const SEPARATOR_WIDTH: f32 = 6.0;

/// The index of the image of the base, after the two sides and the difference.
const BASE: usize = 3;

/// A small image is not drawn larger than this when it fits in the window.
const MAX_FIT: f32 = 2.0;

/// The sizes that a pixel of an image can have on the screen, in points.
const MIN_PIXEL: f32 = 0.001;
const MAX_PIXEL: f32 = 64.0;

/// How close to the line of the swipe view the pointer moves it.
const LINE_REACH: f32 = 8.0;

/// The part of the images on the screen, the same for both.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Zoom {
    /// Points for each pixel of an image. Without it each image fits in its view.
    scale: Option<f32>,
    /// The point of an image in the middle of its view, from 0 to 1 in each direction.
    center: Vec2,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom {
            scale: None,
            center: vec2(0.5, 0.5),
        }
    }
}

impl Zoom {
    /// Points for each pixel of an image in a view.
    fn scale(&self, view: Vec2, image: Vec2) -> f32 {
        let fit = || (view.x / image.x).min(view.y / image.y);
        self.scale
            .unwrap_or_else(|| fit().clamp(MIN_PIXEL, MAX_FIT))
    }

    /// Where an image is drawn in its view. It can be larger than the view.
    fn place(&self, view: Rect, image: Vec2) -> Rect {
        let size = image * self.scale(view.size(), image);
        // An image that fits is in the middle, and a larger one leaves no empty border.
        let start = |from: f32, to: f32, size: f32, center: f32| {
            let middle = (from + to) / 2.0;
            match size <= to - from {
                true => middle - size / 2.0,
                false => (middle - center * size).clamp(to - size, from),
            }
        };
        let x = start(view.left(), view.right(), size.x, self.center.x);
        let y = start(view.top(), view.bottom(), size.y, self.center.y);
        Rect::from_min_size(pos2(x, y), size)
    }

    /// Sets the points for each pixel. The point of the image at `at` stays there. `largest` is
    /// the size of the larger image, which limits the part on the screen.
    fn scale_at(&mut self, scale: f32, at: Pos2, view: Rect, image: Vec2, largest: Vec2) {
        let before = self.place(view, image);
        let scale = scale.clamp(MIN_PIXEL, MAX_PIXEL);
        self.scale = Some(scale);
        let point = (at - before.min) / before.size();
        let size = image * scale;
        let center = (view.center() - (at - point * size)) / size;
        // An image that fits stays in the middle, and does not move the other one.
        for axis in 0..2 {
            if size[axis] > view.size()[axis] {
                self.center[axis] = center[axis];
            }
        }
        self.keep_inside(view, largest);
    }

    /// Sets the points for each pixel. The middle of the view stays there.
    fn scale_in_middle(&mut self, scale: f32, view: Rect, largest: Vec2) {
        self.scale = Some(scale.clamp(MIN_PIXEL, MAX_PIXEL));
        self.keep_inside(view, largest);
    }

    /// Moves the dragged `image` by `delta`, or the larger one where the dragged one fits.
    fn move_by(&mut self, delta: Vec2, view: Rect, image: Vec2, largest: Vec2) {
        let scale = self.scale(view.size(), image);
        for axis in 0..2 {
            let size = match image[axis] * scale > view.size()[axis] {
                true => image[axis] * scale,
                false => largest[axis] * self.scale(view.size(), largest),
            };
            self.center[axis] -= delta[axis] / size;
        }
        self.keep_inside(view, largest);
    }

    /// Takes the middle of the view as it is drawn, so that it does not go on past the edges.
    fn keep_inside(&mut self, view: Rect, largest: Vec2) {
        let drawn = self.place(view, largest);
        self.center = (view.center() - drawn.min) / drawn.size();
    }
}

/// A decoded image.
struct Picture {
    image: Arc<egui::ColorImage>,
    /// Every pixel hides what is behind it.
    opaque: bool,
    format: &'static str,
    texture: Option<egui::TextureHandle>,
}

/// What a background thread works out from the bytes of the two files.
struct Decoded {
    /// The decoded images, if the files are images.
    pictures: [Option<Picture>; 2],
    /// The image of the base of a conflict.
    base: Option<Picture>,
    /// The image of the difference and its number of differing pixels,
    /// if both images have the same size.
    difference: Option<(Picture, usize)>,
    /// Number of bytes that differ at the same offset, counting the bytes past the end
    /// of the shorter file.
    differing_bytes: usize,
}

impl Decoded {
    fn new(left: Option<&[u8]>, right: Option<&[u8]>, base: Option<&[u8]>) -> Decoded {
        let pictures = [decode(left), decode(right)];
        let difference = match &pictures {
            [Some(a), Some(b)] if a.image.resolution() == b.image.resolution() => {
                Some(difference(a, b))
            }
            _ => None,
        };
        Decoded {
            pictures,
            base: decode(base),
            difference,
            differing_bytes: differing_bytes(left, right),
        }
    }
}

pub struct BinaryView {
    /// The bytes of the left and right file. None for a side without a file.
    bytes: [Option<Arc<[u8]>>; 2],
    /// The name and the bytes of the base of a conflict, which is between the two images.
    base: Option<(String, Arc<[u8]>)>,
    /// The images and the counts of differences, once the thread that works them out ends.
    decoded: Option<Decoded>,
    job: Option<std::sync::mpsc::Receiver<Decoded>>,
    pub mode: BinaryMode,
    /// The user chose the mode before the images were decoded: it stays.
    mode_chosen: bool,
    zoom: Zoom,
    /// The first view of the last frame and the size of its image, for the buttons of the zoom.
    view: Option<(Rect, Vec2)>,
    /// The line of the swipe view, from 0 to 1 over the width of the images.
    line: f32,
    /// The pointer moves the line.
    moves_line: bool,
}

impl BinaryView {
    /// Starts decoding the images on a background thread, so that large images do not stop
    /// the window.
    pub fn new(left: Option<Arc<[u8]>>, right: Option<Arc<[u8]>>) -> BinaryView {
        let mut view = BinaryView {
            bytes: [left, right],
            base: None,
            decoded: None,
            job: None,
            mode: BinaryMode::Images,
            mode_chosen: false,
            zoom: Zoom::default(),
            view: None,
            line: 0.5,
            moves_line: false,
        };
        view.start();
        view
    }

    fn start(&mut self) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let [left, right] = self.bytes.clone();
        let base = self.base.as_ref().map(|(_, bytes)| Arc::clone(bytes));
        std::thread::spawn(move || {
            let _ = sender.send(Decoded::new(
                left.as_deref(),
                right.as_deref(),
                base.as_deref(),
            ));
        });
        self.job = Some(receiver);
        self.decoded = None;
    }

    /// Shows the base of a conflict between the two images.
    pub fn set_base(&mut self, title: String, bytes: Arc<[u8]>) {
        self.base = Some((title, bytes));
        self.start();
    }

    /// Takes the result of the thread if it ended. True once it is there.
    fn poll(&mut self) -> bool {
        let result = self.job.as_ref().map(|job| job.try_recv());
        match result {
            Some(Ok(decoded)) => {
                self.job = None;
                self.adopt(decoded);
            }
            // The thread stopped without a result, as on a panic of a decoder:
            // no images then, only the bytes.
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.job = None;
                self.adopt(self.without_images());
            }
            _ => {}
        }
        self.decoded.is_some()
    }

    /// The counts of the bytes without images, when they cannot be decoded.
    fn without_images(&self) -> Decoded {
        Decoded {
            pictures: [None, None],
            base: None,
            difference: None,
            differing_bytes: differing_bytes(self.bytes[0].as_deref(), self.bytes[1].as_deref()),
        }
    }

    /// Waits for the thread, as the tests do.
    pub fn wait(&mut self) {
        if let Some(job) = self.job.take() {
            let decoded = job.recv().unwrap_or_else(|_| self.without_images());
            self.adopt(decoded);
        }
    }

    fn adopt(&mut self, decoded: Decoded) {
        if !self.mode_chosen {
            self.mode = if decoded.pictures.iter().any(Option::is_some) {
                BinaryMode::Images
            } else {
                BinaryMode::Hex
            };
        }
        self.decoded = Some(decoded);
    }

    /// True if at least one side is an image that could be decoded.
    pub fn has_images(&self) -> bool {
        self.decoded
            .as_ref()
            .is_some_and(|d| d.pictures.iter().any(Option::is_some))
    }

    /// True if both sides are images that could be decoded.
    fn has_two_images(&self) -> bool {
        self.decoded
            .as_ref()
            .is_some_and(|d| d.pictures.iter().all(Option::is_some))
    }

    /// The size of the first image on the screen, in screen pixels for each of its pixels.
    pub fn image_scale(&self, pixels_per_point: f32) -> Option<f32> {
        let (view, image) = self.view?;
        Some(self.zoom.scale(view.size(), image) * pixels_per_point)
    }

    /// The place of the line of the swipe view, from 0 at the left to 1.
    pub fn swipe_line(&self) -> f32 {
        self.line
    }

    /// The buttons that change the size of the images.
    fn zoom_buttons(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let ppp = ui.ctx().pixels_per_point();
        let (Some((view, _)), Some(scale)) = (self.view, self.image_scale(ppp)) else {
            return;
        };
        let mut to = None;
        let button = |ui: &mut Ui, text: &str, hint: &str| {
            let button = ui.button(text).on_hover_text(hint);
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
            button.clicked()
        };
        if button(ui, icon::MAGNIFYING_GLASS_MINUS, "Zoom out") {
            to = Some(scale / 1.5);
        }
        ui.label(format!("{:.0}%", scale * 100.0));
        if button(ui, icon::MAGNIFYING_GLASS_PLUS, "Zoom in") {
            to = Some(scale * 1.5);
        }
        if button(ui, "1:1", "Actual size") {
            to = Some(1.0);
        }
        if button(ui, icon::CORNERS_OUT, "Fit to window") {
            self.zoom = Zoom::default();
        }
        if let Some(to) = to {
            let largest = self.largest();
            self.zoom.scale_in_middle(to / ppp, view, largest);
        }
    }

    /// The larger width and the larger height of the two images.
    fn largest(&self) -> Vec2 {
        let pictures = self
            .decoded
            .iter()
            .flat_map(|d| d.pictures.iter().chain([&d.base]).flatten());
        pictures.fold(vec2(1.0, 1.0), |largest, picture| {
            let [w, h] = picture.image.resolution();
            largest.max(vec2(w as f32, h as f32))
        })
    }

    /// Zooms with the wheel and moves the images with a drag in a view of an image.
    fn handle_view(&mut self, ui: &Ui, response: &egui::Response, image: Vec2) {
        let view = response.rect;
        let largest = self.largest();
        if response.double_clicked() {
            self.zoom = Zoom::default();
        }
        if let Some(at) = response.hover_pos() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let by = (scroll / 200.0).exp() * pinch;
            if by != 1.0 {
                let scale = self.zoom.scale(view.size(), image) * by;
                self.zoom.scale_at(scale, at, view, image, largest);
            }
        }
        if response.dragged() && !self.moves_line {
            self.zoom
                .move_by(response.drag_delta(), view, image, largest);
        }
    }

    /// Number of pixels that differ, if both sides are images of the same size.
    pub fn differing_pixels(&self) -> Option<usize> {
        let decoded = self.decoded.as_ref()?;
        decoded.difference.as_ref().map(|(_, count)| *count)
    }

    /// True once the files are compared.
    pub fn is_ready(&self) -> bool {
        self.decoded.is_some()
    }

    pub fn differing_bytes(&self) -> usize {
        self.decoded.as_ref().map_or(0, |d| d.differing_bytes)
    }

    /// Draws the toolbar and the comparison. `labels` names the two sides.
    /// Returns the button of `tools` that the user clicked.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        labels: [&str; 2],
        tools: Tools,
        notice: Option<&Notice>,
    ) -> Option<Tool> {
        let palette = Palette::new(ui.visuals().dark_mode);
        let mut tool = None;
        if !self.poll() {
            ui.horizontal(|ui| {
                tool = tools_at_left(ui, tools);
                ui.spinner();
                ui.label("Decoding the images…");
                if ui.button("Show hex").clicked() {
                    self.mode = BinaryMode::Hex;
                    self.mode_chosen = true;
                }
            });
            ui.separator();
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(30));
            if self.mode == BinaryMode::Hex {
                self.show_hex(ui, labels, &palette);
            }
            return tool;
        }
        let differing_bytes = self.differing_bytes();
        let narrow = ui.available_width() < NARROW_TOOLBAR;
        let mut rows = Rows::new(ui, "anydiff binary toolbar", |ui| {
            tool = tools.history_button(ui);
            tool = tool.or(tools.resolve_button(ui, narrow));
            tool = tool.or(tools.deletion_button(ui, narrow));
        });
        rows.group(ui, false, |ui| {
            tool = tool.or(tools.files_button(ui)).or(tools.swap_button(ui));
        });
        rows.group(ui, true, |ui| {
            if self.has_images() {
                self.mode_buttons(ui);
            }
        });
        rows.group(ui, true, |ui| {
            let summary = match (self.differing_pixels(), differing_bytes) {
                (_, 0) => "No differences".to_string(),
                (Some(pixels), _) => format!(
                    "{} differ, {}",
                    count(pixels, "pixel", "pixels"),
                    count(differing_bytes, "byte", "bytes")
                ),
                (None, bytes) => format!("{} differ", count(bytes, "byte", "bytes")),
            };
            ui.label(summary);
        });
        rows.group(ui, true, |ui| tool = tool.or(tools.side_buttons(ui)));
        rows.group(ui, true, |ui| {
            if self.mode != BinaryMode::Hex {
                self.zoom_buttons(ui);
            }
        });
        rows.finish(ui);
        ui.separator();
        if let Some(notice) = notice {
            notice.show(ui);
            ui.add_space(4.0);
        }
        match self.mode {
            BinaryMode::Images => self.show_images(ui, labels),
            BinaryMode::Swipe => self.show_swipe(ui, labels),
            BinaryMode::Difference => self.show_difference(ui),
            BinaryMode::Hex => self.show_hex(ui, labels, &palette),
        }
        tool
    }

    /// The buttons of the ways to show two images.
    fn mode_buttons(&mut self, ui: &mut Ui) {
        let before = self.mode;
        ui.selectable_value(&mut self.mode, BinaryMode::Images, "Side by side");
        if self.has_two_images() {
            ui.selectable_value(&mut self.mode, BinaryMode::Swipe, "Swipe")
                .on_hover_text("Drag the line between the two images");
        }
        if self.differing_pixels().is_some() {
            ui.selectable_value(&mut self.mode, BinaryMode::Difference, "Difference")
                .on_hover_text("Different pixels in red");
        }
        ui.selectable_value(&mut self.mode, BinaryMode::Hex, "Hex");
        self.mode_chosen |= self.mode != before;
    }

    /// The line under the name of an image: its format and its sizes.
    fn details(&self, index: usize) -> String {
        let size = match index {
            BASE => self.base.as_ref().map(|(_, bytes)| bytes.len()),
            side => self.bytes[side].as_ref().map(|bytes| bytes.len()),
        };
        let picture = self.decoded.as_ref().and_then(|decoded| match index {
            BASE => decoded.base.as_ref(),
            side => decoded.pictures[side].as_ref(),
        });
        match (picture, size) {
            (Some(picture), Some(size)) => {
                let [w, h] = picture.image.resolution();
                let size = count(size, "byte", "bytes");
                format!("{} · {w} × {h} · {size}", picture.format)
            }
            (None, Some(size)) => format!("Not an image · {}", count(size, "byte", "bytes")),
            (_, None) => "No file on this side".to_string(),
        }
    }

    fn show_images(&mut self, ui: &mut Ui, labels: [&str; 2]) {
        let [left, right] = labels.map(str::to_string);
        let mut shown = vec![(0, left), (1, right)];
        if let Some((title, _)) = &self.base {
            shown.insert(1, (BASE, title.clone()));
        }
        let count = shown.len() as f32;
        // A separator has the space between two widgets on both sides.
        let gap = SEPARATOR_WIDTH + 2.0 * ui.spacing().item_spacing.x;
        let width = (ui.available_width() - gap * (count - 1.0)) / count;
        let height = ui.available_height();
        self.view = None;
        ui.horizontal_top(|ui| {
            for (place, (side, label)) in shown.into_iter().enumerate() {
                if place > 0 {
                    ui.separator();
                }
                ui.allocate_ui(vec2(width, height), |ui| {
                    ui.set_min_width(width);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(label).strong()).truncate());
                        ui.add(
                            egui::Label::new(egui::RichText::new(self.details(side)).weak())
                                .truncate(),
                        );
                        let size = vec2(width, ui.available_height());
                        let Some(image) = self.image_size(side) else {
                            return;
                        };
                        let (_, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
                        self.handle_view(ui, &response, image);
                        self.view = self.view.or(Some((response.rect, image)));
                        let drawn = self.zoom.place(response.rect, image);
                        if let Some(picture) = self.picture(side) {
                            paint_picture(ui, picture, side, drawn, response.rect);
                        }
                    });
                });
            }
        });
    }

    /// An image: the left one, the right one, the difference or the base.
    fn picture(&mut self, index: usize) -> Option<&mut Picture> {
        let decoded = self.decoded.as_mut()?;
        match index {
            0 | 1 => decoded.pictures[index].as_mut(),
            BASE => decoded.base.as_mut(),
            _ => decoded.difference.as_mut().map(|(picture, _)| picture),
        }
    }

    fn image_size(&mut self, index: usize) -> Option<Vec2> {
        let [w, h] = self.picture(index)?.image.resolution();
        Some(vec2(w as f32, h as f32))
    }

    /// The left image at the left of the line, and the right image at its right.
    fn show_swipe(&mut self, ui: &mut Ui, labels: [&str; 2]) {
        let details = [self.details(0), self.details(1)];
        ui.columns(2, |columns| {
            for (side, ui) in columns.iter_mut().enumerate() {
                ui.strong(labels[side]);
                ui.weak(&details[side]);
            }
        });
        let (Some(left), Some(right)) = (self.image_size(0), self.image_size(1)) else {
            return;
        };
        let (view, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let line_x = |view: &BinaryView| {
            let images = view.zoom.place(response.rect, left);
            let images = images.union(view.zoom.place(response.rect, right));
            let images = images.intersect(response.rect);
            (images, images.left() + view.line * images.width())
        };
        let near = |x: f32, at: Option<Pos2>| at.is_some_and(|at| (at.x - x).abs() <= LINE_REACH);
        let (images, x) = line_x(self);
        let pressed = ui.input(|i| i.pointer.press_origin());
        if response.drag_started() {
            self.moves_line = near(x, pressed);
        } else if !response.dragged() {
            self.moves_line = false;
        }
        if self.moves_line
            && let Some(at) = response.interact_pointer_pos()
        {
            self.line = ((at.x - images.left()) / images.width().max(1.0)).clamp(0.0, 1.0);
        }
        if self.moves_line || near(x, response.hover_pos()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        // The larger image is the one that is not only in the middle.
        let larger = match right.x * right.y > left.x * left.y {
            true => right,
            false => left,
        };
        self.handle_view(ui, &response, larger);
        self.view = Some((view, left));
        let (images, x) = line_x(self);
        for (side, size) in [left, right].into_iter().enumerate() {
            let drawn = self.zoom.place(view, size);
            let part = match side {
                0 => view.with_max_x(x),
                _ => view.with_min_x(x),
            };
            if let Some(picture) = self.picture(side) {
                paint_picture(ui, picture, side, drawn, part);
            }
        }
        let palette = Palette::new(ui.visuals().dark_mode);
        let painter = ui.painter_at(view);
        let stroke = egui::Stroke::new(2.0, palette.current);
        painter.vline(x, images.y_range(), stroke);
        painter.circle_filled(pos2(x, images.center().y), 6.0, palette.current);
    }

    fn show_difference(&mut self, ui: &mut Ui) {
        self.view = None;
        let Some(image) = self.image_size(2) else {
            return;
        };
        let (view, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.handle_view(ui, &response, image);
        self.view = Some((view, image));
        let drawn = self.zoom.place(view, image);
        if let Some(picture) = self.picture(2) {
            paint_picture(ui, picture, 2, drawn, view);
        }
    }

    fn show_hex(&mut self, ui: &mut Ui, labels: [&str; 2], palette: &Palette) {
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let rows = self
            .bytes
            .iter()
            .map(|b| b.as_ref().map_or(0, |b| b.len()))
            .max()
            .unwrap_or(0)
            .div_ceil(ROW_BYTES);
        ui.columns(2, |columns| {
            for (side, ui) in columns.iter_mut().enumerate() {
                ui.strong(labels[side]);
            }
        });
        let row_height = ui.fonts_mut(|f| f.row_height(&font));
        let bytes = [self.bytes[0].as_deref(), self.bytes[1].as_deref()];
        // `show_rows` places the rows with the spacing of the ui it is given.
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .auto_shrink(false)
            .show_rows(ui, row_height, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for side in 0..2 {
                            let job =
                                hex_row(row, bytes[side], bytes[1 - side], side, &font, palette);
                            ui.label(job);
                            ui.add_space(24.0);
                        }
                    });
                }
            });
    }
}

/// Paints an image at `rect`, as far as it is inside `clip`.
fn paint_picture(ui: &Ui, picture: &mut Picture, id: usize, rect: Rect, clip: Rect) {
    let ctx = ui.ctx();
    let texture = picture.texture.get_or_insert_with(|| {
        let side = ctx.input(|i| i.max_texture_side);
        // The pixels of an enlarged image have sharp edges.
        let options = egui::TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            ..egui::TextureOptions::LINEAR
        };
        let name = format!("anydiff image {id}");
        ctx.load_texture(name, fit_in(&picture.image, side), options)
    });
    let shown = rect.intersect(clip);
    if !shown.is_positive() {
        return;
    }
    let painter = ui.painter_at(shown);
    if !picture.opaque {
        paint_checkerboard(&painter, shown);
    }
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// The background of the transparent parts of an image.
fn paint_checkerboard(painter: &egui::Painter, rect: Rect) {
    let cell = 8.0;
    let (light, dark) = (Color32::from_gray(200), Color32::from_gray(160));
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left();
        let mut column = row;
        while x < rect.right() {
            let color = if column % 2 == 0 { light } else { dark };
            painter.rect_filled(
                Rect::from_min_size(pos2(x, y), vec2(cell, cell)),
                0.0,
                color,
            );
            x += cell;
            column += 1;
        }
        y += cell;
        row += 1;
    }
}

/// One row of the hexadecimal view of a side: offset, bytes and their characters.
/// Bytes that differ from the other side at the same offset are marked.
fn hex_row(
    row: usize,
    bytes: Option<&[u8]>,
    other: Option<&[u8]>,
    side: usize,
    font: &FontId,
    palette: &Palette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = TextFormat::simple(font.clone(), palette.text);
    let weak = TextFormat::simple(font.clone(), palette.line_number);
    let mark = TextFormat {
        background: if side == 0 {
            palette.deleted_word
        } else {
            palette.inserted_word
        },
        ..normal.clone()
    };
    let start = row * ROW_BYTES;
    job.append(&format!("{start:08x}  "), 0.0, weak.clone());
    let byte_at = |data: Option<&[u8]>, i: usize| data.and_then(|d| d.get(i)).copied();
    let mut text = String::new();
    for i in start..start + ROW_BYTES {
        match byte_at(bytes, i) {
            Some(byte) => {
                let format = if byte_at(other, i) == Some(byte) {
                    &normal
                } else {
                    &mark
                };
                job.append(&format!("{byte:02x}"), 0.0, format.clone());
                text.push(if byte.is_ascii_graphic() || byte == b' ' {
                    byte as char
                } else {
                    '.'
                });
            }
            None => job.append("  ", 0.0, normal.clone()),
        }
        job.append(if i % 8 == 7 { "  " } else { " " }, 0.0, normal.clone());
    }
    job.append(&text, 0.0, weak);
    job
}

/// The image, or a smaller copy if a side is longer than `side`, the longest that the graphics
/// card takes.
fn fit_in(image: &Arc<egui::ColorImage>, side: usize) -> Arc<egui::ColorImage> {
    let [width, height] = image.resolution();
    let longest = width.max(height);
    if longest <= side || side == 0 {
        return Arc::clone(image);
    }
    let scaled = |length: usize| (length * side / longest).max(1);
    let (w, h) = (scaled(width), scaled(height));
    let pixels = image.pixels();
    // Each pixel is the average of the pixels that it covers.
    let covered = |i: usize, count: usize, length: usize| {
        let start = i * length / count;
        start..((i + 1) * length / count).max(start + 1)
    };
    let mut small = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (rows, columns) = (covered(y, h, height), covered(x, w, width));
            let count = (rows.len() * columns.len()) as u32;
            let mut sum = [0u32; 4];
            for row in rows {
                for pixel in &pixels[row * width + columns.start..row * width + columns.end] {
                    for (total, part) in sum.iter_mut().zip(pixel.to_array()) {
                        *total += u32::from(part);
                    }
                }
            }
            let [r, g, b, a] = sum.map(|total| (total / count) as u8);
            small.push(Color32::from_rgba_premultiplied(r, g, b, a));
        }
    }
    Arc::new(egui::ColorImage::new([w, h], small))
}

/// Decodes an image, if the bytes are one of the formats that the window knows.
fn decode(bytes: Option<&[u8]>) -> Option<Picture> {
    let bytes = bytes?;
    let format = image::guess_format(bytes).ok()?;
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let (width, height) = reader.into_dimensions().ok()?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    let decoded = image::load_from_memory_with_format(bytes, format).ok()?;
    let rgba = decoded.to_rgba8();
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Some(Picture {
        opaque: rgba.pixels().all(|pixel| pixel.0[3] == 255),
        image: Arc::new(image),
        format: format_name(format),
        texture: None,
    })
}

fn format_name(format: image::ImageFormat) -> &'static str {
    use image::ImageFormat as F;
    match format {
        F::Png => "PNG",
        F::Jpeg => "JPEG",
        F::Gif => "GIF",
        F::Bmp => "BMP",
        F::Ico => "ICO",
        F::WebP => "WebP",
        F::Tiff => "TIFF",
        _ => "Image",
    }
}

/// The left image in gray, with the pixels that differ from the right image in red.
/// Returns the image and the number of pixels that differ.
fn difference(left: &Picture, right: &Picture) -> (Picture, usize) {
    let mut differing = 0;
    let pixels = left
        .image
        .pixels()
        .iter()
        .zip(right.image.pixels())
        .map(|(a, b)| {
            if a == b {
                let [r, g, bl, _] = a.to_array();
                let gray = ((u16::from(r) + u16::from(g) + u16::from(bl)) / 3) as u8;
                let faded = 128 + gray / 2;
                Color32::from_rgb(faded, faded, faded)
            } else {
                differing += 1;
                Color32::from_rgb(230, 30, 30)
            }
        })
        .collect();
    let image = egui::ColorImage::new(left.image.resolution(), pixels);
    (
        Picture {
            image: Arc::new(image),
            opaque: true,
            format: "Difference",
            texture: None,
        },
        differing,
    )
}

/// Number of bytes that differ at the same offset, with the extra bytes of the longer file.
fn differing_bytes(left: Option<&[u8]>, right: Option<&[u8]>) -> usize {
    let (left, right) = (left.unwrap_or_default(), right.unwrap_or_default());
    let common = left.iter().zip(right).filter(|(a, b)| a != b).count();
    common + left.len().abs_diff(right.len())
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Draws the buttons of the list of files and of the swap, if there are any.
fn tools_at_left(ui: &mut Ui, tools: Tools) -> Option<Tool> {
    if tools.files.is_none() && !tools.swap {
        return None;
    }
    let tool = tools.files_button(ui).or(tools.swap_button(ui));
    ui.separator();
    tool
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Arc<[u8]> {
        let image = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes.into()
    }

    #[test]
    fn an_image_too_long_for_the_graphics_card_is_scaled() {
        let red = Color32::from_rgb(200, 0, 0);
        let blue = Color32::from_rgb(0, 0, 100);
        let mut pixels = vec![red; 3 * 4000];
        pixels.extend(vec![blue; 3 * 4000]);
        let image = Arc::new(egui::ColorImage::new([3, 8000], pixels));
        let small = fit_in(&image, 2048);
        assert_eq!(small.resolution(), [1, 2048]);
        assert_eq!(small.pixels()[0], red);
        assert_eq!(small.pixels()[2047], blue);
        assert!(Arc::ptr_eq(&fit_in(&image, 8000), &image));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let view = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 300.0));
        let image = vec2(800.0, 300.0);
        let mut zoom = Zoom::default();
        // The image fits in the middle.
        let fit = zoom.place(view, image);
        assert_eq!(
            fit,
            Rect::from_min_size(pos2(10.0, 95.0), vec2(400.0, 150.0))
        );
        let at = pos2(110.0, 130.0);
        let point =
            |zoom: &Zoom| (at - zoom.place(view, image).min) / zoom.place(view, image).size();
        let before = point(&zoom);
        zoom.scale_at(2.0, at, view, image, image);
        assert!((point(&zoom) - before).length() < 1e-3);
        // Another image has the same size of its pixels.
        let small = vec2(50.0, 40.0);
        assert_eq!(zoom.place(view, small).size(), small * 2.0);
        // A zoom at the smaller one, which fits, does not move the larger one.
        let center = zoom.center;
        zoom.scale_at(2.0, view.center(), view, small, image);
        assert!((zoom.center - center).length() < 1e-4);
        // A drag stops at the edge of the image.
        zoom.scale_in_middle(4.0, view, image);
        assert!((zoom.center - center).length() < 1e-4);
        zoom.scale_in_middle(2.0, view, image);
        zoom.move_by(vec2(9999.0, 9999.0), view, image, image);
        assert_eq!(zoom.place(view, image).min, view.min);
        zoom.move_by(vec2(-10.0, -5.0), view, image, image);
        let moved = zoom.place(view, image).min - view.min;
        assert!((moved - vec2(-10.0, -5.0)).length() < 0.1, "{moved}");
        // A drag moves the image under the pointer as far as the pointer.
        let half = image / 2.0;
        zoom.scale_in_middle(4.0, view, image);
        zoom.center = vec2(0.5, 0.5);
        let before = zoom.place(view, half).min;
        zoom.move_by(vec2(-20.0, -10.0), view, half, image);
        let moved = zoom.place(view, half).min - before;
        assert!((moved - vec2(-20.0, -10.0)).length() < 0.1, "{moved}");
    }

    #[test]
    fn images_of_the_same_size_count_differing_pixels() {
        let left = png(4, 3, |_, _| [10, 20, 30, 255]);
        let right = png(4, 3, |x, y| {
            if x == 1 && y == 2 {
                [255, 0, 0, 255]
            } else {
                [10, 20, 30, 255]
            }
        });
        let mut view = BinaryView::new(Some(left), Some(right));
        view.wait();
        assert!(view.has_images());
        assert_eq!(view.mode, BinaryMode::Images);
        assert_eq!(view.differing_pixels(), Some(1));
        assert!(view.differing_bytes() > 0);
    }

    #[test]
    fn images_of_different_sizes_have_no_difference_image() {
        let mut view = BinaryView::new(
            Some(png(2, 2, |_, _| [0, 0, 0, 255])),
            Some(png(3, 2, |_, _| [0, 0, 0, 255])),
        );
        view.wait();
        assert!(view.has_images());
        assert_eq!(view.differing_pixels(), None);
    }

    #[test]
    fn a_decoder_that_stops_shows_the_bytes() {
        let mut view = BinaryView::new(Some(png(2, 2, |_, _| [0, 0, 0, 255])), None);
        view.wait();
        // As if the thread had stopped without a result.
        let (sender, receiver) = std::sync::mpsc::channel();
        drop(sender);
        view.job = Some(receiver);
        view.decoded = None;
        view.mode_chosen = false;
        assert!(view.poll());
        assert_eq!(view.mode, BinaryMode::Hex);
        assert!(!view.has_images());
    }

    #[test]
    fn other_files_show_bytes() {
        let mut view = BinaryView::new(
            Some(Arc::from(&b"\0abc"[..])),
            Some(Arc::from(&b"\0abd!"[..])),
        );
        // Before the thread ends, nothing is known yet.
        view.wait();
        assert!(!view.has_images());
        assert_eq!(view.mode, BinaryMode::Hex);
        assert_eq!(view.differing_bytes(), 2);
        let mut none = BinaryView::new(None, Some(Arc::from(&b"\0\x01"[..])));
        none.wait();
        assert_eq!(none.differing_bytes(), 2);
    }
}
