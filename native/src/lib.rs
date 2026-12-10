//! MyTube's native integration boundary.
//!
//! This crate owns the native handles and callbacks used for desktop playback
//! and platform controls. GPU operations use a borrowed, thread-bound context.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(not(target_os = "macos"))]
mod backdrop;
mod glass;
mod graphics;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mpv;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod power;
mod video;
mod video_mask;

#[cfg(not(target_os = "macos"))]
pub use backdrop::glass_backdrop;
#[cfg(not(target_os = "macos"))]
pub use glass::BackdropTone;
pub use glass::Glass;
pub use graphics::{CurrentGl, DesktopApp, GlProc, paint_callback, run_native};
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub use power::DisplaySleep;
#[cfg(windows)]
pub use power::battery_percent;
pub use video::{VideoFrame, VideoRenderer};
pub use video_mask::VideoMask;
