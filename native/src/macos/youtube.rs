use anyhow::{Context, Result};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSMutableURLRequest, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "MyTubeYouTubeWindow"]
    struct PlayerWindow;

    impl PlayerWindow {
        #[unsafe(method(close))]
        fn close_player(&self) {
            // Release the web view when the user closes the window, stopping audio too.
            self.setContentView(None);
            // SAFETY: Forward NSWindow's close method on its main thread.
            unsafe { let _: () = msg_send![super(self), close]; }
        }
    }
);

pub struct YouTubePlayer(Retained<PlayerWindow>);

impl YouTubePlayer {
    pub fn open(embed_url: &str) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("The YouTube player requires the main thread")?;
        let url =
            NSURL::URLWithString(&NSString::from_str(embed_url)).context("Invalid player URL")?;
        let request = NSMutableURLRequest::requestWithURL(&url);
        // YouTube identifies desktop WebView clients by their installed bundle identifier.
        request.setValue_forHTTPHeaderField(
            Some(&NSString::from_str("https://app.mytube.desktop")),
            &NSString::from_str("Referer"),
        );
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(960., 540.));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: All objects are initialized and used on AppKit's main thread.
        let window: Retained<PlayerWindow> = unsafe {
            msg_send![super(PlayerWindow::alloc(mtm).set_ivars(())), initWithContentRect: frame,
                styleMask: style, backing: NSBackingStoreType::Buffered, defer: false]
        };
        // SAFETY: Rust owns the window's retain and drops it after closing.
        unsafe { window.setReleasedWhenClosed(false) };
        // SAFETY: WebKit receives a live default configuration and an HTTPS request.
        let view = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            let view =
                WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
            view.loadRequest(&request)
                .context("YouTube navigation failed")?;
            view
        };
        window.setTitle(&NSString::from_str("YouTube — MyTube"));
        window.setContentMinSize(NSSize::new(320., 200.));
        window.setContentView(Some(&view));
        window.center();
        window.makeKeyAndOrderFront(None);
        Ok(Self(window))
    }
}

impl Drop for YouTubePlayer {
    fn drop(&mut self) {
        self.0.close();
    }
}
