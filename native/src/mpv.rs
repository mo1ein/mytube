// Subset of mpv's public client.h, render.h, and render_gl.h ABIs.

use std::{
    env,
    ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void},
    panic,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{Arc, Mutex, MutexGuard},
};

use crate::graphics::{GlProc, ProcAddress};
use anyhow::{Context, Result, anyhow, bail, ensure};
use crossbeam_channel::{Receiver, Sender, bounded};
use eframe::egui;
use libloading::Library;

// Opaque C handles have the same pointer ABI but are not interchangeable.
#[repr(C)]
struct RawClient {
    _opaque: [u8; 0],
}

#[repr(C)]
struct RawRenderContext {
    _opaque: [u8; 0],
}

type ClientHandle = *mut RawClient;
type RenderHandle = *mut RawRenderContext;
type Notify = Option<unsafe extern "C" fn(*mut c_void)>;

#[derive(Clone, Copy)]
#[repr(i32)]
pub enum Format {
    String = 1,
    Flag = 3,
    Double = 5,
}

#[repr(C)]
struct RawEvent {
    id: c_int,
    _error: c_int,
    reply: u64,
    data: *const c_void,
}

#[repr(C)]
struct RawProperty {
    _name: *const c_char,
    format: c_int,
    data: *const c_void,
}

#[repr(C)]
struct RawStartFile {
    playlist_entry_id: i64,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    _playlist_insert_id: i64,
    _playlist_insert_num_entries: c_int,
}

#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}

impl RenderParam {
    const END: Self = Self {
        kind: 0,
        data: std::ptr::null_mut(),
    };

    fn new<T>(kind: c_int, data: *mut T) -> Self {
        Self {
            kind,
            data: data.cast(),
        }
    }
}

#[repr(C)]
struct GlInit {
    lookup: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    context: *mut c_void,
}

#[repr(C)]
struct Fbo {
    id: c_int,
    w: c_int,
    h: c_int,
    format: c_int,
}

macro_rules! api {
    ($($name:ident: $function:ty),* $(,)?) => {
        struct Api { _library: Library, $($name: $function,)* }
        impl Api {
            fn open(path: &Path) -> Result<Self> {
                // SAFETY: We load the configured or installed libmpv; it may run initializers.
                // Keeping Library in Api keeps every resolved symbol mapped.
                let library = unsafe { Library::new(path) }.with_context(|| format!("Could not load {}", path.display()))?;
                // SAFETY: The signatures below match the public libmpv C ABI.
                $(let $name = unsafe { *library.get::<$function>(concat!(stringify!($name), "\0").as_bytes())? };)*
                let api = Self { _library: library, $($name,)* };
                // SAFETY: The version query needs no handle or initialization.
                ensure!((unsafe { (api.mpv_client_api_version)() } >> 16) == 2, "Unsupported libmpv client API");
                Ok(api)
            }
        }
    }
}

