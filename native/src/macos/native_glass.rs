use std::{
    cell::{Cell, RefCell},
    ptr,
};

use eframe::egui::CornerRadius;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::*;
use objc2_core_foundation::CFType;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapInfo, CGColorRenderingIntent,
    CGColorSpace, CGContext, CGDataProvider, CGImage, CGImageAlphaInfo, CGMutablePath, CGPath,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CACornerMask, CAShapeLayer, CATransaction};

pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

pub(super) fn system_symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

fn weighted_symbol(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let image = system_symbol(name)?;
    // SAFETY: This is AppKit's static font weight constant.
    let weight = unsafe { NSFontWeightSemibold };
    let configuration = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    image.imageWithSymbolConfiguration(&configuration)
}

const FILL: NSAutoresizingMaskOptions =
    NSAutoresizingMaskOptions::ViewWidthSizable.union(NSAutoresizingMaskOptions::ViewHeightSizable);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "MyTubeGlassHost"]
    struct GlassHost;

    impl GlassHost {
        // Egui owns interactions with the surface below this decoration.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

pub struct GlassView {
    host: Retained<GlassHost>,
    material: Retained<NSGlassEffectView>,
    foreground: Retained<NSView>,
    symbol: RefCell<Option<Retained<NSImageView>>>,
    clear: Cell<bool>,
    glyph: Cell<Option<(&'static str, f64)>>,
}

impl GlassView {
    pub fn new(mtm: MainThreadMarker) -> Self {
        // SAFETY: NSView initializes its own storage on the main thread.
        let host: Retained<GlassHost> =
            unsafe { msg_send![super(GlassHost::alloc(mtm).set_ivars(())), init] };
        host.setAccessibilityElement(false);
        let material =
            NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), host.bounds());
        let foreground = NSView::initWithFrame(NSView::alloc(mtm), host.bounds());
        foreground.setWantsLayer(true);
        for view in [&**material, &*foreground] {
            view.setAutoresizingMask(FILL);
            host.addSubview(view);
        }
        Self {
            host,
            material,
            foreground,
            symbol: RefCell::new(None),
            clear: Cell::new(false),
            glyph: Cell::new(None),
        }
    }

    pub fn view(&self) -> &NSView {
        &self.host
    }

    pub fn style(
        &self,
        radius: f64,
        corners: CornerRadius,
        scale: f64,
        opacity: f64,
        glyph: Option<&'static str>,
        clear: bool,
    ) {
        let edges = [
            (corners.sw, CACornerMask::LayerMinXMinYCorner),
            (corners.se, CACornerMask::LayerMaxXMinYCorner),
            (corners.nw, CACornerMask::LayerMinXMaxYCorner),
            (corners.ne, CACornerMask::LayerMaxXMaxYCorner),
        ]
        .into_iter()
        .filter(|(radius, _)| *radius > 0)
        .fold(CACornerMask::empty(), |mask, (_, edge)| mask | edge);
        let masked = !edges.is_empty();
        if masked && !self.host.wantsLayer() {
            self.host.setWantsLayer(true);
        }
        if let Some(layer) = self.host.layer() {
            let radius =
                f64::from(corners.nw.max(corners.ne).max(corners.sw).max(corners.se)) * scale;
            if layer.cornerRadius() != radius {
                layer.setCornerRadius(radius);
            }
            if masked && layer.maskedCorners() != edges {
                layer.setMaskedCorners(edges);
            }
            if layer.masksToBounds() != masked {
                layer.setMasksToBounds(masked);
            }
        }
        let mut symbol = self.symbol.borrow_mut();
        let sized_glyph = glyph.map(|name| {
            let size = match name {
                "xmark" => radius * 0.85,
                "pip.exit" => radius * 1.05,
                _ if name.ends_with(".10") => (radius * 1.05).min(23.),
                _ => (radius * 0.95).min(28.),
            };
            (name, size)
        });
        let clear = clear || glyph.is_some();
        if self.clear.replace(clear) != clear {
            self.material.setStyle(if clear {
                NSGlassEffectViewStyle::Clear
            } else {
                NSGlassEffectViewStyle::Regular
            });
            let tint = clear.then(|| NSColor::blackColor().colorWithAlphaComponent(0.22));
            self.material.setTintColor(tint.as_deref());
        }
        if self.glyph.replace(sized_glyph) != sized_glyph {
            if let Some((glyph, size)) = sized_glyph {
                let mtm = self.host.mtm();
                let image = symbol.get_or_insert_with(|| {
                    let view =
                        NSImageView::initWithFrame(NSImageView::alloc(mtm), self.host.bounds());
                    view.setImageScaling(NSImageScaling::ScaleNone);
                    view.setContentTintColor(Some(&NSColor::whiteColor()));
                    view.setAutoresizingMask(FILL);
                    self.host.addSubview(&view);
                    view
                });
                image.setImage(weighted_symbol(glyph, size).as_deref());
                image.setFrame(self.host.bounds());
            }
            if let Some(image) = &*symbol {
                image.setHidden(glyph.is_none());
            }
        }
        if let Some(image) = &*symbol
            && image.alphaValue() != opacity
        {
            image.setAlphaValue(opacity);
        }
        if self.material.cornerRadius() != radius {
            self.material.setCornerRadius(radius);
        }
        if self.material.alphaValue() != opacity {
            self.material.setAlphaValue(opacity);
        }
    }

    pub fn publish(&self, pixels: &NSData, width: usize, height: usize) -> Option<()> {
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || pixels.len() != stride.checked_mul(height)? {
            return None;
        }
        let layer = self.foreground.layer()?;
        let provider = CGDataProvider::with_cf_data(Some(pixels.as_ref()))?;
        // SAFETY: The color space name is static, the provider retains the
        // immutable RGBA pixels, and a null decode table leaves them unchanged.
        let image = unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            CGImage::new(
                width,
                height,
                8,
                32,
                stride,
                Some(&space),
                CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
                Some(&provider),
                ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }?;
        let object: &CFType = &image;
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // SAFETY: CALayer accepts a retained CGImage as contents.
        unsafe { layer.setContents(Some(object.as_ref())) };
        CATransaction::commit();
        Some(())
    }
}

