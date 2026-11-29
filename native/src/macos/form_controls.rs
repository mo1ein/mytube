use std::cell::{Cell, RefCell};

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, Sel},
    sel,
};
use objc2_app_kit::*;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::native_glass::rect;

pub(super) fn font(size: f64, semibold: bool) -> Retained<NSFont> {
    // SAFETY: AppKit provides these static font weights.
    let weight = unsafe {
        if semibold {
            NSFontWeightSemibold
        } else {
            NSFontWeightMedium
        }
    };
    NSFont::systemFontOfSize_weight(size, weight)
}

/// The target must handle this one-argument selector for the control's class
/// and stay alive while AppKit can send the action.
pub(super) unsafe fn set_action(control: &NSControl, target: &AnyObject, action: Sel) {
    // SAFETY: The caller provides the target, selector and lifetime contract.
    unsafe {
        control.setTarget(Some(target));
        control.setAction(Some(action));
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "MyTubeFlippedView"]
    pub struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }
    }
);

impl FlippedView {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSView initializes its own storage.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(())), init] }
    }
}

define_class!(
    #[unsafe(super(NSSlider))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<f64>]
    #[name = "MyTubeRateSlider"]
    pub(super) struct RateSlider;

    impl RateSlider {
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let key = event.charactersIgnoringModifiers().map(|s| s.to_string());
            match key.as_deref() {
                Some("\u{f702}" | "\u{f701}") => { self.adjust(-1.); }
                Some("\u{f703}" | "\u{f700}") => { self.adjust(1.); }
                _ => {
                    // SAFETY: Forward the same AppKit event to NSSlider.
                    unsafe { let _: () = msg_send![super(self), keyDown: event]; }
                }
            }
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn increment(&self) -> bool { self.adjust(1.) }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn decrement(&self) -> bool { self.adjust(-1.) }
    }
);

impl RateSlider {
    pub(super) fn new(mtm: MainThreadMarker, step: f64) -> Retained<Self> {
        let slider = Self::alloc(mtm).set_ivars(Cell::new(step));
        // SAFETY: NSSlider initializes the superclass.
        unsafe { msg_send![super(slider), init] }
    }

    pub(super) fn set_step(&self, step: f64) {
        self.ivars().set(step);
    }

    pub(super) fn snap(&self) {
        let step = self.ivars().get();
        if step > 0.0 {
            let min = self.minValue();
            self.setDoubleValue(min + ((self.doubleValue() - min) / step).round() * step);
        }
    }

    fn adjust(&self, count: f64) -> bool {
        if !self.isEnabled() {
            return false;
        }
        self.setDoubleValue(self.doubleValue() + count * self.ivars().get());
        self.snap();
        // SAFETY: Use this control's registered target and action.
        unsafe { self.sendAction_to(self.action(), self.target().as_deref()) }
    }
}

struct SpeedMenuState {
    label: Retained<NSTextField>,
    on_change: Box<dyn Fn(f64)>,
}

define_class!(
    #[unsafe(super(FlippedView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SpeedMenuState]
    #[name = "MyTubeSpeedMenu"]
    struct SpeedMenu;

    impl SpeedMenu {
        #[unsafe(method(adjustRate:))]
        fn adjusted(&self, slider: &RateSlider) {
            slider.snap();
            let rate = slider.doubleValue();
            self.ivars().label.setStringValue(&NSString::from_str(&format!("{rate:.2}×")));
            (self.ivars().on_change)(rate);
        }
    }
);