api! {
    mpv_client_api_version: unsafe extern "C" fn() -> c_ulong,
    mpv_create: unsafe extern "C" fn() -> ClientHandle,
    mpv_initialize: unsafe extern "C" fn(ClientHandle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(ClientHandle),
    mpv_set_option_string: unsafe extern "C" fn(ClientHandle, *const c_char, *const c_char) -> c_int,
    mpv_command_async: unsafe extern "C" fn(ClientHandle, u64, *const *const c_char) -> c_int,
    mpv_command: unsafe extern "C" fn(ClientHandle, *const *const c_char) -> c_int,
    mpv_get_property: unsafe extern "C" fn(ClientHandle, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_free: unsafe extern "C" fn(*mut c_void),
    mpv_observe_property: unsafe extern "C" fn(ClientHandle, u64, *const c_char, c_int) -> c_int,
    mpv_set_wakeup_callback: unsafe extern "C" fn(ClientHandle, Notify, *mut c_void),
    mpv_wait_event: unsafe extern "C" fn(ClientHandle, c_double) -> *const RawEvent,
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    mpv_render_context_create: unsafe extern "C" fn(*mut RenderHandle, ClientHandle, *mut RenderParam) -> c_int,
    mpv_render_context_set_update_callback: unsafe extern "C" fn(RenderHandle, Notify, *mut c_void),
    mpv_render_context_render: unsafe extern "C" fn(RenderHandle, *mut RenderParam) -> c_int,
    mpv_render_context_free: unsafe extern "C" fn(RenderHandle),
}

pub struct Client {
    api: Api,
    handle: NonNull<RawClient>,
    event_reader: Mutex<()>,
}

// SAFETY: libmpv's client API permits moving the handle and calling it from
// multiple threads. The mutex enforces the single-reader rule for mpv_wait_event;
// render handles are separate and never shared through Client.
unsafe impl Send for Client {}
// SAFETY: The client calls exposed through &Client are thread-safe under the
// same rules, and destruction requires exclusive ownership.
unsafe impl Sync for Client {}

impl Client {
    pub fn open(options: &[(&CStr, &CStr)]) -> Result<Self> {
        let api = library()?;
        // SAFETY: mpv_create needs no arguments. Client owns the returned handle.
        let handle =
            NonNull::new(unsafe { (api.mpv_create)() }).context("Could not start libmpv")?;
        let core = Self {
            api,
            handle,
            event_reader: Mutex::new(()),
        };
        let set_option = |key: &CStr, value: &CStr| {
            // SAFETY: The handle is uninitialized and both C strings are live.
            core.check(unsafe {
                (core.api.mpv_set_option_string)(core.handle.as_ptr(), key.as_ptr(), value.as_ptr())
            })
            .with_context(|| format!("Setting mpv option {}", key.to_string_lossy()))
        };
        // Older libmpv releases use the original name for the software-friendly profile.
        set_option(c"profile", c"fast").or_else(|_| set_option(c"profile", c"sw-fast"))?;
        for (key, value) in [
            (c"vo", c"libmpv"),
            (c"idle", c"yes"),
            (c"keep-open", c"yes"),
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"access-references", c"no"),
            (c"hwdec", c"auto-safe"),
            (c"terminal", c"no"),
            (c"osc", c"no"),
            (c"volume-max", c"100"),
            (c"input-default-bindings", c"no"),
        ] {
            set_option(key, value)?;
        }
        for &(key, value) in options {
            set_option(key, value)?;
        }
        // SAFETY: This is the sole initialization of the newly created handle.
        core.check(unsafe { (core.api.mpv_initialize)(core.handle.as_ptr()) })?;
        Ok(core)
    }

    fn check(&self, code: c_int) -> Result<()> {
        ensure!(code >= 0, "{}", self.error(code));
        Ok(())
    }

    pub fn error(&self, code: c_int) -> String {
        // SAFETY: libmpv returns a static, NUL-terminated error description.
        unsafe { CStr::from_ptr((self.api.mpv_error_string)(code)) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn supports_option(&self, key: &str) -> bool {
        self.property(&format!("option-info/{key}/name")).is_some()
    }

    pub fn property(&self, name: &str) -> Option<String> {
        let name = CString::new(name).ok()?;
        let mut text: *mut c_char = ptr::null_mut();
        // SAFETY: Format::String takes a char ** output. The key and output
        // pointer are valid for the call on this live client.
        let code = unsafe {
            (self.api.mpv_get_property)(
                self.handle.as_ptr(),
                name.as_ptr(),
                Format::String as c_int,
                ptr::from_mut(&mut text).cast(),
            )
        };
        if code < 0 {
            return None;
        }
        let text = OwnedMpvString {
            api: &self.api,
            data: NonNull::new(text)?,
        };
        // SAFETY: Success with MPV_FORMAT_STRING returns an owned C string.
        let value = unsafe { CStr::from_ptr(text.data.as_ptr()) };
        Some(value.to_string_lossy().into_owned())
    }

    pub fn command(&self, args: &[&CStr], reply: u64) -> Result<()> {
        with_command_args(args, |args| {
            // SAFETY: mpv copies the null-terminated array and its strings before returning.
            self.check(unsafe {
                (self.api.mpv_command_async)(self.handle.as_ptr(), reply, args.as_ptr())
            })
        })
    }

    pub fn command_sync(&self, args: &[&CStr]) -> Result<()> {
        with_command_args(args, |args| {
            // SAFETY: The null-terminated array and each string remain live for the call.
            self.check(unsafe { (self.api.mpv_command)(self.handle.as_ptr(), args.as_ptr()) })
        })
    }

    pub fn events(&self) -> Result<Events<'_>> {
        let reader = self.event_reader.try_lock().map_err(|_| {
            anyhow!("The libmpv event queue already has a reader or was interrupted")
        })?;
        Ok(Events {
            client: self,
            _reader: reader,
            wake: None,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: The handle is owned here. Readers borrow it and an active
        // render context keeps a strong reference to this client.
        unsafe { (self.api.mpv_terminate_destroy)(self.handle.as_ptr()) };
    }
}

struct OwnedMpvString<'a> {
    api: &'a Api,
    data: NonNull<c_char>,
}

impl Drop for OwnedMpvString<'_> {
    fn drop(&mut self) {
        // SAFETY: mpv allocated this string and the allocating library is live.
        unsafe { (self.api.mpv_free)(self.data.as_ptr().cast()) };
    }
}

fn with_command_args<T>(
    args: &[&CStr],
    call: impl FnOnce(&[*const c_char]) -> Result<T>,
) -> Result<T> {
    ensure!(!args.is_empty(), "An mpv command needs a name");
    let mut inline = [ptr::null(); 8];
    if args.len() < inline.len() {
        for (slot, arg) in inline.iter_mut().zip(args) {
            *slot = arg.as_ptr();
        }
        call(&inline[..=args.len()])
    } else {
        let pointers: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ptr())
            .chain([ptr::null()])
            .collect();
        call(&pointers)
    }
}

#[cfg(test)]
mod tests {
    use super::with_command_args;

    #[test]
    fn command_argument_arrays_preserve_order_and_termination() {
        let args = [c"set", c"a", c"b", c"c", c"d", c"e", c"f", c"g"];
        for count in 1..=args.len() {
            let expected = &args[..count];
            with_command_args(expected, |pointers| {
                assert_eq!(pointers.len(), count + 1);
                assert!(pointers[count].is_null());
                assert!(
                    pointers[..count]
                        .iter()
                        .copied()
                        .eq(expected.iter().map(|value| value.as_ptr()))
                );
                Ok(())
            })
            .unwrap();
        }
        assert!(with_command_args(&[], |_| Ok(())).is_err());
    }
}

pub struct Events<'a> {
    client: &'a Client,
    _reader: MutexGuard<'a, ()>,
    wake: Option<Arc<Sender<()>>>,
}

