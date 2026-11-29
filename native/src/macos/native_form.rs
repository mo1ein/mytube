use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
};

use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSPoint, NSSize, NSString};
use objc2_quartz_core::kCACornerCurveContinuous;
use serde_json::{Value, json};

use super::{
    form_controls::{DisclosureCell, FlippedView, FormButton, RateSlider, font, set_action},
    native_glass::{rect, system_symbol},
};

type FormEvent = (String, Value);
const PRIMARY_TABS: usize = 4;
const FILL: NSAutoresizingMaskOptions =
    NSAutoresizingMaskOptions::ViewWidthSizable.union(NSAutoresizingMaskOptions::ViewHeightSizable);

pub struct FormParts {
    heading: Retained<NSTextField>,
    close: Retained<NSButton>,
    tabs: [Retained<NSSegmentedControl>; 3],
    scroll: Retained<NSScrollView>,
    document: Retained<FlippedView>,
    layout: RefCell<Layout>,
    events: RefCell<VecDeque<FormEvent>>,
    previous_children: RefCell<Option<Option<Retained<NSArray>>>>,
}

#[derive(Default)]
struct Layout {
    section: String,
    compact: bool,
    sidebar: bool,
    tab_names: Vec<&'static str>,
    labeled_tab_width: f64,
    model: Vec<Value>,
    row_order: Vec<String>,
    widgets: HashMap<String, RowView>,
}

define_class!(
    #[unsafe(super(FlippedView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormParts]
    #[name = "MyTubePlayerForm"]
    pub struct PlayerForm;

    impl PlayerForm {
        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: &NSSegmentedControl) {
            if sender.selectedSegment() < 0 { return; }
            let index = sender.tag() + sender.selectedSegment();
            let Ok(layout) = self.ivars().layout.try_borrow() else { return };
            if let Some(&name) = layout.tab_names.get(index as usize) {
                self.queue("section".into(), json!(name), false);
            }
        }

        #[unsafe(method(closeSettings:))]
        fn close_settings(&self, _sender: &NSButton) { self.queue("close".into(), Value::Bool(true), false); }

        #[unsafe(method(presetChanged:))]
        fn preset_changed(&self, sender: &NSButton) {
            let Some(id) = sender.identifier() else { return };
            let id = id.to_string();
            if let Ok(layout) = self.ivars().layout.try_borrow()
                && let Some(RowView { widget: Widget::Presets(presets), .. }) = layout.widgets.get(&id)
            {
                presets.select(sender.tag());
            }
            self.queue(id, json!(sender.tag()), false);
        }

        #[unsafe(method(controlChanged:))]
        fn control_changed(&self, sender: &NSControl) {
            let Some(id) = sender.identifier() else { return };
            let any: &AnyObject = sender.as_ref();
            let mut slider = false;
            let value = if let Some(field) = any.downcast_ref::<NSTextField>() {
                json!(field.stringValue().to_string())
            } else if let Some(segments) = any.downcast_ref::<NSSegmentedControl>() {
                json!(segments.selectedSegment())
            } else if let Some(rate) = any.downcast_ref::<RateSlider>() {
                slider = true;
                rate.snap();
                json!(rate.doubleValue())
            } else if let Some(number) = any.downcast_ref::<NSSlider>() {
                slider = true;
                json!(number.doubleValue())
            } else if let Some(popup) = any.downcast_ref::<NSPopUpButton>() {
                json!(popup.indexOfSelectedItem())
            } else if let Some(well) = any.downcast_ref::<NSColorWell>() {
                let Some(color) = well.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()) else { return };
                let channel = |x: f64| (x.clamp(0., 1.) * 255.).round() as u8;
                json!([channel(color.redComponent()), channel(color.greenComponent()), channel(color.blueComponent()), channel(color.alphaComponent())])
            } else {
                Value::Bool(true)
            };
            self.queue(id.to_string(), value, slider);
        }

        #[unsafe(method(setFrameSize:))]
        fn resize(&self, size: NSSize) {
            if self.frame().size != size {
                // SAFETY: Forward the native frame from AppKit to NSView.
                unsafe { let _: () = msg_send![super(self), setFrameSize: size]; }
                self.setNeedsLayout(true);
            }
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: Standard NSView layout override on the main thread.
            unsafe { let _: () = msg_send![super(self), layout]; }
            self.layout_controls();
        }
    }
);

