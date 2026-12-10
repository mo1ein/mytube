#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Assertion;
#[cfg(target_os = "macos")]
use macos::Assertion;
#[cfg(windows)]
use windows::Assertion;

#[derive(Default)]
pub struct DisplaySleep {
    inhibited: bool,
    assertion: Option<Assertion>,
}

impl DisplaySleep {
    pub fn set_inhibited(&mut self, inhibit: bool) {
        if self.inhibited == inhibit {
            return;
        }
        self.inhibited = inhibit;
        self.assertion = if inhibit { Assertion::new() } else { None };
    }
}

#[cfg(windows)]
pub fn battery_percent() -> Option<u8> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: Win32 writes a SYSTEM_POWER_STATUS into the live local value.
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    (ok != 0 && status.BatteryFlag & 128 == 0 && status.BatteryLifePercent <= 100)
        .then_some(status.BatteryLifePercent)
}
