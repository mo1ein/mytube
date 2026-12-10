use objc2_core_foundation::CFString;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const CFString,
        level: u32,
        name: *const CFString,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

pub(super) struct Assertion(u32);

impl Assertion {
    pub(super) fn new() -> Option<Self> {
        const ASSERTION_LEVEL_ON: u32 = 255;
        let assertion_type = CFString::from_str("PreventUserIdleDisplaySleep");
        let name = CFString::from_str("MyTube video playback");
        let mut id = 0;
        // SAFETY: Both CFStrings and the writable assertion ID live through the call.
        let result = unsafe {
            IOPMAssertionCreateWithName(&*assertion_type, ASSERTION_LEVEL_ON, &*name, &mut id)
        };
        if result == 0 { Some(Self(id)) } else { None }
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: The ID came from a successful create and is owned by this guard.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}
