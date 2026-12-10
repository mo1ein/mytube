//! Render foreground controls into the content of an AppKit glass view. The original
//! player view keeps all mouse, keyboard, and accessibility interaction.
use super::settings_glass::view_rect;
use crate::player::{Glass, VideoMask};
use dispatch2::MainThreadBound;
use eframe::{
    egui::{self, Context, Rect, Ui, epaint::ClippedShape},
    egui_glow,
};
use mytube_native::{
    macos::{Capture, GlassView},
    paint_callback,
};
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::NSView;
use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(in crate::ui) struct ControllerGlass {
    surfaces: Vec<Glass>,
    overlays: Vec<Overlay>,
    start: usize,
}

#[derive(Default)]
struct Overlay {
    view: Option<Arc<MainThreadBound<GlassView>>>,
    previous: Vec<ClippedShape>,
    pixels: [i32; 2],
    painted: Arc<AtomicBool>,
}
impl Drop for Overlay {
    fn drop(&mut self) {
        if let (Some(view), Some(mtm)) = (&self.view, MainThreadMarker::new()) {
            view.get(mtm).view().removeFromSuperview();
        }
    }
}
impl ControllerGlass {
    pub fn begin(&mut self, ui: &Ui, start: usize, surfaces: &mut Vec<Glass>) {
        self.start = start;
        self.surfaces = std::mem::take(surfaces);
        self.surfaces.retain(|g| ui.clip_rect().intersects(g.rect));
    }
    pub fn finish(&mut self, ui: &Ui, root: Option<&NSView>, mask: VideoMask, mini: bool) {
        self.finish_layer(
            ui.ctx(),
            ui.layer_id(),
            ui.clip_rect(),
            root,
            Some((mask, mini)),
        );
    }

    pub fn dialog_view(&self) -> Option<&NSView> {
        Some(
            self.overlays
                .first()?
                .view
                .as_ref()?
                .get(MainThreadMarker::new()?)
                .view(),
        )
    }

    pub fn dialog(
        &mut self,
        response: &egui::Response,
        start: usize,
        radius: f32,
        root: Option<&NSView>,
    ) {
        let rect = response.rect;
        self.start = start;
        self.surfaces = vec![Glass {
            rect,
            radius,
            frosted: true,
            symbol: None,
            opacity: 1.,
        }];
        self.finish_layer(&response.ctx, response.layer_id, rect, root, None);
    }

    pub fn sidebar(
        &mut self,
        ctx: &Context,
        layer: egui::LayerId,
        rect: Rect,
        root: Option<&NSView>,
    ) {
        self.start = 0;
        self.surfaces = vec![Glass {
            rect,
            radius: 0.,
            frosted: true,
            symbol: None,
            opacity: 1.,
        }];
        // Include the hovered playlist thumbnail's scrub preview above the native glass.
        // Shapes extending beyond the panel still paint into the main window.
        if root.is_some() {
            ctx.graphics_mut(|graphics| {
                let preview =
                    std::mem::take(graphics.entry(crate::ui::preview::card_preview_layer()));
                let panel = graphics.entry(layer);
                for entry in preview.all_entries() {
                    panel.add(entry.clip_rect, entry.shape.clone());
                }
            });
        }
        self.finish_layer(ctx, layer, rect, root, None);
    }

