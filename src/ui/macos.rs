pub(super) mod context_menu;
pub(super) mod controller_glass;
pub(super) mod library_glass;
pub(super) mod media_buttons;
pub(super) mod settings_glass;

use eframe::egui::Context;
use mytube_native::macos::{AccessibilityMaterial, GlassAccessibility};

pub(super) use mytube_native::macos::{
    NowPlaying, RemoteAction, attach_view, frame_view, native_appearance, parent_view, share_file,
};

pub(super) fn watch_accessibility(ctx: &Context) -> GlassAccessibility {
    use super::control_bar::DisplayMaterial;

    let ctx = ctx.clone();
    GlassAccessibility::new(move |material| {
        match material {
            AccessibilityMaterial::HighContrast => DisplayMaterial::HighContrast,
            AccessibilityMaterial::Opaque => DisplayMaterial::Opaque,
            AccessibilityMaterial::Glass => DisplayMaterial::Glass,
        }
        .apply(&ctx);
    })
}
