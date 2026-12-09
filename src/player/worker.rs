#[cfg(target_os = "macos")]
use std::thread;
use std::{
    ffi::CString,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use crossbeam_channel::{Receiver, select};
use eframe::egui;

#[cfg(target_os = "macos")]
use super::recognition;
use super::{
    Client, Control, Playback, PlayerTool, PreviewMailbox, TrackKind,
    ffi::{EndReason, Event, Events, Format, Value},
    options,
    precise::{PrecisePlayback, Target},
    stepped_speed,
};

#[cfg(target_os = "macos")]
fn recognize_frame(
    core: &Client,
    id: u64,
    state: &Arc<Mutex<Playback>>,
    gui: &egui::Context,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("frame.png");
    core.tool(PlayerTool::Screenshot(path.clone(), false))?;
    {
        let mut current = state.lock().unwrap();
        if current.load_id != id {
            return Ok(());
        }
        current.recognizing = true;
        current.recognized_text = None;
    }
    let state = state.clone();
    let gui = gui.clone();
    thread::spawn(move || {
        let result = recognition::text(&path);
        drop(dir);
        let mut current = state.lock().unwrap();
        if current.load_id == id {
            current.recognizing = false;
            match result {
                Ok(text) => current.recognized_text = Some(text.into()),
                Err(error) => current.tool_notice = Some((error.to_string(), true)),
            }
            drop(current);
            gui.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
    Ok(())
}

fn apply_tool(
    core: &Client,
    id: u64,
    tool: PlayerTool,
    state: &Arc<Mutex<Playback>>,
    gui: &egui::Context,
) {
    #[cfg(target_os = "macos")]
    if matches!(tool, PlayerTool::ReadText) {
        let busy = state.lock().unwrap().recognizing;
        if !busy && let Err(error) = recognize_frame(core, id, state, gui) {
            state.lock().unwrap().tool_notice = Some((error.to_string(), true));
        }
        gui.request_repaint_of(egui::ViewportId::ROOT);
        return;
    }
    let refresh = matches!(tool, PlayerTool::ExternalTrack(..));
    let script = if let PlayerTool::LoadScript(path) = &tool {
        Some(path.clone())
    } else {
        None
    };
    let result = core.tool(tool);
    let tracks = (result.is_ok() && refresh).then(|| core.tracks());
    let mut current = state.lock().unwrap();
    if result.is_ok()
        && let Some(path) = script
        && !current.scripts.contains(&path)
    {
        let mut scripts = current.scripts.to_vec();
        scripts.push(path);
        current.scripts = scripts.into();
    }
    if current.load_id == id {
        if let Some(tracks) = tracks {
            current.tracks = tracks;
        }
        match result {
            Ok(Some(message)) => current.tool_notice = Some((message, false)),
            Err(error) => current.tool_notice = Some((error.to_string(), true)),
            Ok(None) => {}
        }
        drop(current);
        gui.request_repaint_of(egui::ViewportId::ROOT);
    }
}

pub(super) fn control_loop(
    core: Client,
    commands: Receiver<Control>,
    preview: PreviewMailbox,
    state: Arc<Mutex<Playback>>,
    gui: egui::Context,
) {
    let mut reader = match core.events() {
        Ok(reader) => reader,
        Err(error) => {
            state.lock().unwrap().error = Some(error.to_string());
            gui.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
    };
    let events = reader.notifications();

    for (tag, (_, name, format)) in OBSERVATIONS.iter().enumerate() {
        reader.observe(tag as u64, name, *format);
    }
    let mut worker = Worker {
        core: &core,
        state: &state,
        preview: &preview,
        gui: &gui,
        expected: None,
        started: None,
        restarted: false,
        precise: None,
    };
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    let mut display_sleep = mytube_native::DisplaySleep::default();
    loop {
        select! {
            recv(commands) -> command => match command {
                Ok(Control::Exit) | Err(_) => break,
                Ok(command) => worker.command(command),
            },
            recv(events) -> _ => worker.drain_events(&mut reader),
        }
        worker.flush_precise_seek();
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let playing_video = {
                let playback = state.lock().unwrap();
                playback.ready
                    && playback.frame_ready
                    && playback.video_track.is_some()
                    && !playback.paused
                    && !playback.ended
                    && playback.error.is_none()
            };
            display_sleep.set_inhibited(playing_video);
        }
    }
}

struct Worker<'a> {
    core: &'a Client,
    state: &'a Arc<Mutex<Playback>>,
    preview: &'a PreviewMailbox,
    gui: &'a egui::Context,
    expected: Option<(i64, u64)>,
    started: Option<i64>,
    restarted: bool,
    precise: Option<PrecisePlayback>,
}

impl Worker<'_> {
    fn command(&mut self, command: Control) {
        let Self {
            core, state, gui, ..
        } = *self;
        let (load_id, ready, ended, precise_seeking) = {
            let playback = self.state.lock().unwrap();
            (
                playback.load_id,
                playback.ready,
                playback.ended,
                playback.precise_seeking,
            )
        };
        if self
            .precise
            .as_ref()
            .is_some_and(|seek| seek.id.load != load_id)
        {
            self.precise = None;
        }
        let result = match command {
            Control::Inspect(id, custom) => {
                if id == load_id && ready {
                    let rows: Vec<_> = options::INSPECT_PROPERTIES
                        .iter()
                        .copied()
                        .chain(custom.iter().map(String::as_str))
                        .map(|k| (k.to_owned(), core.property(k).unwrap_or_else(|| "—".into())))
                        .collect();
                    let mut current = state.lock().unwrap();
                    if current.load_id == id {
                        current.inspection = rows.into();
                    }
                    drop(current);
                    gui.request_repaint_of(egui::ViewportId::ROOT);
                }
                Ok(())
            }
            Control::Equalizer(gains) => {
                if let Err(error) = core.equalizer(gains) {
                    self.tool_error("Equalizer", error);
                }
                Ok(())
            }
            Control::Configure(key, value) => {
                let apply = || -> Result<()> {
                    core.command_sync(&[c"set", &CString::new(key)?, &CString::new(value)?])
                };
                if let Err(error) = apply() {
                    self.tool_error(key, error);
                }
                Ok(())
            }
            Control::Tool(id, tool) => {
                if id == load_id && ready && !precise_seeking {
                    apply_tool(core, id, tool, state, gui);
                }
                Ok(())
            }
            Control::Load(load) if load.id == load_id => {
                self.expected = None;
                self.precise = None;
                core.load(load)
                    .map(|entry| self.expected = Some((entry, load_id)))
            }
            Control::Load(_) => Ok(()),
            Control::BeginPrecise(id, at)
                if id.load == load_id && ready && self.precise.is_none() =>
            {
                let mut current = state.lock().unwrap();
                if current.load_id != id.load {
                    return;
                }
                current.precise_seeking = true;
                self.precise = Some(PrecisePlayback::new(id, &current, at));
                drop(current);
                set_paused(core, true)
            }
            Control::PreviewPrecise(id) => {
                let pending = self
                    .preview
                    .lock()
                    .unwrap()
                    .take_if(|(queued, _)| *queued == id);
                if let Some((seek, (_, at))) = self
                    .precise
                    .as_mut()
                    .filter(|seek| seek.id == id)
                    .zip(pending)
                {
                    seek.preview(at);
                }
                Ok(())
            }
            Control::FinishPrecise(id, commit) => {
                if let Some(seek) = self.precise.as_mut().filter(|seek| seek.id == id) {
                    seek.finish(commit);
                }
                Ok(())
            }
            Control::Stop => {
                self.precise = None;
                run_control(core, command, ended)
            }
            Control::Toggle
            | Control::SetPaused(_)
            | Control::Seek(_)
            | Control::SeekKeyframe(_)
            | Control::Frame(_)
                if self.precise.is_some() =>
            {
                Ok(())
            }
            command => run_control(core, command, ended),
        };
        if let Err(error) = result {
            playback_error(state, load_id, error);
            gui.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn tool_error(&self, name: &str, error: anyhow::Error) {
        self.state.lock().unwrap().tool_notice = Some((format!("{name}: {error}"), true));
        self.gui.request_repaint_of(egui::ViewportId::ROOT);
    }

    fn drain_events(&mut self, reader: &mut Events<'_>) {
        let Self {
            core, state, gui, ..
        } = *self;
        let mut changed = false;
        loop {
            let event = reader.next(0.0);
            match event {
                Event::None => break,
                Event::StartFile(entry) => {
                    self.started = Some(entry);
                    self.restarted = false;
                    continue;
                }
                _ => {}
            }
            let file = self.expected.filter(|(entry, _)| match event {
                Event::EndFile { entry: ended, .. } => ended == *entry,
                _ => self.started == Some(*entry),
            });
            // Reading a media property may need the core thread; never hold the UI state lock.
            let metadata = (file.is_some() && matches!(event, Event::FileLoaded))
                .then(|| (core.tracks(), core.chapters()));
            let position = (file.is_some() && matches!(event, Event::PlaybackRestart))
                .then(|| {
                    core.property("time-pos")
                        .and_then(|at| at.parse::<f64>().ok())
                })
                .flatten()
                .filter(|at| at.is_finite());
            let mut current = state.lock().unwrap();
            let matches_file = file.is_some_and(|(_, id)| id == current.load_id);
            let seek = self
                .precise
                .as_mut()
                .filter(|seek| seek.id.load == current.load_id);
            let previewing = seek.is_some();
            let mut finish = None;
            if matches_file {
                if let Some((tracks, chapters)) = metadata {
                    current.tracks = tracks;
                    current.chapters = chapters;
                }
                if matches!(event, Event::Seek) {
                    if !previewing && self.restarted {
                        current.seeks = current.seeks.wrapping_add(1);
                    }
                    self.restarted = false;
                    if let Some(seek) = seek {
                        seek.seeking();
                    }
                } else if matches!(event, Event::PlaybackRestart) {
                    self.restarted = true;
                    if !current.frame_ready {
                        current.frame_ready = true;
                        changed = true;
                    }
                    finish = seek.and_then(PrecisePlayback::restarted);
                    if (!previewing || matches!(finish, Some(Target::Finish { .. })))
                        && let Some(at) = position
                    {
                        current.position = at;
                        current.confirmed_position = Some(at);
                    }
                }
            }
            changed |= position.is_some() && matches_file;
            changed |= update_state(
                core,
                &mut current,
                event,
                matches_file,
                self.restarted,
                previewing,
            );
            if let Some(Target::Finish { paused, commit, .. }) = finish {
                let load = current.load_id;
                current.precise_seeking = false;
                current.paused = paused;
                if commit {
                    current.ended = false;
                }
                self.precise = None;
                drop(current);
                if let Err(error) = set_paused(core, paused) {
                    playback_error(state, load, error);
                }
                changed = true;
            }
        }
        if changed {
            gui.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn flush_precise_seek(&mut self) {
        let load_id = self.state.lock().unwrap().load_id;
        if let Some(seek) = &mut self.precise
            && load_id == seek.id.load
            && let Some(target) = seek.next_seek()
            && let Err(error) = seek_exact(self.core, target.position(), true)
        {
            playback_error(self.state, seek.id.load, error);
            self.precise = None;
            self.gui.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

fn playback_error(state: &Mutex<Playback>, load: u64, error: anyhow::Error) {
    let mut current = state.lock().unwrap();
    if current.load_id == load {
        current.precise_seeking = false;
        current.error = Some(format!("{error:#}"));
    }
}

fn set_paused(core: &Client, paused: bool) -> Result<()> {
    core.command_sync(&[c"set", c"pause", if paused { c"yes" } else { c"no" }])
}

fn seek_exact(core: &Client, position: f64, sync: bool) -> Result<()> {
    let position = CString::new(format!("{:.3}", position.max(0.0)))?;
    let args = [c"seek", position.as_c_str(), c"absolute+exact"];
    if sync {
        core.command_sync(&args)
    } else {
        core.command(&args, 0)
    }
}

pub(super) fn run_control(core: &Client, command: Control, ended: bool) -> Result<()> {
    let restart = || {
        core.command(&[c"seek", c"0", c"absolute"], 0)?;
        core.command(&[c"set", c"pause", c"no"], 0)
    };
    match command {
        Control::Toggle if ended => restart(),
        Control::Toggle => core.command(&[c"cycle", c"pause"], 0),
        Control::SetPaused(false) if ended => restart(),
        Control::SetPaused(paused) => {
            core.command(&[c"set", c"pause", if paused { c"yes" } else { c"no" }], 0)
        }
        Control::Seek(position) => seek_exact(core, position, false),
        Control::SeekKeyframe(position) => {
            let position = CString::new(format!("{:.3}", position.max(0.0)))?;
            core.command(&[c"seek", position.as_c_str(), c"absolute+keyframes"], 0)
        }
        Control::Volume(volume) => {
            let volume = CString::new(format!("{:.0}", volume.clamp(0.0, 100.0)))?;
            core.command(&[c"set", c"volume", &volume], 0)
        }
        Control::AdjustVolume(amount) => {
            let amount = CString::new(amount.to_string())?;
            core.command(&[c"add", c"volume", &amount], 0)
        }
        Control::Mute => core.command(&[c"cycle", c"mute"], 0),
        Control::Speed(speed) => {
            let speed = CString::new(format!("{:.2}", stepped_speed(speed)))?;
            core.command(&[c"set", c"speed", &speed], 0)
        }
        Control::Captions(visible) => core.command(
            &[
                c"set",
                c"sub-visibility",
                if visible { c"yes" } else { c"no" },
            ],
            0,
        ),
        Control::SubtitlePosition(position) => {
            let position = CString::new(position.to_string())?;
            core.command(&[c"set", c"sub-pos", &position], 0)
        }
        Control::Track(kind, id) => {
            let value = CString::new(id.map_or_else(|| "no".into(), |id| id.to_string()))?;
            let property = match kind {
                TrackKind::Audio => c"aid",
                TrackKind::Video => c"vid",
                TrackKind::Subtitle => c"sid",
            };
            core.command(&[c"set", property, &value], 0)?;
            if kind == TrackKind::Subtitle && id.is_some() {
                core.command(&[c"set", c"sub-visibility", c"yes"], 0)?;
            }
            Ok(())
        }
        Control::Repeat(enabled) => core.command(
            &[c"set", c"loop-file", if enabled { c"inf" } else { c"no" }],
            0,
        ),
        Control::Frame(forward) => core.command(
            &[if forward {
                c"frame-step"
            } else {
                c"frame-back-step"
            }],
            0,
        ),
        Control::Stop => core.command_sync(&[c"stop"]),
        Control::Load(_)
        | Control::Tool(..)
        | Control::Inspect(..)
        | Control::Equalizer(_)
        | Control::Configure(..)
        | Control::BeginPrecise(..)
        | Control::PreviewPrecise(_)
        | Control::FinishPrecise(..)
        | Control::Exit => Ok(()),
    }
}

#[derive(Clone, Copy)]
enum Property {
    Position,
    Duration,
    Paused,
    Volume,
    Muted,
    Ended,
    Speed,
    Captions,
    Audio,
    Subtitle,
    Aspect,
    Rotate,
    Video,
    SecondarySubtitle,
    ExtractorError,
}

const OBSERVATIONS: &[(Property, &std::ffi::CStr, Format)] = &[
    (Property::Position, c"time-pos", Format::Double),
    (Property::Duration, c"duration", Format::Double),
    (Property::Paused, c"pause", Format::Flag),
    (Property::Volume, c"volume", Format::Double),
    (Property::Muted, c"mute", Format::Flag),
    (Property::Ended, c"eof-reached", Format::Flag),
    (Property::Speed, c"speed", Format::Double),
    (Property::Captions, c"sub-visibility", Format::Flag),
    (Property::Audio, c"aid", Format::String),
    (Property::Subtitle, c"sid", Format::String),
    (Property::Aspect, c"video-out-params/aspect", Format::Double),
    (Property::Rotate, c"video-out-params/rotate", Format::Double),
    (Property::Video, c"vid", Format::String),
    (
        Property::ExtractorError,
        c"user-data/mpv/ytdl/json-subprocess-result/stderr",
        Format::String,
    ),
    (
        Property::SecondarySubtitle,
        c"secondary-sid",
        Format::String,
    ),
];

fn update_state(
    core: &Client,
    state: &mut Playback,
    event: Event,
    matches_file: bool,
    restarted: bool,
    previewing: bool,
) -> bool {
    match event {
        Event::FileLoaded if matches_file => state.ready = true,
        Event::EndFile { reason, .. } if matches_file => match reason {
            EndReason::Eof if !previewing => state.ended = true,
            EndReason::Error(code) => {
                state.error = Some(format!("Playback stopped: {}", core.error(code)));
            }
            _ => {}
        },
        Event::Shutdown => state.error = Some("The playback engine stopped.".into()),
        Event::Property { tag, value } => {
            let Some((property, _, _)) =
                usize::try_from(tag).ok().and_then(|i| OBSERVATIONS.get(i))
            else {
                return false;
            };
            use Property::*;
            if !matches_file && !matches!(property, Volume | Muted | Speed | Captions) {
                return false;
            }
            match (property, value) {
                (property, Value::Double(value)) if value.is_finite() => match property {
                    Position if !previewing => {
                        state.position = value;
                        if restarted && state.ready {
                            state.confirmed_position = Some(value);
                        }
                    }
                    Duration => state.duration = value.max(0.0),
                    Volume => state.volume = value,
                    Speed => state.speed = value,
                    Aspect => state.video_aspect = (value > 0.0).then_some(value as f32),
                    Rotate => state.video_rotated = value.rem_euclid(180.0) == 90.0,
                    _ => return false,
                },
                (Paused, Value::Flag(value)) => state.paused = value,
                (Muted, Value::Flag(value)) => state.muted = value,
                (Ended, Value::Flag(value)) if !previewing => state.ended = value,
                (Captions, Value::Flag(value)) => state.captions = value,
                (ExtractorError, Value::String(Some(error)))
                    if error.to_ascii_lowercase().contains("sign in") =>
                {
                    state.youtube_sign_in = true;
                }
                (property, Value::String(value)) => {
                    let id = value.and_then(|name| name.parse().ok());
                    match property {
                        Audio => state.audio = id,
                        Subtitle => state.subtitle = id,
                        Video => state.video_track = id,
                        SecondarySubtitle => state.secondary_subtitle = id,
                        _ => return false,
                    }
                }
                _ => return false,
            }
        }
        _ => return false,
    }
    true
}
