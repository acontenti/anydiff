//! The comparison of two files that are not text: images side by side or their difference,
//! and the bytes of any file in hexadecimal.

use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Color32, FontId, TextFormat, Ui, vec2};

use crate::colors::Palette;
use crate::tools::{Tool, Tools};

/// Bytes in one row of the hexadecimal view.
const ROW_BYTES: usize = 16;

/// Images with more pixels are not decoded.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryMode {
    /// The two images side by side.
    Images,
    /// One image that marks the pixels that differ.
    Difference,
    /// The bytes in hexadecimal.
    Hex,
}

/// A decoded image.
struct Picture {
    image: Arc<egui::ColorImage>,
    format: &'static str,
    texture: Option<egui::TextureHandle>,
}

/// What a background thread works out from the bytes of the two files.
struct Decoded {
    /// The decoded images, if the files are images.
    pictures: [Option<Picture>; 2],
    /// The image of the difference and its number of differing pixels,
    /// if both images have the same size.
    difference: Option<(Picture, usize)>,
    /// Number of bytes that differ at the same offset, counting the bytes past the end
    /// of the shorter file.
    differing_bytes: usize,
}

impl Decoded {
    fn new(left: Option<&[u8]>, right: Option<&[u8]>) -> Decoded {
        let pictures = [decode(left), decode(right)];
        let difference = match &pictures {
            [Some(a), Some(b)] if a.image.resolution() == b.image.resolution() => {
                Some(difference(a, b))
            }
            _ => None,
        };
        Decoded {
            pictures,
            difference,
            differing_bytes: differing_bytes(left, right),
        }
    }
}

pub struct BinaryView {
    /// The bytes of the left and right file. None for a side without a file.
    bytes: [Option<Arc<[u8]>>; 2],
    /// The images and the counts of differences, once the thread that works them out ends.
    decoded: Option<Decoded>,
    job: Option<std::sync::mpsc::Receiver<Decoded>>,
    pub mode: BinaryMode,
    /// The user chose the mode before the images were decoded: it stays.
    mode_chosen: bool,
}

impl BinaryView {
    /// Starts decoding the images on a background thread, so that large images do not stop
    /// the window.
    pub fn new(left: Option<Arc<[u8]>>, right: Option<Arc<[u8]>>) -> BinaryView {
        let (sender, receiver) = std::sync::mpsc::channel();
        let (a, b) = (left.clone(), right.clone());
        std::thread::spawn(move || {
            let _ = sender.send(Decoded::new(a.as_deref(), b.as_deref()));
        });
        BinaryView {
            bytes: [left, right],
            decoded: None,
            job: Some(receiver),
            mode: BinaryMode::Images,
            mode_chosen: false,
        }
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

    /// Number of pixels that differ, if both sides are images of the same size.
    pub fn differing_pixels(&self) -> Option<usize> {
        let decoded = self.decoded.as_ref()?;
        decoded.difference.as_ref().map(|(_, count)| *count)
    }

    pub fn differing_bytes(&self) -> usize {
        self.decoded.as_ref().map_or(0, |d| d.differing_bytes)
    }

    /// Draws the toolbar and the comparison. `labels` names the two sides.
    /// Returns the button of `tools` that the user clicked.
    pub fn show(&mut self, ui: &mut Ui, labels: [&str; 2], tools: Tools) -> Option<Tool> {
        let palette = Palette::new(ui.visuals().dark_mode);
        let mut tool = None;
        if !self.poll() {
            ui.horizontal(|ui| {
                tool = tools_at_left(ui, tools);
                ui.spinner();
                ui.label("Decoding the images…");
                if ui.button("Show the bytes").clicked() {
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
        ui.horizontal(|ui| {
            tool = tools_at_left(ui, tools);
            if self.has_images() {
                let before = self.mode;
                ui.selectable_value(&mut self.mode, BinaryMode::Images, "Images");
                if self.differing_pixels().is_some() {
                    ui.selectable_value(&mut self.mode, BinaryMode::Difference, "Difference")
                        .on_hover_text("The pixels that differ in red, over the left image");
                }
                ui.selectable_value(&mut self.mode, BinaryMode::Hex, "Hex");
                self.mode_chosen |= self.mode != before;
                ui.separator();
            }
            let summary = match (self.differing_pixels(), differing_bytes) {
                (_, 0) => "The files are equal".to_string(),
                (Some(pixels), _) => format!(
                    "{} differ, {}",
                    count(pixels, "pixel", "pixels"),
                    count(differing_bytes, "byte", "bytes")
                ),
                (None, bytes) => format!("{} differ", count(bytes, "byte", "bytes")),
            };
            ui.label(summary);
            if tools.history.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    tool = tool.or(tools.history_button(ui));
                });
            }
        });
        ui.separator();
        match self.mode {
            BinaryMode::Images => self.show_images(ui, labels),
            BinaryMode::Difference => self.show_difference(ui),
            BinaryMode::Hex => self.show_hex(ui, labels, &palette),
        }
        tool
    }

    fn show_images(&mut self, ui: &mut Ui, labels: [&str; 2]) {
        let ctx = ui.ctx().clone();
        let width = (ui.available_width() - 12.0) / 2.0;
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            for (side, label) in labels.into_iter().enumerate() {
                ui.allocate_ui(vec2(width, height), |ui| {
                    ui.set_min_width(width);
                    ui.vertical(|ui| {
                        ui.strong(label);
                        let size = self.bytes[side].as_ref().map(|b| b.len());
                        let picture = self
                            .decoded
                            .as_mut()
                            .and_then(|d| d.pictures[side].as_mut());
                        match (picture, size) {
                            (Some(picture), Some(size)) => {
                                let [w, h] = picture.image.resolution();
                                ui.weak(format!(
                                    "{} · {w} × {h} · {}",
                                    picture.format,
                                    count(size, "byte", "bytes")
                                ));
                                paint_picture(ui, &ctx, picture, side, width);
                            }
                            (None, Some(size)) => {
                                ui.weak(format!("Not an image · {}", count(size, "byte", "bytes")));
                            }
                            (_, None) => {
                                ui.weak("No file on this side");
                            }
                        }
                    });
                });
                if side == 0 {
                    ui.separator();
                }
            }
        });
    }

    fn show_difference(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let width = ui.available_width();
        if let Some((picture, _)) = self.decoded.as_mut().and_then(|d| d.difference.as_mut()) {
            paint_picture(ui, &ctx, picture, 2, width);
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

/// Paints an image scaled to fit the width and the height left, never above twice its size.
fn paint_picture(ui: &mut Ui, ctx: &egui::Context, picture: &mut Picture, id: usize, width: f32) {
    let texture = picture.texture.get_or_insert_with(|| {
        let side = ctx.input(|i| i.max_texture_side);
        ctx.load_texture(
            format!("anydiff image {id}"),
            fit_in(&picture.image, side),
            egui::TextureOptions::LINEAR,
        )
    });
    let [w, h] = picture.image.resolution();
    let (w, h) = (w as f32, h as f32);
    let scale = (width / w).min(ui.available_height() / h).clamp(0.01, 2.0);
    let size = vec2(w * scale, h * scale);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    // A checkerboard shows the transparent parts.
    let cell = 8.0;
    let painter = ui.painter_at(rect);
    let (light, dark) = (Color32::from_gray(200), Color32::from_gray(160));
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left();
        let mut column = row;
        while x < rect.right() {
            let color = if column % 2 == 0 { light } else { dark };
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), vec2(cell, cell)),
                0.0,
                color,
            );
            x += cell;
            column += 1;
        }
        y += cell;
        row += 1;
    }
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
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