    fn finish_layer(
        &mut self,
        ctx: &Context,
        layer: egui::LayerId,
        clip: Rect,
        root: Option<&NSView>,
        video: Option<(VideoMask, bool)>,
    ) {
        let Some(root) = root else {
            self.hide();
            return;
        };
        let surfaces = std::mem::take(&mut self.surfaces);
        self.overlays.resize_with(surfaces.len(), Overlay::default);
        if surfaces.is_empty() {
            return;
        }
        let entries = ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            let mut captured = vec![Vec::new(); surfaces.len()];
            let mut moved = vec![];
            for (index, entry) in list.all_entries().enumerate().skip(self.start) {
                let bounds = entry
                    .shape
                    .visual_bounding_rect()
                    .intersect(entry.clip_rect);
                for (i, surface) in surfaces.iter().enumerate() {
                    let rect = surface.rect.intersect(clip);
                    if matches!(entry.shape, egui::Shape::Callback(_))
                        || !bounds.is_positive()
                        || !rect.intersects(bounds)
                    {
                        continue;
                    }
                    let mut entry = entry.clone();
                    entry.clip_rect = entry.clip_rect.intersect(rect);
                    entry.clip_rect = entry.clip_rect.translate(-rect.min.to_vec2());
                    entry.shape.translate(-rect.min.to_vec2());
                    captured[i].push(entry);
                    if rect.expand(1.).contains_rect(bounds) {
                        moved.push(index);
                    }
                }
            }
            for i in moved {
                list.reset_shape(egui::layers::ShapeIdx(i));
            }
            captured
        });
        for ((surface, overlay), entries) in
            surfaces.into_iter().zip(&mut self.overlays).zip(entries)
        {
            let rect = surface.rect.intersect(clip);
            overlay.show(
                ctx,
                layer,
                root,
                rect,
                (
                    surface,
                    video
                        .map(|(mask, _)| mask.corners(rect))
                        .unwrap_or_default(),
                    video.is_some_and(|(_, mini)| mini) && !surface.frosted,
                ),
                entries,
            );
        }
    }
    pub fn hide(&mut self) {
        self.overlays.clear();
        self.surfaces.clear();
    }
}
impl Overlay {
    fn show(
        &mut self,
        ctx: &Context,
        layer: egui::LayerId,
        root: &NSView,
        rect: Rect,
        material: (Glass, egui::CornerRadius, bool),
        entries: Vec<ClippedShape>,
    ) {
        let (surface, corners, clear) = material;
        let mtm = root.mtm();
        let host = self
            .view
            .get_or_insert_with(|| Arc::new(MainThreadBound::new(GlassView::new(mtm), mtm)));
        let glass = host.get(mtm);
        let view = glass.view();
        super::attach_view(view, root);
        let viewport = ctx.viewport_rect();
        let frame = view_rect(root.bounds(), root.isFlipped(), viewport, rect);
        if view.frame() != frame {
            view.setFrame(frame);
        }
        let unit = frame.size.width / f64::from(rect.width());
        glass.style(
            f64::from(surface.radius) * unit,
            corners,
            unit,
            f64::from(surface.opacity),
            surface.symbol,
            clear,
        );
        let scale = ctx.pixels_per_point();
        let pixels = [
            (rect.width() * scale).ceil() as i32,
            (rect.height() * scale).ceil() as i32,
        ];
        if self.painted.load(Ordering::Acquire) && pixels == self.pixels && entries == self.previous
        {
            return;
        }
        // A discarded egui pass never runs its GL callbacks.
        self.painted = Arc::default();
        let painted = Arc::clone(&self.painted);
        self.pixels = pixels;
        self.previous = entries;
        // Egui paints the original meshes and font atlas. A tightly sized framebuffer
        // at the bottom-left of the GL viewport supplies the native foreground layer.
        let offset = egui::vec2(0., viewport.height() - pixels[1] as f32 / scale);
        let capture = Arc::new(MainThreadBound::new(RefCell::new(None::<Capture>), mtm));
        let begin = Arc::clone(&capture);
        let host = Arc::clone(host);
        ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            let callback = |f: egui_glow::CallbackFn| {
                egui::Shape::Callback(egui::PaintCallback {
                    rect,
                    callback: Arc::new(f),
                })
            };
            list.add(
                rect,
                callback(paint_callback(move |_, current| {
                    if let Some(mtm) = MainThreadMarker::new() {
                        let mut slot = begin.get(mtm).borrow_mut();
                        if slot.is_none() {
                            *slot = Capture::begin(current, pixels);
                        }
                    }
                })),
            );
            for entry in &self.previous {
                let mut shape = entry.shape.clone();
                shape.translate(offset);
                list.add(entry.clip_rect.translate(offset), shape);
            }
            list.add(
                rect,
                callback(paint_callback(move |_, current| {
                    let Some(mtm) = MainThreadMarker::new() else {
                        return;
                    };
                    let Some(capture) = capture.get(mtm).borrow_mut().take() else {
                        return;
                    };
                    let bitmap = capture.finish(current);
                    let published = bitmap.is_some_and(|(data, width, height)| {
                        host.get(mtm).publish(&data, width, height).is_some()
                    });
                    painted.store(published, Ordering::Release);
                })),
            );
        });
    }
}
