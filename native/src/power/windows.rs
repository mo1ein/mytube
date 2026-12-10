use std::{marker::PhantomData, rc::Rc};

use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
};

// SetThreadExecutionState applies only to the thread that calls it.
pub(super) struct Assertion(PhantomData<Rc<()>>);

impl Assertion {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: These flags request a persistent display hold on the current thread.
        let result = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
        if result != 0 {
            Some(Self(PhantomData))
        } else {
            None
        }
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: The guard is thread-bound and clears its request on the owning thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}