impl PlayerForm {
    pub fn mount(parent: &NSView) -> Retained<Self> {
        let mtm = parent.mtm();
        let heading = NSTextField::labelWithString(&NSString::from_str("Settings"), mtm);
        heading.setFont(Some(&font(18., true)));
        let close = NSButton::new(mtm);
        let image = system_symbol("xmark");
        close.setImage(image.as_deref());
        close.setImagePosition(NSCellImagePosition::ImageOnly);
        close.setTitle(&NSString::from_str(""));
        close.setAccessibilityLabel(Some(&NSString::from_str("Close settings")));
        close.setBordered(false);
        let tabs = std::array::from_fn(|i| {
            let strip = NSSegmentedControl::new(mtm);
            strip.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
            strip.setSegmentDistribution(NSSegmentDistribution::FillEqually);
            if i > 0 {
                strip.setControlSize(NSControlSize::Small);
                strip.setAccessibilityLabel(Some(&NSString::from_str("Settings categories")));
                strip.setHidden(true);
            }
            strip
        });
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        if let Some(scroller) = scroll.verticalScroller() {
            scroller.setControlSize(NSControlSize::Small);
        }
        scroll.setAutohidesScrollers(true);
        let document = FlippedView::new(mtm);
        scroll.setDocumentView(Some(&document));

        let form = Self::alloc(mtm).set_ivars(FormParts {
            heading,
            close,
            tabs,
            scroll,
            document,
            layout: RefCell::default(),
            events: RefCell::default(),
            previous_children: RefCell::default(),
        });
        // SAFETY: The NSView initializer takes the retained, main-thread allocation.
        let form: Retained<Self> =
            unsafe { msg_send![super(form), initWithFrame: parent.bounds()] };
        let parts = form.ivars();
        form.addSubview(&parts.heading);
        form.addSubview(&parts.close);
        // SAFETY: The form owns this button and closeSettings accepts NSButton.
        unsafe { set_action(&parts.close, form.as_ref(), sel!(closeSettings:)) };
        for tab in &parts.tabs {
            // SAFETY: The form owns the tab and selectTab accepts NSSegmentedControl.
            unsafe { set_action(tab, form.as_ref(), sel!(selectTab:)) };
            form.addSubview(tab);
        }
        form.addSubview(&parts.scroll);
        form.setAutoresizingMask(FILL);
        parent.addSubview(&form);
        form
    }

    fn queue(&self, id: String, value: Value, coalesce: bool) {
        let mut queue = self.ivars().events.borrow_mut();
        if coalesce && queue.back().is_some_and(|(previous, _)| *previous == id) {
            queue.pop_back();
        }
        queue.push_back((id, value));
    }

    pub fn next_event(&self) -> Option<FormEvent> {
        self.ivars().events.borrow_mut().pop_front()
    }