impl Events<'_> {
    pub fn notifications(&mut self) -> Receiver<()> {
        let (wake, events) = bounded(1);
        let wake = Arc::new(wake);
        // SAFETY: The Arc keeps the sender at a stable address. Replacing or clearing the
        // callback synchronizes with mpv before the old sender is dropped.
        unsafe {
            (self.client.api.mpv_set_wakeup_callback)(
                self.client.handle.as_ptr(),
                Some(wake_client),
                Arc::as_ptr(&wake).cast_mut().cast(),
            );
        }
        self.wake = Some(wake);
        events
    }

    pub fn observe(&self, tag: u64, name: &CStr, format: Format) {
        // SAFETY: The name is a live C string and Format is a supported ABI value.
        unsafe {
            (self.client.api.mpv_observe_property)(
                self.client.handle.as_ptr(),
                tag,
                name.as_ptr(),
                format as c_int,
            );
        }
    }

    pub fn next(&mut self, timeout: f64) -> Event {
        // SAFETY: This guard exclusively owns event reads. No borrowed data
        // escapes this call, so the next read can invalidate mpv's buffer.
        unsafe {
            let event = (self.client.api.mpv_wait_event)(self.client.handle.as_ptr(), timeout);
            event.as_ref().map_or(Event::None, |event| event.decode())
        }
    }
}

impl Drop for Events<'_> {
    fn drop(&mut self) {
        if self.wake.is_some() {
            // SAFETY: The client is live and the sender outlives detachment,
            // including if the reader exits by unwinding.
            unsafe {
                (self.client.api.mpv_set_wakeup_callback)(
                    self.client.handle.as_ptr(),
                    None,
                    ptr::null_mut(),
                );
            }
        }
    }
}

unsafe extern "C" fn wake_client(data: *mut c_void) {
    // SAFETY: Events keeps the sender live until callbacks are detached.
    let _ = unsafe { &*data.cast::<Sender<()>>() }.try_send(());
}

#[derive(Debug)]
pub enum Event {
    None,
    Shutdown,
    StartFile(i64),
    EndFile { entry: i64, reason: EndReason },
    FileLoaded,
    Seek,
    PlaybackRestart,
    Property { tag: u64, value: Value },
    Other,
}

