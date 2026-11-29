pub fn battery_percent() -> Option<u8> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: Win32 writes a SYSTEM_POWER_STATUS into the live local value.
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    (ok != 0 && status.BatteryFlag & 128 == 0 && status.BatteryLifePercent <= 100)
        .then_some(status.BatteryLifePercent)
}
