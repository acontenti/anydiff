use std::sync::Arc;

use egui::viewport::ResizeDirection;
use egui::{Color32, CursorIcon, Rect, Sense, Ui, ViewportCommand, vec2};

/// The logo as PNG, 256 by 256 pixels.
pub const LOGO_PNG: &[u8] = include_bytes!("../../../assets/anydiff.png");

/// Height of the title bar that replaces the bar of the system.
pub const TITLE_BAR_HEIGHT: f32 = 34.0;
/// macOS draws the buttons of the window at the left of the title bar, and resizes the window.
pub const SYSTEM_BUTTONS: bool = cfg!(target_os = "macos");
/// Width of the edges that resize the window.
const RESIZE_EDGE: f32 = 5.0;

/// The icon of the window. On macOS it is that of the Dock, for a program outside a bundle.
pub fn icon() -> Option<Arc<egui::IconData>> {
    #[cfg(target_os = "macos")]
    let png: &[u8] = {
        if objc2_foundation::NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some()
        {
            // An empty icon leaves that of the bundle.
            return Some(Arc::default());
        }
        include_bytes!("../../../assets/macos/anydiff.png")
    };
    #[cfg(not(target_os = "macos"))]
    let png = LOGO_PNG;
    eframe::icon_data::from_png_bytes(png).ok().map(Arc::new)
}

/// The logo as a texture, loaded once.
pub fn logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("anydiff logo");
    if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(texture);
    }
    {
        let icon = eframe::icon_data::from_png_bytes(LOGO_PNG).ok()?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        // Mipmaps keep the edges smooth at the small size of the title bar
        let options = egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        };
        let texture = ctx.load_texture("anydiff logo", image, options);
        ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    }
}

fn is_maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Makes the whole bar move the window, and a double click maximize or restore it.
/// Call it before the widgets of the bar, so that they get the clicks first.
pub fn drag_area(ui: &mut Ui, rect: Rect) {
    let response = ui.interact(
        rect,
        ui.scope_id().with("title bar drag"),
        Sense::click_and_drag(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TitleBar, true, "Title bar"));
    if response.double_clicked() {
        let maximized = is_maximized(ui);
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// The space at the left of the title bar for the buttons that the system draws.
pub fn system_buttons_width(ui: &Ui) -> f32 {
    // macOS hides them in full screen.
    if !SYSTEM_BUTTONS || ui.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return 0.0;
    }
    let zoom = ui.ctx().zoom_factor();
    #[cfg(target_os = "macos")]
    if let Some(width) = crate::system_buttons::place(f64::from(TITLE_BAR_HEIGHT * zoom)) {
        return width as f32 / zoom;
    }
    76.0 / zoom
}

/// Minimize, maximize or restore, and close, laid out right to left.
pub fn window_buttons(ui: &mut Ui) {
    use egui_phosphor::regular as icon;
    let maximized = is_maximized(ui);
    let close_hover = Color32::from_rgb(0xc4, 0x2b, 0x1c);
    if window_button(ui, icon::X, "Close", Some(close_hover)) {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
    let (glyph, name) = if maximized {
        (icon::COPY, "Restore")
    } else {
        (icon::SQUARE, "Maximize")
    };
    if window_button(ui, glyph, name, None) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    if window_button(ui, icon::MINUS, "Minimize", None) {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

/// A flat button the size of the title bar. Returns true when clicked.
fn window_button(ui: &mut Ui, glyph: &str, name: &str, hover_fill: Option<Color32>) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(44.0, TITLE_BAR_HEIGHT), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let visuals = ui.visuals();
    let mut color = visuals.text_color();
    if response.hovered() {
        let fill = hover_fill.unwrap_or(visuals.widgets.hovered.weak_bg_fill);
        ui.painter().rect_filled(rect, 0.0, fill);
        if hover_fill.is_some() {
            color = Color32::WHITE;
        }
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(14.0),
        color,
    );
    response.on_hover_text(name).clicked()
}

/// Thin zones along the edges and corners of the window that resize it.
/// Call it last, so that the zones are above the other widgets.
pub fn resize_edges(ui: &mut Ui, window: Rect) {
    if SYSTEM_BUTTONS || is_maximized(ui) {
        return;
    }
    let e = RESIZE_EDGE;
    let (l, r, t, b) = (window.left(), window.right(), window.top(), window.bottom());
    let zones = [
        (
            Rect::from_min_max(egui::pos2(l + e, t), egui::pos2(r - e, t + e)),
            ResizeDirection::North,
            CursorIcon::ResizeNorth,
        ),
        (
            Rect::from_min_max(egui::pos2(l + e, b - e), egui::pos2(r - e, b)),
            ResizeDirection::South,
            CursorIcon::ResizeSouth,
        ),
        (
            Rect::from_min_max(egui::pos2(l, t + e), egui::pos2(l + e, b - e)),
            ResizeDirection::West,
            CursorIcon::ResizeWest,
        ),
        (
            Rect::from_min_max(egui::pos2(r - e, t + e), egui::pos2(r, b - e)),
            ResizeDirection::East,
            CursorIcon::ResizeEast,
        ),
        (
            Rect::from_min_max(egui::pos2(l, t), egui::pos2(l + e, t + e)),
            ResizeDirection::NorthWest,
            CursorIcon::ResizeNorthWest,
        ),
        (
            Rect::from_min_max(egui::pos2(r - e, t), egui::pos2(r, t + e)),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNorthEast,
        ),
        (
            Rect::from_min_max(egui::pos2(l, b - e), egui::pos2(l + e, b)),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeSouthWest,
        ),
        (
            Rect::from_min_max(egui::pos2(r - e, b - e), egui::pos2(r, b)),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeSouthEast,
        ),
    ];
    for (rect, direction, cursor) in zones {
        let response = ui.interact(
            rect,
            ui.scope_id().with(("resize", direction as u8)),
            Sense::drag(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Splitter, true, "Resize the window")
        });
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