    pub fn update(
        &self,
        section: &'static str,
        tabs: &[&'static str],
        compact: bool,
        sidebar: bool,
        rows: Vec<Value>,
    ) {
        let parts = self.ivars();
        let mut layout = parts.layout.borrow_mut();
        let update_tabs = layout.section != section
            || layout.compact != compact
            || layout.sidebar != sidebar
            || layout.tab_names != tabs;
        if !update_tabs && layout.model == rows {
            return;
        }
        if update_tabs {
            if layout.section != section {
                parts
                    .scroll
                    .contentView()
                    .scrollToPoint(NSPoint::new(0., 0.));
            }
            layout.labeled_tab_width = update_tab_strips(parts, tabs, section, sidebar);
            layout.tab_names = tabs.to_vec();
            layout.section = section.into();
            layout.compact = compact;
            layout.sidebar = sidebar;
        }
        let previous = std::mem::take(&mut layout.model);
        let previous: HashMap<_, _> = previous
            .iter()
            .filter_map(|row| Some((row["id"].as_str()?, row)))
            .collect();
        let mut widgets = std::mem::take(&mut layout.widgets);
        layout.row_order.clear();
        for row in &rows {
            let (Some(id), Some(kind)) = (row["id"].as_str(), row["kind"].as_str()) else {
                continue;
            };
            let label = row["label"].as_str().unwrap_or_default();
            let mut view = widgets
                .remove(id)
                .unwrap_or_else(|| RowView::new(self, id, kind, label, &row["options"]));
            if previous.get(id).copied() != Some(row) {
                view.update(row, label);
            }
            layout.row_order.push(id.into());
            layout.widgets.insert(id.into(), view);
        }
        for view in widgets.into_values() {
            view.remove();
        }
        layout.model = rows;
        drop(layout);
        self.setNeedsLayout(true);
    }

    fn layout_controls(&self) {
        let parts = self.ivars();
        let Ok(layout) = parts.layout.try_borrow() else {
            return;
        };
        let width = self.bounds().size.width;
        let pad = if layout.compact { 8. } else { 14. };
        let [tabs, first, second] = &parts.tabs;
        if layout.sidebar {
            let side = if layout.compact { 28. } else { 36. };
            parts.close.setFrame(rect(10., 8., side, side));
            tabs.setFrame(rect(
                side + 18.,
                7.,
                (width - side - 28.).max(1.),
                side + 2.,
            ));
            let selected = tabs.selectedSegment();
            if let Ok(index) = usize::try_from(selected)
                && let Some(&name) = layout.tab_names.get(index)
            {
                let name = if tabs.frame().size.width >= layout.labeled_tab_width {
                    name
                } else {
                    ""
                };
                if tabs
                    .labelForSegment(selected)
                    .is_none_or(|label| *label != *NSString::from_str(name))
                {
                    tabs.setLabel_forSegment(&NSString::from_str(name), selected);
                }
            }
        } else {
            parts.close.setFrame(rect(width - pad - 22., pad, 22., 24.));
            parts
                .heading
                .setFrame(rect(pad, pad, (width - 3. * pad - 22.).max(1.), 25.));
            tabs.setFrame(rect(pad, pad + 33., (width - 2. * pad).max(0.), 28.));
        }
        let mut top = tabs.frame().origin.y + tabs.frame().size.height + 6.;
        if !first.isHidden() {
            let available = (width - 2. * pad).max(1.);
            let gap = 6.;
            let fitting = 2.
                * first
                    .intrinsicContentSize()
                    .width
                    .max(second.intrinsicContentSize().width)
                + gap;
            if available >= fitting {
                let strip_width = (available - gap) / 2.;
                first.setFrame(rect(pad, top, strip_width, 24.));
                second.setFrame(rect(pad + strip_width + gap, top, strip_width, 24.));
            } else {
                first.setFrame(rect(pad, top, available, 24.));
                second.setFrame(rect(pad, top + 24. + gap, available, 24.));
            }
            top = second.frame().origin.y + second.frame().size.height + 4.;
        }
        parts.scroll.setFrame(rect(
            0.,
            top,
            width,
            (self.bounds().size.height - top).max(0.),
        ));
        let content = parts.scroll.contentSize();
        let mut y = pad;
        let window = self.window();
        for view in layout
            .row_order
            .iter()
            .filter_map(|id| layout.widgets.get(id))
        {
            if view.heading && y > pad {
                y += 8.;
            }
            let inset = pad + view.depth as f64 * 12.;
            let inner = (content.width - pad - inset).max(1.);
            y = view.layout(inset, y, inner, window.as_deref())
                + if layout.compact { 4. } else { 6. };
        }
        parts
            .document
            .setFrame(rect(0., 0., content.width, y.max(content.height)));
    }

    pub fn set_accessibility_mounted(&self, mounted: bool) {
        let Some(window) = self.window() else { return };
        let mut saved = self.ivars().previous_children.borrow_mut();
        if mounted {
            self.setAccessibilityElement(true);
            // SAFETY: The group role is a static AppKit constant.
            self.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
            self.setAccessibilityLabel(Some(&NSString::from_str("Player settings")));
            let previous = window.accessibilityChildren();
            let this: &AnyObject = self.as_ref();
            let previous_elements = previous.as_deref().map(NSArray::to_vec).unwrap_or_default();
            let mut children: Vec<&AnyObject> =
                previous_elements.iter().map(|child| &**child).collect();
            if !children.iter().any(|&child| std::ptr::eq(child, this)) {
                children.push(this);
                let children = NSArray::from_slice(&children);
                // SAFETY: The array contains the previous controls and this
                // mounted accessible group, all on the main thread.
                unsafe { window.setAccessibilityChildren(Some(&children)) };
                *saved = Some(previous);
            }
        } else if let Some(previous) = saved.take() {
            // SAFETY: Restore this same window's previous accessibility children.
            unsafe { window.setAccessibilityChildren(previous.as_deref()) };
        }
        // SAFETY: The live window and exported notification are valid on the main thread.
        unsafe {
            NSAccessibilityPostNotification(
                window.as_ref(),
                NSAccessibilityLayoutChangedNotification,
            )
        };
    }
}

fn update_tab_strips(parts: &FormParts, names: &[&str], section: &str, sidebar: bool) -> f64 {
    let [top, first, second] = &parts.tabs;
    let symbols = ["paintbrush.fill", "play.fill", "photo", "waveform"];
    let primary = names.len().min(PRIMARY_TABS);
    let more = (names.len() - primary).div_ceil(2);
    let (primary_names, remainder) = names.split_at(primary);
    let (first_names, second_names) = remainder.split_at(more);
    for (strip, offset, titles) in [
        (top, 0, primary_names),
        (first, primary, first_names),
        (second, primary + more, second_names),
    ] {
        let main = offset == 0;
        strip.setTag(offset as isize);
        strip.setSegmentCount(titles.len() as isize);
        let selected = titles.iter().position(|&title| title == section);
        strip.setSelectedSegment(selected.map_or(-1, |i| i as isize));
        strip.setHidden(false);
        if main {
            strip.setControlSize(if sidebar {
                NSControlSize::Large
            } else {
                NSControlSize::Regular
            });
            strip.setSegmentDistribution(if sidebar {
                NSSegmentDistribution::Fit
            } else {
                NSSegmentDistribution::FillEqually
            });
        }
        for (i, &title) in titles.iter().enumerate() {
            let title = NSString::from_str(title);
            let label = if sidebar && main && selected != Some(i) {
                NSString::from_str("")
            } else {
                title.clone()
            };
            if main {
                let image = if sidebar {
                    NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        &NSString::from_str(symbols[i]),
                        Some(&title),
                    )
                } else {
                    None
                };
                strip.setImage_forSegment(image.as_deref(), i as isize);
                strip.setToolTip_forSegment(Some(&title), i as isize);
            }
            strip.setLabel_forSegment(&label, i as isize);
        }
    }
    parts.heading.setHidden(sidebar);
    parts.close.setBordered(sidebar);
    parts.close.setBezelStyle(NSBezelStyle::Circular);
    top.fittingSize().width
}

