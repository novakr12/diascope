pub(super) struct Asset {
    pub path: &'static str,
    pub mime: &'static str,
    pub body: &'static str,
}

macro_rules! assets {
    ($($path:literal => $file:literal, $mime:literal;)*) => {
        &[$(Asset {
            path: $path,
            mime: $mime,
            body: include_str!(concat!("../../web/", $file)),
        }),*]
    };
}

pub(super) const ASSETS: &[Asset] = assets! {
    "/" => "index.html", "text/html; charset=utf-8";
    "/app.css" => "app.css", "text/css; charset=utf-8";
    "/manifest.webmanifest" => "manifest.webmanifest", "application/manifest+json";
    "/icon.svg" => "icon.svg", "image/svg+xml";
    "/js/api.js" => "js/api.js", "application/javascript; charset=utf-8";
    "/js/clipboard.js" => "js/clipboard.js", "application/javascript; charset=utf-8";
    "/js/details.js" => "js/details.js", "application/javascript; charset=utf-8";
    "/js/dom.js" => "js/dom.js", "application/javascript; charset=utf-8";
    "/js/events.js" => "js/events.js", "application/javascript; charset=utf-8";
    "/js/filters.js" => "js/filters.js", "application/javascript; charset=utf-8";
    "/js/flip.js" => "js/flip.js", "application/javascript; charset=utf-8";
    "/js/folders.js" => "js/folders.js", "application/javascript; charset=utf-8";
    "/js/format.js" => "js/format.js", "application/javascript; charset=utf-8";
    "/js/grid.js" => "js/grid.js", "application/javascript; charset=utf-8";
    "/js/layout.js" => "js/layout.js", "application/javascript; charset=utf-8";
    "/js/lightbox.js" => "js/lightbox.js", "application/javascript; charset=utf-8";
    "/js/live.js" => "js/live.js", "application/javascript; charset=utf-8";
    "/js/main.js" => "js/main.js", "application/javascript; charset=utf-8";
    "/js/media.js" => "js/media.js", "application/javascript; charset=utf-8";
    "/js/merge.js" => "js/merge.js", "application/javascript; charset=utf-8";
    "/js/sidebar.js" => "js/sidebar.js", "application/javascript; charset=utf-8";
    "/js/state.js" => "js/state.js", "application/javascript; charset=utf-8";
    "/js/status.js" => "js/status.js", "application/javascript; charset=utf-8";
    "/js/theme.js" => "js/theme.js", "application/javascript; charset=utf-8";
    "/js/toast.js" => "js/toast.js", "application/javascript; charset=utf-8";
    "/js/zoom.js" => "js/zoom.js", "application/javascript; charset=utf-8";
};
