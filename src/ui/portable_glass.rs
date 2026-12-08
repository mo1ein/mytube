use eframe::egui::{
    Color32, Frame, Painter, Rect, Shape, Ui,
    epaint::{Mesh, Shadow},
};

use super::{control_bar::DisplayMaterial, theme};
use crate::player::Glass;

pub(super) fn background(ui: &Ui, base: Color32) {
    let rect = ui.max_rect();
    if theme::menu_material(ui.ctx()) != DisplayMaterial::Glass {
        ui.painter().rect_filled(rect, 0, base);
        return;
    }

    // Give the library a softly lit backdrop inside the window, even on desktops
    // whose compositors cannot supply one.
    let (cool, warm) = if ui.visuals().dark_mode {
        (Color32::from_rgb(44, 58, 79), Color32::from_rgb(57, 43, 53))
    } else {
        (
            Color32::from_rgb(218, 231, 251),
            Color32::from_rgb(248, 229, 231),
        )
    };
    let strength = theme::glass_amount(ui.ctx());
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), base.lerp_to_gamma(cool, strength));
    mesh.colored_vertex(rect.right_top(), base);
    mesh.colored_vertex(rect.left_bottom(), base);
    mesh.colored_vertex(rect.right_bottom(), base.lerp_to_gamma(warm, strength));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(Shape::mesh(mesh));
}

pub(super) fn backdrop(painter: &Painter, rect: Rect, radius: u8, frosted: bool) -> Option<Shape> {
    if !painter.is_visible() || !painter.clip_rect().intersects(rect) {
        return None;
    }
    let ctx = painter.ctx();
    mytube_native::glass_backdrop(
        ctx,
        Glass {
            rect,
            radius: f32::from(radius),
            opacity: theme::glass_amount(ctx) * painter.opacity(),
            frosted,
            symbol: None,
        },
    )
}

fn tint(ui: &Ui, base: Color32) -> Color32 {
    base.gamma_multiply(1. - 0.48 * theme::glass_amount(ui.ctx()))
}

pub(super) fn surface(ui: &Ui, rect: Rect, radius: u8, fill: Color32) {
    let fill = if let Some(glass) = backdrop(ui.painter(), rect, radius, true) {
        ui.painter().add(glass);
        tint(ui, fill)
    } else {
        fill
    };
    ui.painter().rect_filled(rect, radius, fill);
}

pub(super) fn frame<R>(ui: &mut Ui, frame: Frame, content: impl FnOnce(&mut Ui) -> R) -> R {
    if theme::menu_material(ui.ctx()) != DisplayMaterial::Glass || ui.is_sizing_pass() {
        return frame.show(ui, content).inner;
    }

    // Preserve the frame's shadow and draw the tint and controls over the lens.
    let background = ui.painter().add(Shape::Noop);
    let mut prepared = frame.begin(ui);
    let result = content(&mut prepared.content_ui);
    let rect = frame.widget_rect(prepared.content_ui.min_rect());
    if let Some(glass) = backdrop(ui.painter(), rect, frame.corner_radius.nw, true) {
        let shadow = frame.shadow.as_shape(rect, frame.corner_radius);
        ui.painter()
            .set(background, Shape::Vec(vec![shadow.into(), glass]));
        prepared.frame.shadow = Shadow::NONE;
        prepared.frame.fill = tint(ui, frame.fill);
    }
    prepared.end(ui);
    result
}
