use std::{
    ffi::{CStr, c_void},
    marker::PhantomData,
    ptr,
    rc::Rc,
    sync::Arc,
};

use eframe::{
    egui::{self, PaintCallbackInfo},
    egui_glow::CallbackFn,
    glow,
};

/// Proof that eframe has made this OpenGL context current on this thread.
/// It borrows the context for one paint or shutdown callback.
pub struct CurrentGl<'a> {
    context: &'a Arc<glow::Context>,
    pub(crate) destination: Option<glow::Framebuffer>,
    _thread: PhantomData<Rc<()>>,
}

impl<'a> CurrentGl<'a> {
    /// # Safety
    ///
    /// The context must be current for this scope. Callers must not switch
    /// the current context while this token is alive.
    unsafe fn from_current(
        context: &'a Arc<glow::Context>,
        destination: Option<glow::Framebuffer>,
    ) -> Self {
        Self {
            context,
            destination,
            _thread: PhantomData,
        }
    }

    pub(crate) fn context(&self) -> &'a glow::Context {
        self.context
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn owner(&self) -> &Arc<glow::Context> {
        self.context
    }

    pub(crate) fn matches(&self, owner: &Arc<glow::Context>) -> bool {
        Arc::ptr_eq(self.context, owner)
    }
}

pub fn paint_callback(
    paint: impl Fn(PaintCallbackInfo, &CurrentGl<'_>) + Send + Sync + 'static,
) -> CallbackFn {
    CallbackFn::new(move |info, painter| {
        // SAFETY: eframe invokes glow paint callbacks with the painter's
        // context current. The token does not outlive this invocation.
        let current = unsafe { CurrentGl::from_current(painter.gl(), painter.intermediate_fbo()) };
        paint(info, &current);
    })
}

pub(crate) type ProcAddress = dyn Fn(&CStr) -> *const c_void + Send + Sync;

/// An OpenGL function loader paired with the eframe context that created it.
#[derive(Clone)]
pub struct GlProc {
    pub(crate) lookup: Arc<ProcAddress>,
    pub(crate) owner: Arc<glow::Context>,
}

pub trait DesktopApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput);
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame);
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame);
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4];
    fn on_exit(&mut self, current: Option<&CurrentGl<'_>>);
}

pub fn run_native<A: DesktopApp + 'static>(
    title: &str,
    options: eframe::NativeOptions,
    create: impl FnOnce(&egui::Context, Option<GlProc>) -> A + 'static,
) -> eframe::Result {
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            let loader = cc
                .get_proc_address
                .clone()
                .zip(cc.gl.clone())
                .map(|(lookup, owner)| GlProc { lookup, owner });
            #[cfg(not(target_os = "macos"))]
            let backdrop = cc
                .gl
                .clone()
                .map(|owner| crate::backdrop::Backdrop::install(&cc.egui_ctx, owner));
            Ok(Box::new(EframeApp {
                app: create(&cc.egui_ctx, loader),
                owner: cc.gl.clone(),
                #[cfg(not(target_os = "macos"))]
                backdrop,
            }))
        }),
    )
}

struct EframeApp<A> {
    app: A,
    owner: Option<Arc<glow::Context>>,
    #[cfg(not(target_os = "macos"))]
    backdrop: Option<Arc<crate::backdrop::Backdrop>>,
}

impl<A: DesktopApp> eframe::App for EframeApp<A> {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.app.raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        let current = gl
            .zip(self.owner.as_ref())
            .filter(|(gl, owner)| ptr::eq(*gl, owner.as_ref()))
            .map(|(_, owner)| {
                // SAFETY: Desktop Glow calls on_exit with its context current,
                // before destroying the painter. The token stays in this callback.
                unsafe { CurrentGl::from_current(owner, None) }
            });
        self.app.on_exit(current.as_ref());
        #[cfg(not(target_os = "macos"))]
        if let Some((backdrop, current)) = self.backdrop.as_ref().zip(current.as_ref()) {
            backdrop.shutdown(current);
        }
    }
}
