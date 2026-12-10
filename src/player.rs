pub mod options;
mod precise;
#[cfg(target_os = "macos")]
mod recognition;
mod render;
pub mod subtitles;
pub(crate) mod thumbnail;
mod worker;

use std::{
    ffi::CString,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

use anyhow::{Context as _, Result, ensure};
use crossbeam_channel::{Sender, unbounded};
use eframe::egui;

use crate::{files, model::Video};

use mytube_native::mpv as ffi;
pub use mytube_native::{GlProc, Glass, VideoMask};
pub use precise::{PreciseFinish, PreciseId};
use render::VideoSurface;
use worker::control_loop;

#[derive(Clone)]
struct Client(Arc<ffi::Client>);

impl Client {
    fn open() -> Result<Self> {
        let Some(extractor) = crate::media::locate("yt-dlp") else {
            return Ok(Self(Arc::new(ffi::Client::open(&[])?)));
        };
        // Exclude ordinary URLs from the hook. Only explicit ytdl:// loads use it.
        let path = extractor.to_string_lossy();
        let script = CString::new(format!(
            "ytdl_hook-exclude=.,ytdl_hook-ytdl_path=%{}%{path}",
            path.len()
        ))?;
        let mut options = vec![(c"ytdl", c"yes"), (c"script-opts", script.as_c_str())];
        let runtime = crate::media::locate("qjs")
            .map(|p| ("quickjs", p))
            .or_else(|| crate::media::locate("deno").map(|p| ("deno", p)));
        let raw;
        if let Some((name, path)) = runtime {
            let value = format!("{name}:{}", path.display());
            raw = CString::new(format!("js-runtimes=%{}%{value}", value.len()))?;
            options.push((c"ytdl-raw-options", raw.as_c_str()));
        }
        Ok(Self(Arc::new(ffi::Client::open(&options)?)))
    }
}

impl std::ops::Deref for Client {
    type Target = ffi::Client;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub const MIN_SPEED: f64 = 0.25;
pub const MAX_SPEED: f64 = 4.0;
pub const SPEED_STEP: f64 = 0.05;

pub fn stepped_speed(value: f64) -> f64 {
    (value.clamp(MIN_SPEED, MAX_SPEED) / SPEED_STEP).round() * SPEED_STEP
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: i64,
    pub kind: TrackKind,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Chapter {
    pub at: f64,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub position: f64,
    pub confirmed_position: Option<f64>,
    pub duration: f64,
    pub volume: f64,
    pub paused: bool,
    pub muted: bool,
    pub ended: bool,
    pub precise_seeking: bool,
    pub ready: bool,
    frame_ready: bool,
    pub error: Option<String>,
    pub youtube_sign_in: bool,
    tool_notice: Option<(String, bool)>,
    pub scripts: Arc<[PathBuf]>,
    pub inspection: Arc<[(String, String)]>,
    #[cfg(target_os = "macos")]
    pub recognized_text: Option<Arc<str>>,
    #[cfg(target_os = "macos")]
    pub recognizing: bool,
    pub speed: f64,
    pub captions: bool,
    pub audio: Option<i64>,
    pub subtitle: Option<i64>,
    pub secondary_subtitle: Option<i64>,
    pub video_track: Option<i64>,
    pub seeks: u64,
    pub tracks: Arc<[Track]>,
    pub chapters: Arc<[Chapter]>,
    video_aspect: Option<f32>,
    video_rotated: bool,
    load_id: u64,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            position: 0.0,
            confirmed_position: None,
            duration: 0.0,
            volume: 100.0,
            paused: false,
            muted: false,
            ended: false,
            precise_seeking: false,
            ready: false,
            frame_ready: false,
            error: None,
            youtube_sign_in: false,
            tool_notice: None,
            scripts: Arc::from([]),
            inspection: Arc::from([]),
            #[cfg(target_os = "macos")]
            recognized_text: None,
            #[cfg(target_os = "macos")]
            recognizing: false,
            speed: 1.0,
            captions: true,
            audio: None,
            subtitle: None,
            secondary_subtitle: None,
            video_track: None,
            seeks: 0,
            tracks: Arc::from([]),
            chapters: Arc::from([]),
            video_aspect: None,
            video_rotated: false,
            load_id: 0,
        }
    }
}

impl Playback {
    pub fn display_aspect(&self, video: &Video) -> f32 {
        if let Some(aspect) = self.video_aspect {
            return if self.video_rotated {
                1.0 / aspect
            } else {
                aspect
            };
        }
        match (video.media.width, video.media.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => width as f32 / height as f32,
            _ => 16.0 / 9.0,
        }
    }
}

pub enum Control {
    Load(Load),
    Toggle,
    SetPaused(bool),
    Seek(f64),
    SeekKeyframe(f64),
    BeginPrecise(PreciseId, f64),
    PreviewPrecise(PreciseId),
    FinishPrecise(PreciseId, PreciseFinish),
    Volume(f64),
    AdjustVolume(i32),
    Mute,
    Speed(f64),
    Captions(bool),
    Configure(&'static str, String),
    Equalizer([i8; 10]),
    Inspect(u64, Vec<String>),
    Tool(u64, PlayerTool),
    SubtitlePosition(u8),
    Track(TrackKind, Option<i64>),
    Repeat(bool),
    Frame(bool),
    Stop,
    Exit,
}

pub enum PlayerTool {
    Delogo(Option<[u32; 4]>),
    Chapter(bool),
    SecondarySubtitle(Option<i64>),
    #[cfg(target_os = "macos")]
    ReadText,
    LoopPoint,
    ClearLoop,
    Screenshot(PathBuf, bool),
    ExternalTrack(TrackKind, PathBuf),
    LoadScript(PathBuf),
    SubtitleStep(bool),
    Flip(bool),
    Crop(Option<(u32, u32)>),
    Filter(options::FilterPreset, bool),
}

impl Client {
    fn equalizer(&self, gains: [i8; 10]) -> Result<()> {
        let bands: Vec<_> = options::EQ_FREQUENCIES
            .into_iter()
            .zip(gains)
            .filter(|(_, gain)| *gain != 0)
            .map(|(frequency, gain)| {
                format!("equalizer=f={frequency}:t=o:w=1:g={}", gain.clamp(-12, 12))
            })
            .collect();
        if bands.is_empty() {
            if self
                .property("af")
                .unwrap_or_default()
                .contains("@mytube-eq")
            {
                self.command_sync(&[c"af", c"remove", c"@mytube-eq"])?;
            }
        } else {
            let filter = CString::new(format!("@mytube-eq:lavfi=[{}]", bands.join(",")))?;
            self.command_sync(&[c"af", c"add", &filter])?;
        }
        Ok(())
    }
    fn tool(&self, tool: PlayerTool) -> Result<Option<String>> {
        match tool {
            PlayerTool::Delogo(region) => {
                if let Some([x, y, w, h]) = region {
                    let width: u32 = self
                        .property("width")
                        .context("Video width unavailable")?
                        .parse()?;
                    let height: u32 = self
                        .property("height")
                        .context("Video height unavailable")?
                        .parse()?;
                    ensure!(
                        x > 0
                            && y > 0
                            && w > 0
                            && h > 0
                            && x.saturating_add(w) < width
                            && y.saturating_add(h) < height,
                        "Choose a rectangle inside the video, with a one-pixel margin"
                    );
                    let filter = CString::new(format!(
                        "@mytube-delogo:lavfi=[delogo=x={x}:y={y}:w={w}:h={h}]"
                    ))?;
                    self.command_sync(&[c"vf", c"add", &filter])?;
                } else if self
                    .property("vf")
                    .unwrap_or_default()
                    .contains("mytube-delogo")
                {
                    self.command_sync(&[c"vf", c"remove", c"@mytube-delogo"])?;
                }
            }
            PlayerTool::SecondarySubtitle(id) => self.command_sync(&[
                c"set",
                c"secondary-sid",
                &CString::new(id.map_or_else(|| "no".into(), |id| id.to_string()))?,
            ])?,
            PlayerTool::Chapter(next) => {
                self.command_sync(&[c"add", c"chapter", if next { c"1" } else { c"-1" }])?
            }
            #[cfg(target_os = "macos")]
            PlayerTool::ReadText => unreachable!("text recognition uses a background worker"),
            PlayerTool::LoopPoint => {
                self.command_sync(&[c"ab-loop"])?;
                let a = self.property("ab-loop-a").unwrap_or_default();
                let b = self.property("ab-loop-b").unwrap_or_default();
                return Ok(Some(if a == "no" {
                    "A–B loop cleared".into()
                } else if b == "no" {
                    format!("Loop starts at {a} s")
                } else {
                    format!("Loop from {a} to {b} s")
                }));
            }
            PlayerTool::ClearLoop => {
                self.command_sync(&[c"set", c"ab-loop-a", c"no"])?;
                self.command_sync(&[c"set", c"ab-loop-b", c"no"])?;
            }
            PlayerTool::Screenshot(path, subtitles) => {
                let file = CString::new(path.as_os_str().as_encoded_bytes())?;
                self.command_sync(&[
                    c"screenshot-to-file",
                    &file,
                    if subtitles { c"subtitles" } else { c"video" },
                ])?;
                return Ok(Some(format!("Saved screenshot to {}", path.display())));
            }
            PlayerTool::LoadScript(path) => {
                let file = CString::new(path.as_os_str().as_encoded_bytes())?;
                self.command_sync(&[c"load-script", &file])?;
                return Ok(Some(format!("Loaded {}", path.display())));
            }
            PlayerTool::ExternalTrack(kind, path) => {
                let path = CString::new(path.as_os_str().as_encoded_bytes())?;
                self.command_sync(&[
                    match kind {
                        TrackKind::Subtitle => c"sub-add",
                        TrackKind::Video => c"video-add",
                        TrackKind::Audio => c"audio-add",
                    },
                    &path,
                    c"select",
                ])?;
                if kind == TrackKind::Subtitle {
                    self.command_sync(&[c"set", c"sub-visibility", c"yes"])?;
                }
            }
            PlayerTool::SubtitleStep(next) => {
                self.command_sync(&[c"sub-seek", if next { c"1" } else { c"-1" }])?
            }
            PlayerTool::Filter(filter, apply) => {
                let chain = if filter.audio { c"af" } else { c"vf" };
                let label = format!("@mytube-user-{}", filter.id);
                if apply {
                    self.command_sync(&[
                        chain,
                        c"add",
                        &CString::new(format!("{label}:{}", filter.expression))?,
                    ])?;
                } else {
                    self.command_sync(&[chain, c"remove", &CString::new(label)?])?;
                }
                return Ok(Some(format!(
                    "{} {}",
                    if apply { "Applied" } else { "Removed" },
                    filter.name
                )));
            }
            PlayerTool::Crop(aspect) => {
                if let Some((w, h)) = aspect {
                    let source_width = self
                        .property("width")
                        .and_then(|s| s.parse::<u32>().ok())
                        .context("Video width unavailable")?;
                    let source_height = self
                        .property("height")
                        .and_then(|s| s.parse::<u32>().ok())
                        .context("Video height unavailable")?;
                    let width = source_width.min(source_height.saturating_mul(w) / h) & !1;
                    let height = source_height.min(source_width.saturating_mul(h) / w) & !1;
                    self.command_sync(&[
                        c"vf",
                        c"add",
                        &CString::new(format!("@mytube-crop:crop={width}:{height}"))?,
                    ])?;
                } else if self
                    .property("vf")
                    .unwrap_or_default()
                    .contains("@mytube-crop")
                {
                    self.command_sync(&[c"vf", c"remove", c"@mytube-crop"])?;
                }
            }
            PlayerTool::Flip(horizontal) => self.command_sync(&[
                c"vf",
                c"toggle",
                if horizontal {
                    c"@mytube-mirror:hflip"
                } else {
                    c"@mytube-flip:vflip"
                },
            ])?,
        }
        Ok(None)
    }
}
pub struct Load {
    video: Box<Video>,
    start: Option<f64>,
    paused: bool,
    id: u64,
}

impl Client {
    fn tracks(&self) -> Arc<[Track]> {
        let count = self
            .property("track-list/count")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        (0..count.min(128))
            .filter_map(|index| {
                let get = |field| self.property(&format!("track-list/{index}/{field}"));
                let kind = match get("type")?.as_str() {
                    "video" => TrackKind::Video,
                    "audio" => TrackKind::Audio,
                    "sub" => TrackKind::Subtitle,
                    _ => return None,
                };
                let id = get("id")?.parse().ok()?;
                let title = get("title")
                    .or_else(|| get("lang"))
                    .unwrap_or_else(|| format!("Track {id}"));
                Some(Track { id, kind, title })
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn chapters(&self) -> Arc<[Chapter]> {
        let count = self
            .property("chapter-list/count")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        (0..count.min(256))
            .filter_map(|index| {
                let at = self
                    .property(&format!("chapter-list/{index}/time"))?
                    .parse::<f64>()
                    .ok()?;
                if !at.is_finite() || at < 0.0 {
                    return None;
                }
                let title = self
                    .property(&format!("chapter-list/{index}/title"))
                    .unwrap_or_else(|| format!("Chapter {}", index + 1));
                Some(Chapter { at, title })
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn load(&self, load: Load) -> Result<i64> {
        let path = if let Some(link) = &load.video.stream {
            if link.is_youtube() {
                ensure!(
                    self.property("options/ytdl").as_deref() == Some("yes"),
                    "YouTube playback requires yt-dlp. Reinstall MyTube or install yt-dlp on your PATH."
                );
                CString::new(format!("ytdl://{}", link.as_str()))?
            } else {
                CString::new(link.as_str())?
            }
        } else {
            files::check_file(&load.video)?;
            if cfg!(windows) {
                CString::new(load.video.path.to_string_lossy().as_bytes())?
            } else {
                CString::new(load.video.path.as_os_str().as_encoded_bytes())?
            }
        };
        let options = if load.video.stream.is_some() {
            // HLS manifests refer to other network resources. Scope this to the stream.
            Some(c"access-references=yes".to_owned())
        } else if let Some(at) = load.start.filter(|at| at.is_finite() && *at > 0.0) {
            Some(CString::new(format!("start={at:.3}"))?)
        } else {
            None
        };
        if let Some(options) = options {
            // mpv 0.38 added a playlist index before the per-file options.
            if let Err(error) =
                self.command_sync(&[c"loadfile", &path, c"replace", c"-1", &options])
            {
                self.command_sync(&[c"loadfile", &path, c"replace", &options])
                    .map_err(|_| error)?;
            }
        } else {
            self.command_sync(&[c"loadfile", &path, c"replace"])?;
        }
        self.command_sync(&[c"set", c"pause", if load.paused { c"yes" } else { c"no" }])?;
        self.property("playlist/0/id")
            .and_then(|id| id.parse().ok())
            .context("Could not identify the loaded video")
    }
}

// One wake in the command queue is enough to deliver the latest position.
type PreviewMailbox = Arc<Mutex<Option<(PreciseId, f64)>>>;

pub struct Session {
    unavailable_options: Vec<&'static str>,
    commands: Sender<Control>,
    preview: PreviewMailbox,
    state: Arc<Mutex<Playback>>,
    surface: VideoSurface,
}

impl Session {
    pub fn open(ctx: &egui::Context, loader: GlProc) -> Result<Self> {
        let core = Client::open()?;
        let unavailable_options = options::OPTIONS
            .iter()
            .filter(|option| !core.supports_option(option.key))
            .map(|option| option.key)
            .collect();
        let (commands, incoming) = unbounded();
        let state = Arc::new(Mutex::new(Playback::default()));
        let surface = VideoSurface::new(
            core.clone(),
            loader,
            commands.clone(),
            state.clone(),
            ctx.clone(),
        );
        let worker_state = state.clone();
        let gui = ctx.clone();
        let preview = PreviewMailbox::default();
        let worker_preview = preview.clone();
        thread::Builder::new()
            .name("mytube-playback".into())
            .spawn(move || control_loop(core, incoming, worker_preview, worker_state, gui))
            .context("Could not start the playback worker")?;
        Ok(Self {
            unavailable_options,
            commands,
            preview,
            state,
            surface,
        })
    }

    pub fn load(&self, video: Video, start: Option<f64>, paused: bool) {
        let mut state = self.state.lock().unwrap();
        let id = state.load_id.wrapping_add(1);
        let (volume, muted, speed, captions) =
            (state.volume, state.muted, state.speed, state.captions);
        *state = Playback {
            scripts: state.scripts.clone(),
            duration: video.media.duration.unwrap_or_default(),
            volume,
            muted,
            speed,
            captions,
            load_id: id,
            ..Playback::default()
        };
        drop(state);
        self.preview.lock().unwrap().take();
        self.surface.load(Load {
            video: Box::new(video),
            start,
            paused,
            id,
        });
    }

    pub fn supports_option(&self, key: &str) -> bool {
        !self.unavailable_options.contains(&key)
    }

    pub fn send(&self, control: Control) {
        let _ = self.commands.send(control);
    }

    pub fn speed_menu_control(&self) -> (f64, Sender<Control>) {
        (self.state.lock().unwrap().speed, self.commands.clone())
    }

    pub fn inspect(&self, properties: &[String]) {
        self.send(Control::Inspect(
            self.state.lock().unwrap().load_id,
            properties.to_vec(),
        ));
    }
    pub fn load_id(&self) -> u64 {
        self.state.lock().unwrap().load_id
    }
    pub fn tool(&self, action: PlayerTool) {
        self.tool_for(self.load_id(), action);
    }
    pub fn tool_for(&self, id: u64, action: PlayerTool) {
        self.send(Control::Tool(id, action));
    }

    pub fn pick_script(&self) {
        let load = self.state.lock().unwrap().load_id;
        let sender = self.commands.clone();
        thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Load local mpv script")
                .add_filter("Lua script", &["lua"])
                .pick_file()
            {
                let _ = sender.send(Control::Tool(load, PlayerTool::LoadScript(path)));
            }
        });
    }

    pub fn pick_tool_file(&self, kind: Option<TrackKind>, subtitles: bool, format: &str) {
        let load = self.state.lock().unwrap().load_id;
        let sender = self.commands.clone();
        let extension = match format {
            "jpg" => "jpg",
            "webp" => "webp",
            "avif" => "avif",
            "jxl" => "jxl",
            _ => "png",
        };
        thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let tool = match kind {
                Some(kind) => dialog
                    .set_title(match kind {
                        TrackKind::Audio => "Load external audio",
                        TrackKind::Subtitle => "Load subtitles",
                        TrackKind::Video => "Load external video",
                    })
                    .pick_file()
                    .map(|path| PlayerTool::ExternalTrack(kind, path)),
                None => dialog
                    .set_title("Save screenshot")
                    .add_filter(extension.to_uppercase(), &[extension])
                    .set_file_name(format!("frame.{extension}"))
                    .save_file()
                    .map(|path| PlayerTool::Screenshot(path, subtitles)),
            };
            if let Some(tool) = tool {
                let _ = sender.send(Control::Tool(load, tool));
            }
        });
    }

    pub fn take_tool_notice(&self) -> Option<(String, bool)> {
        self.state.lock().unwrap().tool_notice.take()
    }

    pub fn preview_precise(&self, id: PreciseId, at: f64) {
        let mut preview = self.preview.lock().unwrap();
        let queued = preview.replace((id, at));
        if !queued.is_some_and(|(pending, _)| pending == id) {
            self.send(Control::PreviewPrecise(id));
        }
    }

    pub fn stop(&self) {
        self.surface.cancel_pending();
        let mut state = self.state.lock().unwrap();
        state.load_id = state.load_id.wrapping_add(1);
        state.frame_ready = false;
        drop(state);
        self.preview.lock().unwrap().take();
        self.send(Control::Stop);
    }

    pub fn state(&self) -> Playback {
        self.state.lock().unwrap().clone()
    }

    pub fn video_surface(
        &self,
        rect: egui::Rect,
        glass: Vec<Glass>,
        mask: VideoMask,
    ) -> egui::PaintCallback {
        self.surface.callback(rect, glass, self.load_id(), mask)
    }

    pub fn shutdown(&self, gl: Option<&mytube_native::CurrentGl<'_>>) {
        self.surface.shutdown(gl);
        self.send(Control::Exit);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // File dialogs and native media controls can outlive the session's
        // sender, so explicitly stop the worker even on early teardown.
        self.send(Control::Exit);
    }
}

#[cfg(test)]
mod tool_tests {
    use super::{
        ffi::{Event, Format, Value},
        worker::run_control,
        *,
    };
    use std::{
        fs,
        process::Command,
        time::{Duration, Instant},
    };

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires FFmpeg, libmpv and access to macOS power assertions"]
    fn native_video_playback_keeps_the_display_awake() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("movie.mp4");
        let encoded = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=10",
                "-t",
                "20",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .status()?;
        ensure!(encoded.success(), "could not generate fixture");
        let movie = Video {
            stream: None,
            id: 1,
            rev: 0,
            title: "Movie".into(),
            ext: "mp4".into(),
            stamp: crate::model::Stamp::read(&path)?,
            path,
            added: 0,
            created: None,
            media: Default::default(),
        };
        let core = Client::open()?;
        core.command_sync(&[c"set", c"vo", c"null"])?;
        let state = Arc::new(Mutex::new(Playback::default()));
        let (commands, incoming) = unbounded();
        let worker_state = state.clone();
        let worker = thread::spawn(move || {
            control_loop(
                core,
                incoming,
                Default::default(),
                worker_state,
                Default::default(),
            );
        });
        let asserted = || -> Result<bool> {
            let output = Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()?;
            ensure!(output.status.success(), "could not read power assertions");
            let owner = format!("pid {}(", std::process::id());
            Ok(std::str::from_utf8(&output.stdout)?.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with(&owner) && line.contains("PreventUserIdleDisplaySleep")
            }))
        };
        let wait_for = |expected: bool| -> Result<()> {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if asserted()? == expected {
                    return Ok(());
                }
                ensure!(
                    Instant::now() < deadline,
                    "expected display sleep assertion: {expected}"
                );
                thread::sleep(Duration::from_millis(40));
            }
        };
        let result = (|| {
            wait_for(false)?;
            commands.send(Control::Load(Load {
                video: Box::new(movie),
                start: None,
                paused: false,
                id: 0,
            }))?;
            wait_for(true)
                .with_context(|| format!("playback state: {:?}", state.lock().unwrap()))?;
            commands.send(Control::SetPaused(true))?;
            wait_for(false)?;
            commands.send(Control::SetPaused(false))?;
            wait_for(true)?;
            commands.send(Control::Seek(19.8))?;
            wait_for(false)?;
            commands.send(Control::SetPaused(false))?;
            wait_for(true)
        })();
        commands.send(Control::Exit)?;
        worker.join().unwrap();
        result?;
        wait_for(false)
    }

    #[test]
    #[ignore = "requires libmpv and a yt-dlp fixture that reports a sign-in requirement"]
    fn youtube_sign_in_reaches_player_state() -> Result<()> {
        let link = crate::model::StreamLink::parse("https://www.youtube.com/watch?v=sPGzM3ktJVE")?;
        #[cfg(target_os = "macos")]
        assert_eq!(
            link.youtube_embed_url().as_deref(),
            Some("https://www.youtube.com/embed/sPGzM3ktJVE")
        );
        let core = Client::open()?;
        let state = Arc::new(Mutex::new(Playback::default()));
        let (commands, incoming) = unbounded();
        let worker_state = state.clone();
        let handle = thread::spawn(move || {
            control_loop(
                core,
                incoming,
                Default::default(),
                worker_state,
                Default::default(),
            )
        });
        commands.send(Control::Load(Load {
            video: Box::new(Video::from_stream(link)),
            start: None,
            paused: false,
            id: 0,
        }))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let recognized = loop {
            let playback = state.lock().unwrap().clone();
            if playback.error.is_some() && playback.youtube_sign_in {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(20));
        };
        commands.send(Control::Exit)?;
        handle.join().unwrap();
        ensure!(recognized, "player did not surface the sign-in requirement");
        Ok(())
    }

    #[test]
    #[ignore = "requires libmpv and a video stream at MYTUBE_TEST_STREAM_URL"]
    fn native_network_stream_decodes_video() -> Result<()> {
        let link = crate::model::StreamLink::parse(&std::env::var("MYTUBE_TEST_STREAM_URL")?)?;
        let core = Client::open()?;
        core.command_sync(&[c"set", c"vo", c"null"])?;
        core.command_sync(&[c"set", c"ao", c"null"])?;
        let mut events = core.events()?;
        let entry = core.load(Load {
            video: Box::new(Video::from_stream(link)),
            start: None,
            paused: false,
            id: 1,
        })?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match events.next(0.1) {
                Event::PlaybackRestart => {
                    ensure!(
                        core.property("video-params/w").is_some(),
                        "stream has no decoded video"
                    );
                    if std::env::var_os("MYTUBE_TEST_EXPECT_AUDIO").is_some() {
                        ensure!(
                            core.property("audio-params/samplerate").is_some(),
                            "stream has no decoded audio"
                        );
                    }
                    return Ok(());
                }
                Event::EndFile {
                    entry: ended,
                    reason: ffi::EndReason::Error(code),
                } if ended == entry => {
                    anyhow::bail!("stream playback failed: {}", core.error(code))
                }
                _ => {}
            }
        }
        anyhow::bail!("stream did not begin playing")
    }

    #[test]
    #[ignore = "requires the installed FFmpeg and libmpv runtime"]
    fn native_tools_apply_to_decoded_video() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let clip = dir.path().join("tools.mkv");
        let encoded = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-t",
                "2",
                "-c:v",
                "mpeg4",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&clip)
            .status()?;
        ensure!(encoded.success(), "could not generate fixture");
        let core = Client::open()?;
        core.command_sync(&[c"set", c"vo", c"null"])?;
        core.command_sync(&[c"set", c"ao", c"null"])?;
        let mut events = core.events()?;
        assert!(core.events().is_err());
        let wake = events.notifications();
        events.observe(1, c"pause", Format::Flag);
        core.command_sync(&[c"set", c"pause", c"yes"])?;
        core.command_sync(&[
            c"loadfile",
            &CString::new(clip.as_os_str().as_encoded_bytes())?,
        ])?;
        wake.recv_timeout(Duration::from_secs(5))
            .context("libmpv did not notify its event reader")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut entry = None;
        let mut restarted = false;
        let mut paused = false;
        while !(entry.is_some() && restarted && paused) {
            ensure!(Instant::now() < deadline, "fixture did not start");
            match events.next(0.05) {
                Event::StartFile(id) => entry = Some(id),
                Event::PlaybackRestart => restarted = true,
                Event::Property {
                    tag: 1,
                    value: Value::Flag(true),
                } => paused = true,
                _ => {}
            }
        }
        assert_eq!(
            entry,
            core.property("playlist/0/id")
                .and_then(|id| id.parse().ok())
        );
        drop(events);
        wake.try_iter().for_each(drop);
        assert_eq!(
            wake.try_recv(),
            Err(crossbeam_channel::TryRecvError::Disconnected)
        );
        let mut events = core.events()?;
        for option in options::OPTIONS {
            assert!(
                option.accepts(option.default),
                "invalid default for {}",
                option.key
            );
            // Debian 12's libmpv predates these two subtitle properties.
            if !core.supports_option(option.key) {
                ensure!(
                    matches!(option.key, "sub-border-style" | "secondary-sub-delay"),
                    "missing required playback option {}",
                    option.key
                );
                continue;
            }
            core.command_sync(&[
                c"set",
                &CString::new(option.key)?,
                &CString::new(option.default)?,
            ])
            .with_context(|| format!("applying the default for {}", option.key))?;
        }
        let filter = |key: &str| core.property(key).unwrap_or_default();
        // Held arrows preview a keyframe; releasing the key must decode the requested frame
        // even when playback is paused and the target lies between keyframes.
        for command in [Control::SeekKeyframe(0.8), Control::Seek(0.8)] {
            run_control(&core, command, false)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut seeking = false;
            loop {
                ensure!(Instant::now() < deadline, "keyboard seek did not finish");
                match events.next(0.05) {
                    Event::Seek => seeking = true,
                    Event::PlaybackRestart if seeking => break,
                    _ => {}
                }
            }
        }
        assert!((filter("time-pos").parse::<f64>()? - 0.8).abs() < 0.101);
        assert_eq!(filter("pause"), "yes");
        for speed in [1.75, 0.25, 1.45, 2.0, 3.65, 4.0, 1.0] {
            run_control(&core, Control::Speed(speed), false)?;
            let deadline = Instant::now() + Duration::from_secs(2);
            while filter("speed").parse::<f64>().ok() != Some(speed) {
                ensure!(
                    Instant::now() < deadline,
                    "playback speed did not reach {speed}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        core.equalizer([3; 10])?;
        assert!(filter("af").contains("mytube-eq"));
        core.equalizer([0; 10])?;
        assert!(!filter("af").contains("mytube-eq"));
        core.tool(PlayerTool::Flip(true))?;
        assert!(filter("vf").contains("mytube-mirror"));
        core.tool(PlayerTool::Flip(true))?;
        assert!(!filter("vf").contains("mytube-mirror"));
        core.tool(PlayerTool::Crop(Some((1, 1))))?;
        assert!(filter("vf").contains("mytube-crop"));
        core.tool(PlayerTool::Crop(None))?;
        core.tool(PlayerTool::Delogo(Some([5, 5, 10, 10])))?;
        assert!(filter("vf").contains("mytube-delogo"));
        core.tool(PlayerTool::Delogo(None))?;
        assert!(!filter("vf").contains("mytube-delogo"));
        assert!(!filter("vf").contains("mytube-crop"));
        let script = dir.path().join("layout_test.lua");
        fs::write(&script, r#"mp.set_property_number("volume", 42)"#)?;
        core.tool(PlayerTool::LoadScript(script))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while core.property("volume").and_then(|v| v.parse::<f64>().ok()) != Some(42.0) {
            ensure!(
                Instant::now() < deadline,
                "The local mpv script did not run"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let captions = dir.path().join("captions.srt");
        fs::write(&captions, "1\n00:00:00,000 --> 00:00:02,000\nSubtitle\n")?;
        core.tool(PlayerTool::ExternalTrack(TrackKind::Subtitle, captions))?;
        assert!(core.tracks().iter().any(|t| t.kind == TrackKind::Subtitle));
        let image = dir.path().join("shot.png");
        core.tool(PlayerTool::Screenshot(image.clone(), false))?;
        assert!(fs::read(image)?.starts_with(b"\x89PNG\r\n\x1a\n"));
        core.command_sync(&[c"stop"])?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ensure!(Instant::now() < deadline, "fixture did not stop");
            if let Event::EndFile { entry: ended, .. } = events.next(0.05) {
                assert_eq!(Some(ended), entry);
                break;
            }
        }
        Ok(())
    }
}
