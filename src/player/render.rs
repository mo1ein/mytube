use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use crossbeam_channel::Sender;
use eframe::egui;
use mytube_native::{CurrentGl, VideoFrame, VideoRenderer, paint_callback};

use super::{Client, Control, GlProc, Glass, Load, Playback, VideoMask};

thread_local! {
    // eframe draws on its UI thread. The Send + Sync egui callback carries only
    // an ID; the renderer and its native resources stay in that thread's Rc.
    static SURFACES: RefCell<HashMap<u64, Weak<RefCell<Renderer>>>> = RefCell::default();
}

pub(super) struct VideoSurface {
    id: u64,
    renderer: Rc<RefCell<Renderer>>,
}

impl VideoSurface {
    pub(super) fn new(
        core: Client,
        loader: GlProc,
        commands: Sender<Control>,
        state: Arc<Mutex<Playback>>,
        gui: egui::Context,
    ) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let renderer = Rc::new(RefCell::new(Renderer::new(
            core, loader, commands, state, gui,
        )));
        SURFACES.with_borrow_mut(|surfaces| surfaces.insert(id, Rc::downgrade(&renderer)));
        Self { id, renderer }
    }

    pub(super) fn load(&self, load: Load) {
        self.renderer.borrow_mut().load(load);
    }

    pub(super) fn cancel_pending(&self) {
        self.renderer.borrow_mut().pending = None;
    }

    pub(super) fn callback(
        &self,
        rect: egui::Rect,
        glass: Vec<Glass>,
        load_id: u64,
        mask: VideoMask,
    ) -> egui::PaintCallback {
        let id = self.id;
        egui::PaintCallback {
            rect,
            callback: Arc::new(paint_callback(move |info, current| {
                let renderer =
                    SURFACES.with_borrow(|surfaces| surfaces.get(&id).and_then(Weak::upgrade));
                if let Some(renderer) = renderer
                    && let Ok(mut renderer) = renderer.try_borrow_mut()
                {
                    renderer.draw(info, current, &glass, load_id, mask);
                }
            })),
        }
    }

    pub(super) fn shutdown(&self, gl: Option<&CurrentGl<'_>>) {
        self.renderer.borrow_mut().destroy(gl);
    }
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        let _ = SURFACES.try_with(|surfaces| surfaces.borrow_mut().remove(&self.id));
    }
}

struct Renderer {
    video: VideoRenderer,
    gui: egui::Context,
    commands: Sender<Control>,
    state: Arc<Mutex<Playback>>,
    pending: Option<Load>,
    failed: bool,
}

impl Renderer {
    fn new(
        core: Client,
        loader: GlProc,
        commands: Sender<Control>,
        state: Arc<Mutex<Playback>>,
        gui: egui::Context,
    ) -> Self {
        Self {
            video: VideoRenderer::new(core.0, loader, gui.clone()),
            gui,
            commands,
            state,
            pending: None,
            failed: false,
        }
    }

    fn load(&mut self, load: Load) {
        if self.video.is_initialized() {
            let _ = self.commands.send(Control::Load(load));
        } else {
            self.pending = Some(load);
        }
    }

    fn draw(
        &mut self,
        info: egui::PaintCallbackInfo,
        current: &CurrentGl<'_>,
        glass: &[Glass],
        load_id: u64,
        mask: VideoMask,
    ) {
        if self.failed {
            return;
        }
        let present = {
            let playback = self.state.lock().unwrap();
            if playback.load_id != load_id {
                return;
            }
            playback.frame_ready
        };
        let result = self.video.draw(
            info,
            current,
            VideoFrame {
                glass,
                present,
                mask,
            },
            || {
                if let Some(load) = self.pending.take() {
                    let _ = self.commands.send(Control::Load(load));
                }
            },
        );
        if let Err(error) = result {
            self.failed = true;
            self.state.lock().unwrap().error =
                Some(format!("Could not render the video: {error:#}"));
            let _ = self.commands.send(Control::Stop);
            self.gui.request_repaint();
        }
    }

    fn destroy(&mut self, current: Option<&CurrentGl<'_>>) {
        self.failed = true;
        self.pending = None;
        self.video.shutdown(current);
    }
}