struct Presets {
    view: Retained<FlippedView>,
    buttons: Vec<Retained<FormButton>>,
    button_width: f64,
}

impl Presets {
    fn new(form: &PlayerForm, id: &NSString, titles: &[&str]) -> Self {
        let view = FlippedView::new(form.mtm());
        view.setAccessibilityElement(true);
        // SAFETY: The group role is a static AppKit constant.
        view.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        view.setAccessibilityLabel(Some(&NSString::from_str("Playback speed presets")));
        let buttons: Vec<_> = titles
            .iter()
            .enumerate()
            .map(|(i, &title)| {
                let text = NSString::from_str(title);
                let button = FormButton::new(form.mtm(), &text);
                button.setButtonType(NSButtonType::PushOnPushOff);
                button.setBezelStyle(NSBezelStyle::AccessoryBarAction);
                button.setTag(i as isize);
                button.setIdentifier(Some(id));
                let label = if title == "Normal" {
                    NSString::from_str("Normal playback speed")
                } else {
                    text
                };
                button.setAccessibilityLabel(Some(&label));
                // SAFETY: The form owns the preset group and its callback accepts NSButton.
                unsafe { set_action(&button, form.as_ref(), sel!(presetChanged:)) };
                view.addSubview(&button);
                button
            })
            .collect();
        let objects: Vec<&AnyObject> = buttons.iter().map(|child| child.as_ref()).collect();
        // SAFETY: All views are live accessibility objects owned by the group.
        unsafe { view.setAccessibilityChildren(Some(&NSArray::from_slice(&objects))) };
        let button_width = buttons
            .iter()
            .map(|b| b.fittingSize().width.ceil())
            .fold(0., f64::max);
        Self {
            view,
            buttons,
            button_width,
        }
    }

    fn select(&self, selected: isize) {
        for button in &self.buttons {
            button.setState(isize::from(button.tag() == selected));
        }
    }

