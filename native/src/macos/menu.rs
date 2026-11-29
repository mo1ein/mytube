use std::cell::{Cell, RefCell};

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::NSMenuItem;
use objc2_foundation::{NSObject, NSRunLoop};

define_class!(
    #[unsafe(super = NSObject)]
    #[name = "MyTubeContextMenuTarget"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<usize>>]
    struct Selection;

    impl Selection {
        #[unsafe(method(chooseItem:))]
        fn choose(&self, sender: &NSMenuItem) {
            self.ivars().set(usize::try_from(sender.tag()).ok());
        }
    }
);

/// Keeps the native target alive throughout menu tracking.
pub struct MenuTarget {
    selection: Retained<Selection>,
    items: RefCell<Vec<Retained<NSMenuItem>>>,
}

impl MenuTarget {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let allocated = Selection::alloc(mtm).set_ivars(Cell::new(None));
        // SAFETY: NSObject initializes the main-thread receiver.
        let selection = unsafe { msg_send![super(allocated), init] };
        Self {
            selection,
            items: RefCell::new(Vec::new()),
        }
    }

    pub fn mtm(&self) -> MainThreadMarker {
        self.selection.mtm()
    }

    pub fn bind(&self, item: &NSMenuItem, index: usize) {
        self.items.borrow_mut().push(Retained::from(item));
        item.setTag(isize::try_from(index).expect("menu index fits in an AppKit tag"));
        // SAFETY: The selector is implemented by Selection and the target and
        // item stay alive until Drop clears the binding.
        unsafe {
            item.setAction(Some(sel!(chooseItem:)));
            item.setTarget(Some(self.selection.as_ref()));
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selection.ivars().get()
    }
}

impl Drop for MenuTarget {
    fn drop(&mut self) {
        for item in self.items.get_mut() {
            // SAFETY: Menu tracking has ended. Remove the weak target before
            // releasing the retained Selection.
            unsafe {
                item.setAction(None);
                item.setTarget(None);
            }
        }
    }
}

pub fn on_main_run_loop(_mtm: MainThreadMarker, callback: impl Fn() + 'static) {
    let block = block2::RcBlock::new(callback);
    // SAFETY: The main run loop copies this block and invokes it on the
    // main thread, where its retained AppKit objects can be accessed.
    unsafe { NSRunLoop::mainRunLoop().performBlock(&block) };
}
