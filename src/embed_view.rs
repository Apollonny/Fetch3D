use egui::Rect;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{Rect as WryRect, WebView, WebViewBuilder};

pub enum EmbedTarget<'a> {
    Url(&'a str),
    Html { key: &'a str, html: String },
}

pub struct EmbedView {
    webview: Option<WebView>,
    current_key: String,
    last_bounds: Option<(f32, f32, f32, f32)>,
    visible: bool,
    failed: bool,
}

impl Default for EmbedView {
    fn default() -> Self {
        Self {
            webview: None,
            current_key: String::new(),
            last_bounds: None,
            visible: false,
            failed: false,
        }
    }
}

impl EmbedView {
    /// Returns true if the native child WebView2 is currently visible over `rect`.
    pub fn sync(
        &mut self,
        frame: &eframe::Frame,
        rect: Option<Rect>,
        target: Option<EmbedTarget<'_>>,
    ) -> Result<bool, String> {
        if self.failed {
            return Ok(false);
        }

        let (Some(rect), Some(target)) = (rect, target) else {
            self.hide();
            return Ok(false);
        };

        if rect.width() < 40.0 || rect.height() < 40.0 {
            self.hide();
            return Ok(false);
        }

        let target_key = match &target {
            EmbedTarget::Url(u) => format!("url:{u}"),
            EmbedTarget::Html { key, .. } => format!("html:{key}"),
        };

        let bounds_key = (rect.min.x, rect.min.y, rect.width(), rect.height());
        let bounds = WryRect {
            position: LogicalPosition::new(rect.min.x as f64, rect.min.y as f64).into(),
            size: LogicalSize::new(rect.width() as f64, rect.height() as f64).into(),
        };

        if self.webview.is_none() {
            let builder = WebViewBuilder::new()
                .with_bounds(bounds)
                // Must match browser.rs so both WebView2s share the same environment options (avoids 0x8007139F).
                .with_autoplay(false)
                .with_background_color((4, 10, 13, 255));
            let builder = match &target {
                EmbedTarget::Url(u) => builder.with_url(*u),
                EmbedTarget::Html { html, .. } => builder.with_html(html.as_str()),
            };
            match builder.build_as_child(frame) {
                Ok(wv) => {
                    self.webview = Some(wv);
                    self.current_key = target_key;
                    self.last_bounds = Some(bounds_key);
                    self.visible = true;
                    return Ok(true);
                }
                Err(e) => {
                    self.failed = true;
                    return Err(format!("embedded WebView2 init failed: {e}"));
                }
            }
        }

        if let Some(wv) = &self.webview {
            if self.current_key != target_key {
                match &target {
                    EmbedTarget::Url(u) => {
                        let _ = wv.load_url(u);
                    }
                    EmbedTarget::Html { html, .. } => {
                        let _ = wv.load_html(html);
                    }
                }
                self.current_key = target_key;
            }
            if self.last_bounds != Some(bounds_key) {
                let _ = wv.set_bounds(bounds);
                self.last_bounds = Some(bounds_key);
            }
            if !self.visible {
                let _ = wv.set_visible(true);
                self.visible = true;
            }
            return Ok(true);
        }

        Ok(false)
    }

    pub fn hide(&mut self) {
        if let Some(wv) = &self.webview {
            if self.visible {
                let _ = wv.set_visible(false);
                self.visible = false;
            }
        }
    }

    pub fn clear_url(&mut self) {
        self.current_key.clear();
        self.hide();
    }
}