    fn layout(&self, x: f64, y: f64, width: f64) -> f64 {
        let cols = ((width + 4.) / (self.button_width + 4.)).floor() as usize;
        let cols = cols.max(1).min(self.buttons.len().max(1));
        let height = (self.buttons.len().div_ceil(cols) as f64 * 32. - 4.).max(0.);
        self.view.setFrame(rect(x, y, width, height));
        let w = (width - (cols - 1) as f64 * 4.) / cols as f64;
        for (index, button) in self.buttons.iter().enumerate() {
            button.setFrame(rect(
                (index % cols) as f64 * (w + 4.),
                (index / cols) as f64 * 32.,
                w,
                28.,
            ));
        }
        height
    }
}

enum Widget {
    Label(Retained<NSTextField>),
    Text(Retained<NSTextField>),
    Button(Retained<NSButton>, bool),
    Disclosure(Retained<FormButton>, Retained<DisclosureCell>),
    Presets(Presets),
    Segments(Retained<NSSegmentedControl>, Retained<NSPopUpButton>),
    Choice(Retained<NSPopUpButton>),
    Number(Retained<NSSlider>),
    Rate(Retained<RateSlider>),
    Color(Retained<NSColorWell>),
}

impl Widget {
    fn control(&self) -> Option<&NSControl> {
        Some(match self {
            Self::Label(c) | Self::Text(c) => c,
            Self::Button(c, _) => c,
            Self::Disclosure(c, _) => c,
            Self::Segments(c, _) => c,
            Self::Choice(c) => c,
            Self::Number(c) => c,
            Self::Rate(c) => c,
            Self::Color(c) => c,
            Self::Presets(_) => return None,
        })
    }

    fn update(&self, row: &Value, label: &str) {
        let value = &row["value"];
        let enabled = row["enabled"].as_bool().unwrap_or(false);
        if let Some(control) = self.control() {
            control.setEnabled(enabled);
        }
        match self {
            Self::Label(_) | Self::Button(_, false) => {}
            Self::Button(button, true) => {
                button.setState(isize::from(value.as_bool().unwrap_or(false)))
            }
            Self::Text(field) => {
                let label = NSString::from_str(label);
                field.setPlaceholderString(Some(&label));
                if field.currentEditor().is_none() {
                    let value = NSString::from_str(value.as_str().unwrap_or_default());
                    if *field.stringValue() != *value {
                        field.setStringValue(&value);
                    }
                }
            }
            Self::Disclosure(button, cell) => {
                let expanded = value.as_bool().unwrap_or(false);
                if button.isAccessibilityExpanded() != expanded {
                    cell.set_expanded(expanded);
                    button.setAccessibilityExpanded(expanded);
                    NSView::setNeedsDisplay(button, true);
                }
            }
            Self::Presets(presets) => {
                presets.select(value.as_i64().unwrap_or(-1) as isize);
                for button in &presets.buttons {
                    button.setEnabled(enabled);
                }
            }
            Self::Segments(segments, popup) => {
                let titles = options(&row["options"]);
                segments.setSegmentCount(titles.len() as isize);
                for (i, title) in titles.iter().enumerate() {
                    segments.setLabel_forSegment(&NSString::from_str(title), i as isize);
                }
                let selected = value.as_i64().unwrap_or(0) as isize;
                segments.setSelectedSegment(selected);
                update_popup(popup, &titles);
                popup.selectItemAtIndex(segments.selectedSegment());
                popup.setEnabled(enabled);
            }
            Self::Choice(popup) => {
                update_popup(popup, &options(&row["options"]));
                popup.selectItemWithTitle(&NSString::from_str(value.as_str().unwrap_or_default()));
            }
            Self::Number(slider) => update_slider(slider, row),
            Self::Rate(slider) => {
                slider.set_step(row["options"][2].as_f64().unwrap_or(0.));
                update_slider(slider, row);
            }
            Self::Color(well) => {
                let channel =
                    |index: usize| value[index].as_f64().unwrap_or(0.).clamp(0., 255.) / 255.;
                well.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
                    channel(0),
                    channel(1),
                    channel(2),
                    channel(3),
                ));
            }
        }
    }
}

