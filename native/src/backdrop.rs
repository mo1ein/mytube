use std::sync::{Arc, Mutex};

use eframe::{
    egui::{self, PaintCallbackInfo, Shape},
    glow::{self, HasContext},
};

use crate::{
    CurrentGl, Glass,
    glass::{BackdropTone, GlassProgram},
    paint_callback,
    video::Buffer,
};

pub(crate) struct Backdrop {
    owner: Arc<glow::Context>,
    resources: Mutex<Option<Resources>>,
}

struct Resources {
    program: Option<GlassProgram>,
    buffer: Option<Buffer>,
}

impl Backdrop {
    const ID: &str = "mytube_glass_backdrop";

    pub(crate) fn install(ctx: &egui::Context, owner: Arc<glow::Context>) -> Arc<Self> {
        let backdrop = Arc::new(Self {
            owner,
            resources: Mutex::new(None),
        });
        ctx.data_mut(|data| data.insert_temp(egui::Id::new(Self::ID), backdrop.clone()));
        backdrop
    }

    pub(crate) fn shutdown(&self, current: &CurrentGl<'_>) {
        if current.matches(&self.owner)
            && let Some(resources) = self.resources.lock().unwrap().take()
        {
            if let Some(program) = resources.program {
                program.delete(current);
            }
            if let Some(buffer) = resources.buffer {
                buffer.delete(current);
            }
        }
    }
}

/// Frost the part of the window already painted beneath this surface.
pub fn glass_backdrop(ctx: &egui::Context, glass: Glass, tone: BackdropTone) -> Option<Shape> {
    let backdrop = ctx.data(|data| data.get_temp::<Arc<Backdrop>>(egui::Id::new(Backdrop::ID)))?;
    Some(Shape::Callback(egui::PaintCallback {
        rect: glass.rect,
        callback: Arc::new(paint_callback(move |info, current| {
            if !current.matches(&backdrop.owner) {
                return;
            }
            let mut slot = backdrop.resources.lock().unwrap();
            let resources = slot.get_or_insert_with(|| Resources {
                program: GlassProgram::new(current).ok(),
                buffer: None,
            });
            resources.draw(current, info, glass, tone);
        })),
    }))
}

impl Resources {
    fn draw(
        &mut self,
        current: &CurrentGl<'_>,
        info: PaintCallbackInfo,
        glass: Glass,
        tone: BackdropTone,
    ) {
        let Some(program) = &self.program else { return };
        let visible = info.viewport.intersect(info.clip_rect);
        if !visible.is_positive() {
            return;
        }
        // Include neighboring pixels for the blur and the refracted edges.
        let padding = if glass.frosted { 36. } else { 16. };
        let capture = PaintCallbackInfo {
            viewport: visible.expand(padding),
            ..info
        }
        .viewport_in_pixels();
        let screen = info.screen_size_px.map(|size| size as i32);
        let needed = [capture.width_px, capture.height_px];
        if needed[0] == 0 || needed[1] == 0 {
            return;
        }
        let previous = self
            .buffer
            .as_ref()
            .map_or([0, 0], |buffer| [buffer.size.0, buffer.size.1]);
        let [width, height] = std::array::from_fn(|i| {
            let rounded = (needed[i] as u32).next_multiple_of(64) as i32;
            previous[i].max(rounded).min(screen[i])
        });
        let gl = current.context();
        if previous != [width, height] {
            if let Some(buffer) = self.buffer.take() {
                buffer.delete(current);
            }
            self.buffer = Buffer::new(current, (width, height)).ok();
            // SAFETY: Buffer creation may change both framebuffer bindings.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, current.destination) };
        }
        let Some(buffer) = &self.buffer else { return };
        // Fit the padded region into the reusable texture without copying its unused pixels.
        let x = capture.left_px.min(screen[0] - width);
        let y = capture.from_bottom_px.min(screen[1] - height);
        let left = capture.left_px;
        let bottom = capture.from_bottom_px;
        let right = left + capture.width_px;
        let top = bottom + capture.height_px;
        // SAFETY: Both framebuffers belong to the current context. Copy before
        // sampling so the shader never reads from the active draw framebuffer.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, current.destination);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(buffer.id));
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(
                left,
                bottom,
                right,
                top,
                left - x,
                bottom - y,
                right - x,
                top - y,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, current.destination);
            gl.enable(glow::SCISSOR_TEST);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(buffer.texture));
            let filter = if glass.frosted {
                // Prefilter the capture so the wider blur does not repeat fine detail.
                gl.generate_mipmap(glow::TEXTURE_2D);
                glow::LINEAR_MIPMAP_LINEAR
            } else {
                glow::LINEAR
            };
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter as i32);
        }
        program.draw_backdrop(
            current,
            &info,
            Glass {
                rect: info.viewport,
                ..glass
            },
            buffer.texture,
            [x, y, width, height],
            tone,
        );
    }
}
