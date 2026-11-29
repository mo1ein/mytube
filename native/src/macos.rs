mod form_controls;
mod glass_capture;
mod menu;
mod native_form;
mod native_glass;
mod youtube;
pub use youtube::YouTubePlayer;

pub use form_controls::{menu_rate, settings_window};
pub use glass_capture::Capture;
pub use menu::{MenuTarget, on_main_run_loop};
pub use native_form::{PlayerForm, set_background, style_surface};
pub use native_glass::{GlassButton, GlassView, glyph_alpha, set_button_clip};

use std::{path::Path, ptr::NonNull};

use crossbeam_channel::{Receiver, unbounded};
use eframe::egui::{Context, Rect};
use objc2::{
    AnyThread, MainThreadMarker,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAccessibilityHighContrastAqua,
    NSAppearanceNameAccessibilityHighContrastDarkAqua, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSApplication, NSSharingServicePicker, NSView, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol,
    NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL,
};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemPropertyPlaybackDuration,
    MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoMediaType,
    MPNowPlayingInfoPropertyElapsedPlaybackTime, MPNowPlayingInfoPropertyMediaType,
    MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand,
    MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn frame_view(frame: &eframe::Frame) -> Option<Retained<NSView>> {
    let _main_thread = MainThreadMarker::new()?;
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // SAFETY: The live window handle provides an NSView pointer and the
    // main-thread marker lets us retain it for use beyond the handle borrow.
    unsafe { Retained::retain(appkit.ns_view.cast::<NSView>().as_ptr()) }
}

pub fn parent_view(view: &NSView) -> Option<Retained<NSView>> {
    let _window = view.window()?;
    // SAFETY: The live window owns the attached view hierarchy. AppKit
    // accesses it on the main thread and we retain the parent immediately.
    unsafe { view.superview() }
}

pub fn attach_view(view: &NSView, parent: &NSView) {
    // The catalog and controller views are mounted directly under their host.
    if !view.isDescendantOf(parent) {
        parent.addSubview(view);
    }
}

pub fn native_appearance(dark: bool, high_contrast: bool) -> Option<Retained<NSAppearance>> {
    // SAFETY: These AppKit strings are exported on supported macOS versions.
    let name = unsafe {
        match (dark, high_contrast) {
            (true, true) => NSAppearanceNameAccessibilityHighContrastDarkAqua,
            (false, true) => NSAppearanceNameAccessibilityHighContrastAqua,
            (true, false) => NSAppearanceNameDarkAqua,
            (false, false) => NSAppearanceNameAqua,
        }
    };
    NSAppearance::appearanceNamed(name)
}

pub enum AccessibilityMaterial {
    HighContrast,
    Opaque,
    Glass,
}

pub struct GlassAccessibility {
    center: Retained<NSNotificationCenter>,
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl GlassAccessibility {
    pub fn new(change: impl Fn(AccessibilityMaterial) + Send + Sync + 'static) -> Self {
        change(accessibility_material());
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let callback = block2::RcBlock::new(move |_: NonNull<NSNotification>| {
            change(accessibility_material());
        });
        // SAFETY: The framework copies the block. It captures only a
        // thread-safe callback and can run on the notification thread.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                None,
                &callback,
            )
        };
        Self { center, observer }
    }
}

impl Drop for GlassAccessibility {
    fn drop(&mut self) {
        // SAFETY: This center issued the observer token we still own.
        unsafe { self.center.removeObserver((*self.observer).as_ref()) };
    }
}

fn accessibility_material() -> AccessibilityMaterial {
    let workspace = NSWorkspace::sharedWorkspace();
    if workspace.accessibilityDisplayShouldIncreaseContrast() {
        AccessibilityMaterial::HighContrast
    } else if workspace.accessibilityDisplayShouldReduceTransparency()
        || !objc2::available!(macos = 26.0)
    {
        AccessibilityMaterial::Opaque
    } else {
        AccessibilityMaterial::Glass
    }
}

pub fn share_file(path: &Path, button: Rect, viewport: Rect) -> bool {
    let Some(main_thread) = MainThreadMarker::new() else {
        return false;
    };
    let Some(view) = NSApplication::sharedApplication(main_thread)
        .keyWindow()
        .and_then(|window| window.contentView())
    else {
        return false;
    };
    let Some(url) = NSURL::from_file_path(path) else {
        return false;
    };
    let items = NSArray::from_slice(&[url.as_ref()]);
    // SAFETY: Every item in this array is a live file NSURL that implements
    // NSPasteboardWriting. The picker is created on the main thread.
    let picker =
        unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let bounds = view.bounds();
    let scale_x = bounds.size.width / f64::from(viewport.width());
    let scale_y = bounds.size.height / f64::from(viewport.height());
    let size = NSSize::new(
        f64::from(button.width()) * scale_x,
        f64::from(button.height()) * scale_y,
    );
    let position = button.min - viewport.min;
    let x = bounds.origin.x + f64::from(position.x) * scale_x;
    let y = f64::from(position.y) * scale_y;
    let (y, edge) = if view.isFlipped() {
        (bounds.origin.y + y, NSRectEdge::MaxY)
    } else {
        (
            bounds.origin.y + bounds.size.height - y - size.height,
            NSRectEdge::MinY,
        )
    };
    picker.showRelativeToRect_ofView_preferredEdge(
        NSRect::new(NSPoint::new(x, y), size),
        &view,
        edge,
    );
    true
}

#[derive(Clone, Copy)]
pub enum RemoteAction {
    Play,
    Pause,
    Toggle,
    Seek(f64),
    Previous,
    Next,
}

struct RemoteCommand {
    command: Retained<MPRemoteCommand>,
    token: Retained<AnyObject>,
}