fn options(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn update_popup(popup: &NSPopUpButton, titles: &[&str]) {
    let existing = popup.itemTitles();
    if existing.len() == titles.len()
        && existing
            .iter()
            .zip(titles)
            .all(|(current, &title)| *current == *NSString::from_str(title))
    {
        return;
    }
    let titles: Vec<_> = titles.iter().map(|&t| NSString::from_str(t)).collect();
    popup.removeAllItems();
    popup.addItemsWithTitles(&NSArray::from_retained_slice(&titles));
}

fn update_slider(slider: &NSSlider, row: &Value) {
    slider.setMinValue(row["options"][0].as_f64().unwrap_or(0.));
    slider.setMaxValue(row["options"][1].as_f64().unwrap_or(0.));
    slider.setContinuous(true);
    if !slider.isHighlighted() {
        slider.setDoubleValue(row["value"].as_f64().unwrap_or(0.));
    }
}

struct RowView {
    widget: Widget,
    caption: Option<Retained<NSTextField>>,
    heading: bool,
    depth: usize,
}

impl RowView {
    fn new(form: &PlayerForm, id: &str, kind: &str, label: &str, model_options: &Value) -> Self {
        let mtm = form.mtm();
        let id = NSString::from_str(id);
        let title = NSString::from_str(label);
        let widget = match kind {
            "heading" | "label" => {
                let field = NSTextField::wrappingLabelWithString(&title, mtm);
                if kind == "heading" {
                    field.setFont(Some(&font(13., true)));
                    if objc2::available!(macos = 26.0) {
                        // Use the role value so builds with older AppKit SDKs can link.
                        field.setAccessibilityRole(Some(objc2_foundation::ns_string!("AXHeading")));
                    }
                } else {
                    field.setSelectable(true);
                }
                Widget::Label(field)
            }
            "text" | "password" => {
                let field = if kind == "password" {
                    NSSecureTextField::new(mtm).into_super()
                } else {
                    NSTextField::new(mtm)
                };
                if let Some(cell) = field.cell() {
                    cell.setSendsActionOnEndEditing(true);
                }
                Widget::Text(field)
            }
            "segments" => {
                let segments = NSSegmentedControl::new(mtm);
                segments.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
                let popup = NSPopUpButton::new(mtm);
                form.connect(&popup, &id, &title);
                popup.setHidden(true);
                Widget::Segments(segments, popup)
            }
            "choice" => Widget::Choice(NSPopUpButton::new(mtm)),
            "speed" => Widget::Presets(Presets::new(form, &id, &options(model_options))),
            "number" => Widget::Number(NSSlider::new(mtm)),
            "fineSpeed" => Widget::Rate(RateSlider::new(mtm, 0.)),
            "color" => Widget::Color(NSColorWell::new(mtm)),
            "disclosure" => {
                let button = FormButton::new(mtm, &title);
                let cell = DisclosureCell::new(mtm, &title);
                button.setCell(Some(&cell));
                button.setBordered(false);
                button.setAlignment(NSTextAlignment::Left);
                button.setFont(Some(&font(13., false)));
                // SAFETY: The disclosure role is a static AppKit constant.
                button.setAccessibilityRole(Some(unsafe { NSAccessibilityDisclosureTriangleRole }));
                Widget::Disclosure(button, cell)
            }
            _ => {
                // SAFETY: Build the standard button without a target, then
                // connect the typed settings handler below.
                let button = unsafe {
                    match kind {
                        "toggle" => {
                            NSButton::checkboxWithTitle_target_action(&title, None, None, mtm)
                        }
                        "radio" => {
                            NSButton::radioButtonWithTitle_target_action(&title, None, None, mtm)
                        }
                        _ => NSButton::buttonWithTitle_target_action(&title, None, None, mtm),
                    }
                };
                Widget::Button(button, matches!(kind, "toggle" | "radio"))
            }
        };
        if let Some(control) = widget.control() {
            if matches!(kind, "toggle" | "radio" | "disclosure")
                && let Some(cell) = control.cell()
            {
                cell.setWraps(true);
                cell.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
            }
            if matches!(widget, Widget::Label(_)) {
                form.ivars().document.addSubview(control);
            } else {
                form.connect(control, &id, &title);
                if kind == "fineSpeed" {
                    control.setAccessibilityLabel(Some(&NSString::from_str("Playback speed")));
                }
            }
        } else if let Widget::Presets(presets) = &widget {
            form.ivars().document.addSubview(&presets.view);
        }
        let caption = (matches!(
            kind,
            "segments" | "speed" | "number" | "fineSpeed" | "choice" | "color"
        ) && !label.is_empty())
        .then(|| {
            let field = NSTextField::wrappingLabelWithString(&title, mtm);
            field.setFont(Some(&font(12., true)));
            field.setTextColor(Some(&NSColor::secondaryLabelColor()));
            form.ivars().document.addSubview(&field);
            field
        });
        Self {
            widget,
            caption,
            heading: kind == "heading",
            depth: 0,
        }
    }

    fn update(&mut self, row: &Value, label: &str) {
        self.depth = row["depth"].as_u64().unwrap_or_default() as usize;
        self.widget.update(row, label);
        if let Some(caption) = &self.caption {
            let rate = row["value"].as_f64().unwrap_or_default();
            match self.widget {
                Widget::Rate(_) => {
                    caption.setStringValue(&NSString::from_str(&format!("{label}   {rate:.2}×")))
                }
                Widget::Number(_) => caption.setStringValue(&NSString::from_str(&format!(
                    "{label}   {}",
                    compact_number(rate)
                ))),
                _ => caption.setStringValue(&NSString::from_str(label)),
            }
        }
    }

    fn remove(self) {
        if let Some(caption) = self.caption {
            caption.removeFromSuperview();
        }
        if let Some(control) = self.widget.control() {
            control.removeFromSuperview();
        }
        match self.widget {
            Widget::Presets(presets) => presets.view.removeFromSuperview(),
            Widget::Segments(_, menu) => menu.removeFromSuperview(),
            _ => {}
        }
    }

    fn layout(&self, x: f64, mut y: f64, width: f64, window: Option<&NSWindow>) -> f64 {
        if let Some(caption) = &self.caption {
            let height = caption.cell().map_or(19., |cell| {
                cell.cellSizeForBounds(rect(0., 0., width, f64::MAX))
                    .height
                    .ceil()
                    .max(19.)
            });
            caption.setFrame(rect(x, y, width, height));
            y += height + 1.;
        }
        if let Widget::Presets(presets) = &self.widget {
            return y + presets.layout(x, y, width);
        }
        let Some(control) = self.widget.control() else {
            return y;
        };
        let disclosure = matches!(self.widget, Widget::Disclosure(..));
        let mut height: f64 = if disclosure {
            32.
        } else if self.heading {
            20.
        } else {
            26.
        };
        if let Some(cell) = control.cell().filter(|cell| cell.wraps()) {
            let text_width = if disclosure {
                (width - 40.).max(1.)
            } else {
                width
            };
            height = height.max(
                cell.cellSizeForBounds(rect(0., 0., text_width, f64::MAX))
                    .height,
            );
        }
        control.setFrame(rect(x, y, width, height));
        if let Widget::Segments(segments, menu) = &self.widget {
            let narrow = width < control.intrinsicContentSize().width;
            let (visible, hidden): (&NSControl, &NSControl) = if narrow {
                (menu, segments)
            } else {
                (segments, menu)
            };
            let restore_focus = window
                .and_then(NSWindow::firstResponder)
                .as_deref()
                .is_some_and(|responder| std::ptr::eq::<NSResponder>(responder, &***hidden));
            segments.setHidden(narrow);
            menu.setHidden(!narrow);
            menu.setFrame(control.frame());
            if restore_focus && let Some(window) = window {
                window.makeFirstResponder(Some(visible));
            }
        }
        y + height
    }
}

impl PlayerForm {
    fn connect(&self, control: &NSControl, id: &NSString, label: &NSString) {
        control.setIdentifier(Some(id));
        control.setAccessibilityLabel(Some(label));
        control.setToolTip(Some(label));
        // SAFETY: The form owns this control and controlChanged accepts NSControl.
        unsafe { set_action(control, self.as_ref(), sel!(controlChanged:)) };
        self.ivars().document.addSubview(control);
    }
}

fn compact_number(value: f64) -> String {
    if value == 0. {
        return "0".into();
    }
    let exponent = value.abs().log10().floor() as i32;
    if !(-4..3).contains(&exponent) {
        return format!("{value:.2e}");
    }
    let decimal_places = (2 - exponent) as usize;
    let formatted = format!("{value:.decimal_places$}");
    if decimal_places == 0 {
        return formatted;
    }
    formatted.trim_end_matches('0').trim_end_matches('.').into()
}

pub fn style_surface(view: &NSView, radius: f64) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer()
        && (layer.cornerRadius() != radius || !layer.masksToBounds())
    {
        layer.setCornerRadius(radius);
        // SAFETY: The continuous corner curve is an exported QuartzCore constant.
        layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
        layer.setMasksToBounds(true);
    }
}

pub fn set_background(view: &NSView, color: &NSColor) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setBackgroundColor(Some(&color.CGColor()));
    }
}