pub fn menu_rate(
    mtm: MainThreadMarker,
    rate: f64,
    limits: std::ops::RangeInclusive<f64>,
    step: f64,
    on_change: impl Fn(f64) + 'static,
) -> Retained<NSView> {
    let title = NSTextField::labelWithString(&NSString::from_str("Playback speed"), mtm);
    title.setFrame(rect(14., 4., 132., 19.));
    let label = NSTextField::labelWithString(&NSString::from_str(&format!("{rate:.2}×")), mtm);
    label.setFrame(rect(144., 4., 66., 19.));
    label.setAlignment(NSTextAlignment::Right);
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let menu = SpeedMenu::alloc(mtm).set_ivars(SpeedMenuState {
        label,
        on_change: Box::new(on_change),
    });
    // SAFETY: The superclass implements the NSView frame initializer.
    let menu: Retained<SpeedMenu> =
        unsafe { msg_send![super(menu), initWithFrame: rect(0., 0., 224., 52.)] };
    menu.addSubview(&title);
    menu.addSubview(&menu.ivars().label);
    let slider = RateSlider::new(mtm, step);
    slider.setFrame(rect(14., 24., 196., 22.));
    slider.setMinValue(*limits.start());
    slider.setMaxValue(*limits.end());
    slider.setDoubleValue(rate);
    slider.setContinuous(true);
    slider.setAccessibilityLabel(Some(&NSString::from_str("Playback speed")));
    // SAFETY: This retained menu owns the slider and accepts RateSlider.
    unsafe { set_action(&slider, menu.as_ref(), sel!(adjustRate:)) };
    menu.addSubview(&slider);
    menu.into_super().into_super()
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<Retained<NSTrackingArea>>>]
    #[name = "MyTubeFormButton"]
    pub(super) struct FormButton;

    impl FormButton {
        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            // SAFETY: Standard NSView override on the main thread.
            unsafe { let _: () = msg_send![super(self), updateTrackingAreas]; }
            let previous = self.ivars().take();
            if let Some(previous) = previous { self.removeTrackingArea(&previous); }
            // SAFETY: The tracking area is attached to this live view and only
            // sends standard mouse events to its owning button.
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    rect(0., 0., 0., 0.),
                    NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect,
                    Some(self.as_ref()), None,
                )
            };
            self.addTrackingArea(&area);
            self.ivars().replace(Some(area));
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) { NSView::setNeedsDisplay(self, true); }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) { NSView::setNeedsDisplay(self, true); }

        #[unsafe(method(drawRect:))]
        fn draw(&self, dirty: NSRect) {
            // SAFETY: AppKit supplies the drawing context and original dirty rectangle.
            unsafe { let _: () = msg_send![super(self), drawRect: dirty]; }
            let Some(window) = self.window().filter(|window| window.isKeyWindow() && self.isEnabled()) else { return };
            let point = self.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
            let visible = self.visibleRect();
            if point.x >= visible.origin.x && point.x < visible.origin.x + visible.size.width
                && point.y >= visible.origin.y && point.y < visible.origin.y + visible.size.height
            {
                let bounds = self.bounds();
                NSColor::labelColor().colorWithAlphaComponent(0.07).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    rect(bounds.origin.x + 1., bounds.origin.y + 1., (bounds.size.width - 2.).max(0.), (bounds.size.height - 2.).max(0.)), 6., 6.,
                ).fill();
            }
        }
    }
);

impl FormButton {
    pub(super) fn new(mtm: MainThreadMarker, label: &NSString) -> Retained<Self> {
        let button = Self::alloc(mtm).set_ivars(RefCell::new(None));
        // SAFETY: NSButton initializes its own storage.
        let button: Retained<Self> = unsafe { msg_send![super(button), init] };
        button.setTitle(label);
        button
    }
}