pub struct Caption {
    text: Retained<NSTextField>,
    icon: Retained<NSImageView>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Option<Caption>]
    #[name = "MyTubeGlassButton"]
    pub struct GlassButton;

    impl GlassButton {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> { None }

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool { false }

        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: Invoke NSButton's implementation before placing subviews.
            unsafe { let _: () = msg_send![super(self), layout]; }
            let Some(caption) = self.ivars() else { return };
            let NSSize { width, height } = self.bounds().size;
            let text_height = caption.text.fittingSize().height;
            let y = ((height - text_height) / 2.0).floor();
            if caption.icon.isHidden() {
                caption.text.setFrame(rect(4., y, (width - 8.).max(1.), text_height));
            } else {
                caption.text.setFrame(rect(9., y, (width - 29.).max(1.), text_height));
                caption.icon.setFrame(rect(width - 21., height / 2. - 6., 12., 12.));
            }
        }
    }
);

impl GlassButton {
    fn new(mtm: MainThreadMarker, caption: Option<Caption>) -> Retained<Self> {
        let allocated = Self::alloc(mtm).set_ivars(caption);
        // SAFETY: NSButton initializes its own storage on the main thread.
        let view: Retained<Self> = unsafe { msg_send![super(allocated), init] };
        view.setTitle(&NSString::from_str(""));
        view.setBezelStyle(NSBezelStyle::Glass);
        view.setBorderShape(NSControlBorderShape::Capsule);
        view
    }

