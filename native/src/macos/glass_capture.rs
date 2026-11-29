use std::sync::Arc;

use crate::graphics::CurrentGl;
use eframe::glow::{self, HasContext};
use objc2::rc::Retained;
use objc2_foundation::NSData;

pub struct Capture {
    owner: Arc<glow::Context>,
    framebuffer: glow::Framebuffer,
    renderbuffer: glow::Renderbuffer,
    previous_draw: Option<glow::Framebuffer>,
    previous_read: Option<glow::Framebuffer>,
    previous_renderbuffer: Option<glow::Renderbuffer>,
    size: [i32; 2],
}

impl Capture {
    pub fn begin(current: &CurrentGl<'_>, size: [i32; 2]) -> Option<Self> {
        let gl = current.context();
        let [width, height] = size;
        // SAFETY: The token guarantees a current context. Both
        // attachments and the saved bindings belong to that context.
        unsafe {
            let limit = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE);
            if width <= 0 || height <= 0 || width > limit || height > limit {
                return None;
            }
            let framebuffer = gl.create_framebuffer().ok()?;
            let Ok(renderbuffer) = gl.create_renderbuffer() else {
                gl.delete_framebuffer(framebuffer);
                return None;
            };
            let capture = Self {
                owner: Arc::clone(current.owner()),
                framebuffer,
                renderbuffer,
                previous_draw: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                previous_read: gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                previous_renderbuffer: gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING),
                size,
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(renderbuffer));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, width, height);
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(renderbuffer),
            );
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                capture.restore(gl);
                return None;
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            Some(capture)
        }
    }

    pub fn finish(self, current: &CurrentGl<'_>) -> Option<(Retained<NSData>, usize, usize)> {
        if !current.matches(&self.owner) {
            return None;
        }
        let gl = current.context();
        // SAFETY: The token matches the context that owns this capture.
        let bitmap = unsafe { self.read_pixels(gl) };
        // SAFETY: The same context remains current for cleanup.
        unsafe { self.restore(gl) };
        let (pixels, width, height) = bitmap?;
        Some((NSData::from_vec(pixels), width, height))
    }

    unsafe fn restore(self, gl: &glow::Context) {
        // SAFETY: The current context owns these bindings and attachments.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.previous_draw);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, self.previous_read);
            gl.bind_renderbuffer(glow::RENDERBUFFER, self.previous_renderbuffer);
            gl.delete_framebuffer(self.framebuffer);
            gl.delete_renderbuffer(self.renderbuffer);
        }
    }

    unsafe fn read_pixels(&self, gl: &glow::Context) -> Option<(Vec<u8>, usize, usize)> {
        let [width, height] = self.size.map(|dimension| dimension as usize);
        let stride = width.checked_mul(4)?;
        let len = stride.checked_mul(height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, 0);

        let pack_parameters = [
            (glow::PACK_ALIGNMENT, 1),
            (glow::PACK_ROW_LENGTH, 0),
            (glow::PACK_SKIP_ROWS, 0),
            (glow::PACK_SKIP_PIXELS, 0),
        ];
        // SAFETY: This framebuffer belongs to the current context. With no
        // pack buffer or pack offsets, RGBA8 writes exactly width * height * 4
        // bytes into the live Rust slice.
        unsafe {
            let buffer = gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING);
            let previous = pack_parameters.map(|(name, _)| gl.get_parameter_i32(name));
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            for (name, value) in pack_parameters {
                gl.pixel_store_i32(name, value);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
            gl.read_pixels(
                0,
                0,
                self.size[0],
                self.size[1],
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            for ((name, _), value) in pack_parameters.into_iter().zip(previous) {
                gl.pixel_store_i32(name, value);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, buffer);
        }

        // OpenGL reads bottom first. Core Graphics expects the top row first.
        for top in 0..height / 2 {
            let bottom = (height - 1 - top) * stride;
            let (upper, lower) = pixels.split_at_mut(bottom);
            upper[top * stride..(top + 1) * stride].swap_with_slice(&mut lower[..stride]);
        }
        Some((pixels, width, height))
    }
}
