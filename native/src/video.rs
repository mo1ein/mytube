use std::{cell::OnceCell, sync::Arc};

use anyhow::{Context as _, Result, bail, ensure};
use eframe::{
    egui,
    glow::{self, HasContext},
};

use crate::{
    GlProc, Glass, VideoMask,
    glass::GlassProgram,
    graphics::CurrentGl,
    mpv::{Client, RenderContext},
};

pub struct VideoFrame<'a> {
    pub glass: &'a [Glass],
    pub present: bool,
    pub mask: VideoMask,
}

/// Renders directly into a GPU framebuffer owned by the eframe GL context.
pub struct VideoRenderer {
    core: Arc<Client>,
    loader: GlProc,
    gui: egui::Context,
    context: Option<RenderContext>,
    buffer: Option<Buffer>,
    glass: OnceCell<Option<GlassProgram>>,
}

impl VideoRenderer {
    pub fn new(core: Arc<Client>, loader: GlProc, gui: egui::Context) -> Self {
        Self {
            core,
            loader,
            gui,
            context: None,
            buffer: None,
            glass: OnceCell::new(),
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.context.is_some()
    }

    pub fn draw(
        &mut self,
        info: egui::PaintCallbackInfo,
        current: &CurrentGl<'_>,
        frame: VideoFrame<'_>,
        on_initialized: impl FnOnce(),
    ) -> Result<()> {
        if !current.matches(&self.loader.owner) {
            return Ok(());
        }
        let result = self.paint(info, current, frame, on_initialized);
        // egui reestablishes its remaining GL state after each callback.
        // SAFETY: The painter's context and framebuffer are current.
        unsafe {
            current
                .context()
                .bind_framebuffer(glow::FRAMEBUFFER, current.destination);
        }
        result
    }

    fn paint(
        &mut self,
        info: egui::PaintCallbackInfo,
        current: &CurrentGl<'_>,
        VideoFrame {
            glass,
            present,
            mask,
        }: VideoFrame<'_>,
        on_initialized: impl FnOnce(),
    ) -> Result<()> {
        if !info.viewport.intersects(info.clip_rect) {
            return Ok(());
        }
        // Keep the render size stable when a scroll area moves part of the video
        // off-screen. The framebuffer blit is clipped separately below.
        let pixel = |point: f32| (point * info.pixels_per_point).round() as i32;
        let left = pixel(info.viewport.left());
        let right = pixel(info.viewport.right());
        let screen_height = i32::try_from(info.screen_size_px[1]).unwrap_or(i32::MAX);
        let bottom = screen_height.saturating_sub(pixel(info.viewport.bottom()));
        let top = screen_height.saturating_sub(pixel(info.viewport.top()));
        let size = (right.saturating_sub(left), top.saturating_sub(bottom));
        if size.0 <= 0 || size.1 <= 0 {
            return Ok(());
        }
        let gl = current.context();
        // SAFETY: The token guarantees that the GL context is current.
        // The render API assumes default GL enable states. egui's painter
        // enters the callback with blending and clipping enabled.
        unsafe {
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
        if self.context.is_none() {
            // SAFETY: The paint callback has the loader's GL context current.
            let context = unsafe {
                RenderContext::new(self.core.clone(), self.loader.clone(), self.gui.clone())
            }?;
            self.context = Some(context);
            on_initialized();
        }
        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size != size)
        {
            if let Some(old) = self.buffer.take() {
                old.delete(current);
            }
            self.buffer = Some(Buffer::new(current, size)?);
        }
        let buffer = self.buffer.as_ref().context("Missing video framebuffer")?;
        let context = self
            .context
            .as_mut()
            .context("Missing mpv render context")?;
        // SAFETY: Both the renderer and the framebuffer belong to the current
        // GL context and buffer.size matches the allocated texture.
        unsafe { context.render(buffer.id.0.get(), buffer.size, glow::RGBA8) }?;
        // Keep servicing mpv while it primes the new file, but the framebuffer may
        // still contain the preceding movie until playback restarts for this load.
        if !present {
            return Ok(());
        }

        let clip = info.clip_rect_in_pixels();
        // SAFETY: The active painter owns the destination and this renderer
        // owns the source framebuffer in the same current context.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(buffer.id));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, current.destination);

            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(
                clip.left_px,
                clip.from_bottom_px,
                clip.width_px,
                clip.height_px,
            );
        }
        if mask.radius > 0 {
            let program = self
                .glass
                .get_or_init(|| GlassProgram::new(current).ok())
                .as_ref()
                .context("Could not initialize the rounded video shader")?;
            program.draw_video(
                current,
                &info,
                mask,
                buffer.texture,
                [left, bottom, size.0, size.1],
            );
        } else {
            // SAFETY: The read and draw framebuffers above are live in the
            // current context, and the source rectangle fits the video buffer.
            unsafe {
                gl.blit_framebuffer(
                    0,
                    0,
                    size.0,
                    size.1,
                    left,
                    bottom,
                    right,
                    top,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
            }
        }
        for &glass in glass {
            if info
                .viewport
                .intersect(info.clip_rect)
                .intersects(glass.rect)
                && let Some(program) = self.glass.get_or_init(|| GlassProgram::new(current).ok())
            {
                program.draw(
                    current,
                    &info,
                    glass,
                    mask,
                    buffer.texture,
                    [left, bottom, size.0, size.1],
                );
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self, gl: Option<&CurrentGl<'_>>) {
        let context = self.context.take();
        let buffer = self.buffer.take();
        let glass = self.glass.take().flatten();
        if let Some(current) = gl.filter(|current| current.matches(&self.loader.owner)) {
            if let Some(context) = context {
                // SAFETY: GL is current and matches the renderer's context.
                unsafe { context.close() };
            }
            if let Some(buffer) = buffer {
                buffer.delete(current);
            }
            if let Some(program) = glass {
                program.delete(current);
            }
        }
    }
}

pub(super) struct Buffer {
    pub id: glow::Framebuffer,
    pub texture: glow::Texture,
    pub size: (i32, i32),
}

impl Buffer {
    pub fn new(current: &CurrentGl<'_>, size: (i32, i32)) -> Result<Self> {
        let gl = current.context();
        // SAFETY: The token guarantees a current context and these names are
        // created and used exclusively by this renderer on that context.
        unsafe {
            let max = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE);
            ensure!(
                size.0 > 0 && size.1 > 0 && size.0 <= max && size.1 <= max,
                "Render surface exceeds the GPU texture limit"
            );
            let id = gl.create_framebuffer().map_err(anyhow::Error::msg)?;
            let texture = match gl.create_texture() {
                Ok(texture) => texture,
                Err(error) => {
                    gl.delete_framebuffer(id);
                    bail!("{error}");
                }
            };
            let buffer = Self { id, texture, size };
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            for axis in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, axis, glow::CLAMP_TO_EDGE as i32);
            }
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size.0,
                size.1,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(id));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                buffer.delete(current);
                bail!("The GPU did not accept the framebuffer");
            }
            Ok(buffer)
        }
    }

    pub fn delete(self, current: &CurrentGl<'_>) {
        let gl = current.context();
        // SAFETY: The renderer checks the current context against its owner.
        unsafe {
            gl.delete_framebuffer(self.id);
            gl.delete_texture(self.texture);
        }
    }
}