define_class!(
    #[unsafe(super(NSButtonCell))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    #[name = "MyTubeDisclosureCell"]
    pub(super) struct DisclosureCell;

    impl DisclosureCell {
        #[unsafe(method(drawInteriorWithFrame:inView:))]
        fn draw(&self, frame: NSRect, view: &NSView) {
            if self.isHighlighted() {
                NSColor::labelColor().colorWithAlphaComponent(0.09).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(frame, 8., 8.).fill();
            }
            let title = rect(frame.origin.x + 10., frame.origin.y, (frame.size.width - 40.).max(1.), frame.size.height);
            // SAFETY: Draw the existing title within the supplied view.
            unsafe { let _: () = msg_send![super(self), drawInteriorWithFrame: title, inView: view]; }

            let x = frame.origin.x + frame.size.width - 15.;
            let y = frame.origin.y + frame.size.height / 2.;
            let down = if view.isFlipped() { 1. } else { -1. };
            let points = if self.ivars().get() {
                [NSPoint::new(x - 4., y - 2. * down), NSPoint::new(x, y + 2. * down), NSPoint::new(x + 4., y - 2. * down)]
            } else {
                [NSPoint::new(x - 2., y - 4. * down), NSPoint::new(x + 2., y), NSPoint::new(x - 2., y + 4. * down)]
            };
            let arrow = NSBezierPath::bezierPath();
            arrow.moveToPoint(points[0]);
            arrow.lineToPoint(points[1]);
            arrow.lineToPoint(points[2]);
            arrow.setLineWidth(1.4);
            arrow.setLineCapStyle(NSLineCapStyle::Round);
            arrow.setLineJoinStyle(NSLineJoinStyle::Round);
            NSColor::secondaryLabelColor().setStroke();
            arrow.stroke();

            NSColor::separatorColor().setFill();
            let y = if view.isFlipped() { frame.origin.y + frame.size.height - 1. } else { frame.origin.y };
            NSRectFillUsingOperation(rect(frame.origin.x + 10., y, (frame.size.width - 20.).max(0.), 1.), NSCompositingOperation::SourceOver);
        }
    }
);

impl DisclosureCell {
    pub(super) fn new(mtm: MainThreadMarker, label: &NSString) -> Retained<Self> {
        let cell = Self::alloc(mtm).set_ivars(Cell::new(false));
        // SAFETY: NSButtonCell's initialiser consumes the allocated receiver.
        unsafe { msg_send![super(cell), initTextCell: label] }
    }

    pub(super) fn set_expanded(&self, value: bool) {
        self.ivars().set(value);
    }
}

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "MyTubeSettingsWindow"]
    struct SettingsWindow;

    impl SettingsWindow {
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            if event.modifierFlags().contains(NSEventModifierFlags::Command)
                && event.charactersIgnoringModifiers().is_some_and(|key| matches!(key.to_string().as_str(), "w" | ","))
            {
                self.orderOut(None);
                true
            } else {
                // SAFETY: Forward the AppKit event to the window superclass.
                unsafe { let handled: Bool = msg_send![super(self), performKeyEquivalent: event]; handled.as_bool() }
            }
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel(&self, _sender: Option<&AnyObject>) { self.orderOut(None); }
    }
);

pub fn settings_window(parent: &NSWindow) -> Option<Retained<NSWindow>> {
    let frame = parent.frame();
    let bounds = rect(
        frame.origin.x + frame.size.width / 2. - 270.,
        frame.origin.y + frame.size.height / 2. - 310.,
        540.,
        620.,
    );
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let alloc = SettingsWindow::alloc(parent.mtm()).set_ivars(());
    // SAFETY: NSWindow consumes the allocation; disable release-on-close
    // before showing the window because Rust owns its retained reference.
    let panel: Retained<SettingsWindow> = unsafe {
        let panel: Option<Retained<SettingsWindow>> = msg_send![super(alloc), initWithContentRect: bounds, styleMask: style, backing: NSBackingStoreType::Buffered, defer: Bool::NO];
        let panel = panel?;
        panel.setReleasedWhenClosed(false);
        panel
    };
    panel.setTitle(&NSString::from_str("Player settings and tools"));
    panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    panel.setTitlebarAppearsTransparent(true);
    panel.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = panel.standardWindowButton(kind) {
            button.setHidden(true);
        }
    }
    panel.setMovableByWindowBackground(true);
    panel.setMinSize(NSSize::new(360., 300.));
    panel.setFrame_display(
        panel.constrainFrameRect_toScreen(panel.frame(), parent.screen().as_deref()),
        false,
    );
    Some(panel.into_super())
}