impl RemoteCommand {
    fn enable(&self, enabled: bool) {
        // SAFETY: This command is retained from the main-thread command center.
        unsafe { self.command.setEnabled(enabled) }
    }
}

impl Drop for RemoteCommand {
    fn drop(&mut self) {
        self.enable(false);
        // SAFETY: MediaPlayer issued this token for this exact command.
        unsafe { self.command.removeTarget(Some(&self.token)) };
    }
}

pub struct NowPlaying {
    info: Retained<MPNowPlayingInfoCenter>,
    _main_thread: MainThreadMarker,
    seek: RemoteCommand,
    previous: RemoteCommand,
    next: RemoteCommand,
    _transport: [RemoteCommand; 3],
    events: Receiver<RemoteAction>,
    availability: Option<(bool, bool, bool)>,
    published: Option<(i64, f64, f64, MPNowPlayingPlaybackState)>,
}

impl NowPlaying {
    pub fn new(ctx: &Context, main_thread: MainThreadMarker) -> Self {
        let (sender, events) = unbounded();
        // SAFETY: Fetch the system's singleton centers on the main thread.
        let (info, center) = unsafe {
            (
                MPNowPlayingInfoCenter::defaultCenter(),
                MPRemoteCommandCenter::sharedCommandCenter(),
            )
        };
        let install = |command: Retained<MPRemoteCommand>, action| {
            let send = sender.clone();
            let ctx = ctx.clone();
            let callback = block2::RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                use MPRemoteCommandHandlerStatus as Status;
                let action = if matches!(action, RemoteAction::Seek(_)) {
                    // SAFETY: MediaPlayer passes a live event for the duration of the block.
                    let event = unsafe { event.as_ref() };
                    let Some(event) = event.downcast_ref::<MPChangePlaybackPositionCommandEvent>()
                    else {
                        return Status::CommandFailed;
                    };
                    // SAFETY: The downcast checked the event class and the callback owns the borrow.
                    let position = unsafe { event.positionTime() };
                    if !position.is_finite() {
                        return Status::CommandFailed;
                    }
                    RemoteAction::Seek(position)
                } else {
                    action
                };
                if send.send(action).is_err() {
                    return Status::NoActionableNowPlayingItem;
                }
                ctx.request_repaint();
                Status::Success
            });
            // SAFETY: MediaPlayer copies the block. Its captures are safe to
            // access from either a system thread or the main thread.
            let token = unsafe { command.addTargetWithHandler(&callback) };
            RemoteCommand { command, token }
        };
        // SAFETY: Every command is owned by the live main-thread command center.
        let (play, pause, toggle, seek, previous, next) = unsafe {
            (
                install(center.playCommand(), RemoteAction::Play),
                install(center.pauseCommand(), RemoteAction::Pause),
                install(center.togglePlayPauseCommand(), RemoteAction::Toggle),
                install(
                    center.changePlaybackPositionCommand().into_super(),
                    RemoteAction::Seek(0.0),
                ),
                install(center.previousTrackCommand(), RemoteAction::Previous),
                install(center.nextTrackCommand(), RemoteAction::Next),
            )
        };
        for command in [&play, &pause, &toggle] {
            command.enable(true);
        }
        Self {
            info,
            _main_thread: main_thread,
            seek,
            previous,
            next,
            _transport: [play, pause, toggle],
            events,
            availability: None,
            published: None,
        }
    }

    pub fn actions(&self) -> impl Iterator<Item = RemoteAction> + '_ {
        self.events.try_iter()
    }

    pub fn publish(
        &mut self,
        title: &str,
        elapsed: f64,
        duration: f64,
        rate: f64,
        ended: bool,
        (previous, next): (bool, bool),
    ) {
        let available = (duration > 0.0, previous, next);
        if self.availability != Some(available) {
            self.seek.enable(available.0);
            self.previous.enable(available.1);
            self.next.enable(available.2);
            self.availability = Some(available);
        }
        let playback_state = if ended {
            MPNowPlayingPlaybackState::Stopped
        } else if rate == 0.0 {
            MPNowPlayingPlaybackState::Paused
        } else {
            MPNowPlayingPlaybackState::Playing
        };
        let bucket = (elapsed * if rate == 0.0 { 1000.0 } else { 1.0 }).floor() as i64;
        let published = (bucket, duration, rate, playback_state);
        if self.published == Some(published) {
            return;
        }
        self.published = Some(published);
        let title = NSString::from_str(title);
        let elapsed = NSNumber::numberWithDouble(elapsed);
        let duration = NSNumber::numberWithDouble(duration);
        let rate = NSNumber::numberWithDouble(rate);
        let video = NSNumber::numberWithUnsignedInteger(MPNowPlayingInfoMediaType::Video.0);
        // SAFETY: The framework keys are static NSStrings. The dictionary
        // holds retained Objective-C values and MediaPlayer copies it.
        unsafe {
            let metadata = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    MPMediaItemPropertyTitle,
                    MPMediaItemPropertyPlaybackDuration,
                    MPNowPlayingInfoPropertyElapsedPlaybackTime,
                    MPNowPlayingInfoPropertyPlaybackRate,
                    MPNowPlayingInfoPropertyMediaType,
                ],
                &[
                    title.as_ref(),
                    duration.as_ref(),
                    elapsed.as_ref(),
                    rate.as_ref(),
                    video.as_ref(),
                ],
            );
            self.info.setNowPlayingInfo(Some(&metadata));
            self.info.setPlaybackState(playback_state);
        }
    }
}

impl Drop for NowPlaying {
    fn drop(&mut self) {
        // SAFETY: The info center is still live on the main thread.
        unsafe {
            self.info
                .setPlaybackState(MPNowPlayingPlaybackState::Stopped);
            self.info.setNowPlayingInfo(None);
        }
    }
}