#[derive(Debug)]
pub enum EndReason {
    Eof,
    Error(c_int),
    Other,
}

#[derive(Debug)]
pub enum Value {
    Flag(bool),
    Double(f64),
    String(Option<String>),
}

impl RawEvent {
    /// The event and its data must be the most recent event from this client.
    unsafe fn decode(&self) -> Event {
        // SAFETY: The caller holds the event reader. The event ID determines
        // each payload's C type, and all reads happen before polling again.
        unsafe {
            match self.id {
                0 => Event::None,
                1 => Event::Shutdown,
                6 => self
                    .data
                    .cast::<RawStartFile>()
                    .as_ref()
                    .map_or(Event::Other, |start| {
                        Event::StartFile(start.playlist_entry_id)
                    }),
                7 => self
                    .data
                    .cast::<RawEndFile>()
                    .as_ref()
                    .map_or(Event::Other, |end| Event::EndFile {
                        entry: end.playlist_entry_id,
                        reason: match end.reason {
                            0 => EndReason::Eof,
                            4 => EndReason::Error(end.error),
                            _ => EndReason::Other,
                        },
                    }),
                8 => Event::FileLoaded,
                20 => Event::Seek,
                21 => Event::PlaybackRestart,
                22 => self
                    .data
                    .cast::<RawProperty>()
                    .as_ref()
                    .and_then(|p| p.decode())
                    .map_or(Event::Other, |value| Event::Property {
                        tag: self.reply,
                        value,
                    }),
                _ => Event::Other,
            }
        }
    }
}

impl RawProperty {
    /// The property must be a live property-change payload from mpv.
    unsafe fn decode(&self) -> Option<Value> {
        // SAFETY: mpv's format identifies the type at data. For strings it
        // supplies a pointer to a char pointer, and copies outlive the event.
        unsafe {
            match self.format {
                f if f == Format::Flag as c_int => {
                    Some(Value::Flag(*self.data.cast::<c_int>().as_ref()? != 0))
                }
                f if f == Format::Double as c_int => {
                    Some(Value::Double(*self.data.cast::<c_double>().as_ref()?))
                }
                f if f == Format::String as c_int => {
                    let text = *self.data.cast::<*const c_char>().as_ref()?;
                    let value = (!text.is_null())
                        .then(|| CStr::from_ptr(text).to_str().ok().map(str::to_owned))
                        .flatten();
                    Some(Value::String(value))
                }
                _ => None,
            }
        }
    }
}

pub(crate) struct RenderContext {
    native: Option<NativeRenderContext>,
    _gui: Arc<egui::Context>,
}

struct NativeRenderContext {
    handle: NonNull<RawRenderContext>,
    client: Arc<Client>,
    _loader: Arc<Arc<ProcAddress>>,
}

impl RenderContext {
    /// The OpenGL context used by loader must be current on this thread.
    pub(crate) unsafe fn new(
        client: Arc<Client>,
        loader: GlProc,
        gui: egui::Context,
    ) -> Result<Self> {
        let loader = Arc::new(loader.lookup);
        let mut init = GlInit {
            lookup: get_proc,
            context: Arc::as_ptr(&loader).cast_mut().cast(),
        };
        let mut params = [
            RenderParam::new(1, c"opengl".as_ptr().cast_mut()),
            RenderParam::new(2, &mut init),
            RenderParam::END,
        ];
        let mut handle = ptr::null_mut();
        // SAFETY: The caller has the correct GL context current. Params and
        // output storage live through the call; the loader stays live through the render context.
        client.check(unsafe {
            (client.api.mpv_render_context_create)(
                &mut handle,
                client.handle.as_ptr(),
                params.as_mut_ptr(),
            )
        })?;
        let handle = NonNull::new(handle).context("mpv returned an empty render context")?;
        let gui = Arc::new(gui);
        // SAFETY: The context is live and gui is stable until callback removal.
        unsafe {
            (client.api.mpv_render_context_set_update_callback)(
                handle.as_ptr(),
                Some(next_frame),
                Arc::as_ptr(&gui).cast_mut().cast(),
            );
        }
        Ok(Self {
            native: Some(NativeRenderContext {
                handle,
                client,
                _loader: loader,
            }),
            _gui: gui,
        })
    }