    pub fn catalog(mtm: MainThreadMarker) -> Retained<Self> {
        let text = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        text.setAlignment(NSTextAlignment::Center);
        // SAFETY: The font weight is a static AppKit constant.
        text.setFont(Some(&NSFont::systemFontOfSize_weight(13., unsafe {
            NSFontWeightMedium
        })));
        if let Some(cell) = text.cell() {
            cell.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        }
        let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0., 0., 0., 0.));
        let view = Self::new(mtm, Some(Caption { text, icon }));
        if let Some(caption) = view.ivars() {
            view.addSubview(&caption.text);
            view.addSubview(&caption.icon);
        }
        view
    }

    pub fn media(mtm: MainThreadMarker) -> Retained<Self> {
        let view = Self::new(mtm, None);
        view.setImagePosition(NSCellImagePosition::ImageOnly);
        let appearance = super::native_appearance(true, false);
        view.setAppearance(appearance.as_deref());
        view.setContentTintColor(Some(&NSColor::whiteColor()));
        view
    }

    pub fn catalog_style(
        &self,
        title: &str,
        symbol: &str,
        selected: bool,
        hot: bool,
        dark: bool,
        strength: f64,
    ) {
        let Some(caption) = self.ivars() else { return };
        self.setAppearance(super::native_appearance(dark, false).as_deref());
        caption.text.setStringValue(&NSString::from_str(title));
        let ink = if dark || selected {
            NSColor::whiteColor()
        } else {
            NSColor::blackColor()
        };
        caption.text.setTextColor(Some(&ink));
        caption.icon.setHidden(symbol.is_empty());
        caption.icon.setImage(
            (!symbol.is_empty())
                .then(|| system_symbol(symbol))
                .flatten()
                .as_deref(),
        );
        caption.icon.setContentTintColor(Some(&ink));
        let bezel = if selected {
            Some(NSColor::controlAccentColor())
        } else {
            (strength < 1.)
                .then(|| NSColor::windowBackgroundColor().colorWithAlphaComponent(1. - strength))
        };
        self.setBezelColor(bezel.as_deref());
        self.highlight(hot);
        self.setNeedsLayout(true);
    }

    pub fn media_style(&self, name: &str, height: f64, strength: f64) {
        self.setImage(weighted_symbol(name, (height * 0.42).max(8.)).as_deref());
        self.setBezelColor(Some(
            &NSColor::blackColor().colorWithAlphaComponent(1. - 0.8 * strength),
        ));
    }
}

pub fn set_button_clip(view: &NSView, cuts: &[NSRect]) {
    if cuts.is_empty() {
        if let Some(layer) = view.layer() {
            // SAFETY: Clearing the mask does not attach any layer.
            unsafe { layer.setMask(None) };
        }
        return;
    }
    view.setWantsLayer(true);
    let Some(layer) = view.layer() else { return };
    let bounds = view.bounds();
    // SAFETY: A null transform preserves the coordinates.
    let path = unsafe { CGPath::with_rect(bounds, ptr::null()) };
    let cover = CGMutablePath::new();
    for &cut in cuts {
        // SAFETY: Null selects the identity transform and cover stays live.
        unsafe { CGMutablePath::add_rect(Some(&cover), ptr::null(), cut) };
    }
    let Some(visible) = CGPath::new_copy_by_subtracting_path(Some(&path), Some(&cover), false)
    else {
        return;
    };
    let mask = CAShapeLayer::new();
    mask.setFrame(bounds);
    mask.setPath(Some(&visible));
    // SAFETY: The new mask layer has no superlayer.
    unsafe { layer.setMask(Some(&mask)) };
}

pub fn glyph_alpha(name: &str, side: usize) -> Option<Vec<u8>> {
    let len = side.checked_mul(side)?;
    let symbol = weighted_symbol(name, side as f64)?;
    // SAFETY: No optional bounds or graphics hints are passed.
    let image =
        unsafe { symbol.CGImageForProposedRect_context_hints(ptr::null_mut(), None, None) }?;
    let (w, h) = (
        CGImage::width(Some(&image)) as f64,
        CGImage::height(Some(&image)) as f64,
    );
    if w <= 0. || h <= 0. || side == 0 {
        return None;
    }
    // SAFETY: With a null data pointer, Core Graphics owns the allocation.
    // An alpha-only bitmap uses one byte per pixel.
    let context = unsafe {
        CGBitmapContextCreate(
            ptr::null_mut(),
            side,
            side,
            8,
            side,
            None,
            CGImageAlphaInfo::Only.0,
        )
    }?;
    let size = side as f64;
    CGContext::clear_rect(Some(&context), rect(0., 0., size, size));
    let scale = size / w.max(h);
    CGContext::draw_image(
        Some(&context),
        rect(
            (size - w * scale) / 2.,
            (size - h * scale) / 2.,
            w * scale,
            h * scale,
        ),
        Some(&image),
    );
    let bitmap = CGBitmapContextCreateImage(Some(&context))?;
    if CGImage::bytes_per_row(Some(&bitmap)) != side {
        return None;
    }
    let provider = CGImage::data_provider(Some(&bitmap))?;
    let pixels = CGDataProvider::data(Some(&provider))?;
    (pixels.len() == len).then(|| pixels.to_vec())
}
