use std::{
    collections::HashMap,
    sync::mpsc::{Sender, TryRecvError, channel},
    thread,
    time::Duration,
};

use zbus::{
    blocking::{Connection, connection::Builder},
    zvariant::{OwnedObjectPath, Value},
};

const APP: &str = "MyTube";
const REASON: &str = "Playing a video";
const IDLE: u32 = 8;
const SCREEN_SAVER: &str = "org.freedesktop.ScreenSaver";
const SCREEN_SAVER_PATH: &str = "/org/freedesktop/ScreenSaver";
const GNOME_SESSION: &str = "org.gnome.SessionManager";
const GNOME_SESSION_PATH: &str = "/org/gnome/SessionManager";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

pub(super) struct Assertion {
    _release: Sender<()>,
}

impl Assertion {
    pub(super) fn new() -> Option<Self> {
        // Desktop services can be slow to activate. Keep their calls off the playback worker.
        let (release, released) = channel();
        thread::Builder::new()
            .name("mytube-display-sleep".into())
            .spawn(move || {
                if matches!(released.try_recv(), Err(TryRecvError::Disconnected)) {
                    return;
                }
                let Ok(connection) = Builder::session()
                    .and_then(|builder| builder.method_timeout(Duration::from_secs(2)).build())
                else {
                    return;
                };
                if let Some(inhibitor) = Inhibitor::acquire(&connection) {
                    let _ = released.recv();
                    inhibitor.release(&connection);
                }
            })
            .ok()?;
        Some(Self { _release: release })
    }
}

enum Inhibitor {
    ScreenSaver(u32),
    GnomeSession(u32),
    Portal(OwnedObjectPath),
}

impl Inhibitor {
    fn acquire(connection: &Connection) -> Option<Self> {
        if let Ok(cookie) = connection
            .call_method(
                Some(SCREEN_SAVER),
                SCREEN_SAVER_PATH,
                Some(SCREEN_SAVER),
                "Inhibit",
                &(APP, REASON),
            )
            .and_then(|reply| reply.body().deserialize())
        {
            return Some(Self::ScreenSaver(cookie));
        }
        if let Ok(cookie) = connection
            .call_method(
                Some(GNOME_SESSION),
                GNOME_SESSION_PATH,
                Some(GNOME_SESSION),
                "Inhibit",
                &(APP, 0u32, REASON, IDLE),
            )
            .and_then(|reply| reply.body().deserialize())
        {
            return Some(Self::GnomeSession(cookie));
        }
        let options = HashMap::from([("reason", Value::from(REASON))]);
        let request = connection
            .call_method(
                Some(PORTAL),
                PORTAL_PATH,
                Some("org.freedesktop.portal.Inhibit"),
                "Inhibit",
                &("", IDLE, options),
            )
            .and_then(|reply| reply.body().deserialize())
            .ok()?;
        Some(Self::Portal(request))
    }

    fn release(self, connection: &Connection) {
        let _ = match self {
            Self::ScreenSaver(cookie) => connection.call_method(
                Some(SCREEN_SAVER),
                SCREEN_SAVER_PATH,
                Some(SCREEN_SAVER),
                "UnInhibit",
                &(cookie,),
            ),
            Self::GnomeSession(cookie) => connection.call_method(
                Some(GNOME_SESSION),
                GNOME_SESSION_PATH,
                Some(GNOME_SESSION),
                "Uninhibit",
                &(cookie,),
            ),
            Self::Portal(request) => connection.call_method(
                Some(PORTAL),
                request.as_str(),
                Some("org.freedesktop.portal.Request"),
                "Close",
                &(),
            ),
        };
    }
}
