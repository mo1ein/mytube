use eframe::egui::{
    Color32, Frame, Painter, Rect, Shape, Ui,
    epaint::{Mesh, Shadow},
};
use mytube_native::BackdropTone;

use super::{control_bar::DisplayMaterial, theme};
use crate::player::Glass;

pub(super) fn background(ui: &Ui, base: Color32) {
    let rect = ui.max_rect();
    if theme::menu_material(ui.ctx()) != DisplayMaterial::Glass {
        ui.painter().rect_filled(rect, 0, base);
        return;
    }

    // Use a neutral interior backdrop where the window compositor cannot supply glass.
    let (top, bottom) = if ui.visuals().dark_mode {
        (Color32::from_gray(33), Color32::from_gray(29))
    } else {
        (
            Color32::from_rgb(192, 197, 200),
            Color32::from_rgb(205, 208, 210),
        )
    };
    let strength = theme::glass_amount(ui.ctx());
    let top = base.lerp_to_gamma(top, strength);
    let bottom = base.lerp_to_gamma(bottom, strength);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(Shape::mesh(mesh));
}

pub(super) fn backdrop(
    painter: &Painter,
    rect: Rect,
    radius: u8,
    frosted: bool,
    tone: BackdropTone,
) -> Option<Shape> {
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
        tone,
    )
}

fn tone(ui: &Ui) -> BackdropTone {
    if ui.visuals().dark_mode {
        BackdropTone::Dark
    } else {
        BackdropTone::Light
    }
}

fn tint(ui: &Ui, base: Color32) -> Color32 {
    base.gamma_multiply(1. - 0.62 * theme::glass_amount(ui.ctx()))
}

pub(super) fn button(
    ui: &Ui,
    rect: Rect,
    radius: u8,
    fill: Color32,
    hot: bool,
    selected: bool,
) -> bool {
    if theme::menu_material(ui.ctx()) != DisplayMaterial::Glass || ui.is_sizing_pass() {
        return false;
    }
    let painter = ui.painter();
    let Some(glass) = backdrop(painter, rect, radius, false, tone(ui)) else {
        return false;
    };
    let strength = theme::glass_amount(ui.ctx());
    let fill = if selected {
        Color32::from_rgba_unmultiplied(0, 83, 179, 225)
    } else {
        fill.gamma_multiply((1. - strength).powi(2))
    };
    painter.add(glass);
    painter.rect_filled(rect, radius, fill);
    if hot {
        let highlight = if ui.visuals().dark_mode {
            Color32::from_white_alpha(22)
        } else {
            Color32::from_black_alpha(18)
        };
        painter.rect_filled(rect, radius, highlight.gamma_multiply(strength));
    }
    true
}

pub(super) fn surface(ui: &Ui, rect: Rect, radius: u8, fill: Color32) {
    let fill = if let Some(glass) = backdrop(ui.painter(), rect, radius, true, tone(ui)) {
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
    if let Some(glass) = backdrop(ui.painter(), rect, frame.corner_radius.nw, true, tone(ui)) {
        let shadow = frame.shadow.as_shape(rect, frame.corner_radius);
        ui.painter()
            .set(background, Shape::Vec(vec![shadow.into(), glass]));
        prepared.frame.shadow = Shadow::NONE;
        prepared.frame.fill = tint(ui, frame.fill);
    }
    prepared.end(ui);
    result
}