    /// The same OpenGL context used to create this renderer must be current,
    /// and framebuffer must be live in that context with the given dimensions.
    pub(crate) unsafe fn render(
        &mut self,
        framebuffer: u32,
        size: (i32, i32),
        format: u32,
    ) -> Result<()> {
        let native = self
            .native
            .as_ref()
            .context("The mpv render context has closed")?;
        let mut fbo = Fbo {
            id: framebuffer as c_int,
            w: size.0,
            h: size.1,
            format: format as c_int,
        };
        let (mut flip, mut block): (c_int, c_int) = (1, 0);
        let mut params = [
            RenderParam::new(3, &mut fbo),    // MPV_RENDER_PARAM_OPENGL_FBO
            RenderParam::new(4, &mut flip),   // MPV_RENDER_PARAM_FLIP_Y
            RenderParam::new(12, &mut block), // MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME
            RenderParam::END,
        ];
        // SAFETY: The caller supplies the current GL context and framebuffer.
        // The render parameters stay live until the call returns.
        native.client.check(unsafe {
            (native.client.api.mpv_render_context_render)(
                native.handle.as_ptr(),
                params.as_mut_ptr(),
            )
        })
    }

    /// The same OpenGL context used to create this renderer must be current.
    pub(crate) unsafe fn close(mut self) {
        if let Some(native) = self.native.take() {
            native.detach_callback();
            // SAFETY: The caller supplies the current GL context. The client
            // and loader outlive destruction of the render handle.
            unsafe { (native.client.api.mpv_render_context_free)(native.handle.as_ptr()) };
        }
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        if let Some(native) = self.native.take() {
            native.detach_callback();
            // During abnormal teardown we cannot assume GL is current. Keep
            // the native renderer and its dependencies alive: destroying either
            // the renderer without GL or the client before the renderer is UB.
            std::mem::forget(native);
        }
    }
}

impl NativeRenderContext {
    fn detach_callback(&self) {
        // SAFETY: Detachment uses no GL state and synchronizes with pending
        // callbacks before the Rust callback data can be dropped.
        unsafe {
            (self.client.api.mpv_render_context_set_update_callback)(
                self.handle.as_ptr(),
                None,
                ptr::null_mut(),
            );
        }
    }
}

unsafe extern "C" fn get_proc(data: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: libmpv passes our live loader and a NUL-terminated symbol name.
    let (lookup, name) = unsafe { (&*data.cast::<Arc<ProcAddress>>(), CStr::from_ptr(name)) };
    panic::catch_unwind(panic::AssertUnwindSafe(|| lookup(name).cast_mut()))
        .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn next_frame(data: *mut c_void) {
    // SAFETY: The egui context stays alive until callback detachment.
    let gui = unsafe { &*data.cast::<egui::Context>() };
    // egui can call an application-provided repaint handler. Keep any unwind
    // on the Rust side of libmpv's callback boundary.
    let _ = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        gui.request_repaint_of(egui::ViewportId::ROOT);
    }));
}

fn library() -> Result<Api> {
    if let Some(path) = std::env::var_os("MYTUBE_LIBMPV").map(PathBuf::from) {
        ensure!(
            path.is_absolute(),
            "MYTUBE_LIBMPV must point to an absolute path"
        );
        return Api::open(&path);
    }
    let path = Path::new(if cfg!(windows) {
        "libmpv-2.dll"
    } else if cfg!(target_os = "macos") {
        "libmpv.2.dylib"
    } else {
        "libmpv.so.2"
    });
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let bundled = dir.join(path);
        if bundled.is_file() {
            return Api::open(&bundled);
        }
        #[cfg(target_os = "macos")]
        if let Some(contents) = dir.parent()
            && let Ok(location) = std::fs::read_to_string(contents.join("Resources/libmpv-path"))
        {
            let library = PathBuf::from(location.trim());
            if library.is_absolute() && library.is_file() {
                return Api::open(&library);
            }
        }
    }
    #[cfg(target_os = "macos")]
    for prefix in ["/opt/homebrew", "/usr/local"] {
        let library = Path::new(prefix).join("opt/mpv/lib").join(path);
        if library.is_file() {
            return Api::open(&library);
        }
    }
    #[cfg(not(windows))]
    if let Ok(library) = Api::open(path) {
        return Ok(library);
    }
    bail!("MyTube couldn't find the libmpv playback engine. Run the MyTube installer again.")
}
