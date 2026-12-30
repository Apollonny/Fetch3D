#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod binz;
mod blender;
mod bridge;
mod browser;
mod cgtrader;
mod config;
mod convert;
mod embed_view;
mod fab;
mod halftone_bg;
mod jobs;
mod mcp;
mod mview;
mod net;
mod sketchfab;
mod store;
mod unscramble;

struct ProbeApp {
    session: browser::BrowserSession,
    url: String,
    started: bool,
    /// `--probe-fetch`: run the real `jobs::spawn_fetch` job instead of a bare fetch.
    via_jobs: bool,
    rx: Option<std::sync::mpsc::Receiver<jobs::Event>>,
}

impl eframe::App for ProbeApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let mut lines: Vec<String> = Vec::new();
        {
            let mut sink = |m: String| lines.push(m);
            self.session.service(frame, &mut sink);
        }
        for line in lines {
            println!("[browser] {line}");
        }
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    jobs::Event::Log(l) => println!("[job] {l}"),
                    jobs::Event::Progress(p) => println!("[job] progress {:.0}%", p * 100.0),
                    jobs::Event::Info(i) => println!("[job] INFO {} by {}", i.name, i.author),
                    jobs::Event::Failed(e) => println!("[job] FAILED {e}"),
                    jobs::Event::Done(m) => println!("[job] DONE {m}"),
                    jobs::Event::InfoFetched => println!("[job] info fetched"),
                    other => println!("[job] {other:?}"),
                }
            }
        }
        if !self.started {
            self.started = true;
            let url = self.url.clone();
            if self.via_jobs {
                let (tx, rx) = std::sync::mpsc::channel();
                self.rx = Some(rx);
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                jobs::spawn_fetch(ui.ctx().clone(), tx, url, cancel);
            } else {
            std::thread::spawn(move || {
                let agent = net::agent();
                let mut log = |m: String| println!("[fetch] {m}");
                let started = std::time::Instant::now();
                match browser::fetch_page(&agent, &url, &mut log) {
                    Ok(page) => println!(
                        "RESULT ok in {:?} — {} bytes, title={:?}",
                        started.elapsed(),
                        page.html.len(),
                        page.title
                    ),
                    Err(e) => println!("RESULT err in {:?} — {e}", started.elapsed()),
                }
                });
            }
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn probe_browser(url: String) -> eframe::Result {
    let via_jobs = std::env::args().any(|a| a == "--probe-fetch");
    println!("[probe] target: {url} (via jobs: {via_jobs})");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([420.0, 200.0])
            .with_title("Fetch3D browser probe"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Fetch3D probe",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(ProbeApp {
                session: browser::BrowserSession::default(),
                url,
                started: false,
                via_jobs,
                rx: None,
            }))
        }),
    )
}

/// Give WebView2 a profile folder this app owns.
///
/// By default every build keeps its profile next to the exe
/// (`<exe>.WebView2`), so a running/leftover instance of another build locks the
/// folder and every environment creation fails with `0x800700AA`. One controlled
/// path under `%APPDATA%\Fetch3D` keeps the stealth session and the preview
/// viewer on the same, known profile.
fn prepare_webview_profile() {
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some() {
        return;
    }
    let dir = config::app_data_dir().join("webview");
    if std::fs::create_dir_all(&dir).is_ok() {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &dir);
    }
}

fn main() -> eframe::Result {
    prepare_webview_profile();
    // Headless pipeline check: `fetch3d --cli <sketchfab-url>` runs the whole
    // download/convert path with console logging and exits 0/1.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--decode-jpeg") {
        use std::io::{Read, Write};
        let mut buf = Vec::new();
        if std::io::stdin().read_to_end(&mut buf).is_err() {
            std::process::exit(1);
        }
        let Ok(img) = image::load_from_memory_with_format(&buf, image::ImageFormat::Jpeg) else {
            std::process::exit(2);
        };
        let rgba = img.to_rgba8();
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        let ok = out.write_all(&rgba.width().to_le_bytes()).is_ok()
            && out.write_all(&rgba.height().to_le_bytes()).is_ok()
            && out.write_all(rgba.as_raw()).is_ok()
            && out.flush().is_ok();
        std::process::exit(if ok { 0 } else { 3 });
    }
    if args.iter().any(|a| a == "--fab-tex-batch") {
        std::process::exit(fab::run_fab_tex_batch());
    }
    if args.iter().any(|a| a == "--mcp") {
        mcp::run_stdio();
    }
    // Self-test lane: `--probe-browser <url>` drives the stealth WebView2 exactly
    // like the app does and prints the lifecycle to stdout (needs a window).
    if let Some(pos) = args.iter().position(|a| a == "--probe-browser") {
        let url = args[pos + 1..]
            .iter()
            .find(|a| !a.starts_with("--"))
            .cloned()
            .unwrap_or_default();
        return probe_browser(url);
    }
    if let Some(pos) = args.iter().position(|a| a == "--cli") {
        let url = args.get(pos + 1).cloned().unwrap_or_default();
        let cfg = config::AppConfig::load();
        let agent = net::agent();
        let mut emit = |ev: jobs::Event| match ev {
            jobs::Event::Log(line) => println!("{line}"),
            jobs::Event::Progress(p) => println!("[progress {:.0}%]", p * 100.0),
            jobs::Event::Phase(phase) => println!("[phase {phase:?}]"),
            jobs::Event::Info(info) => {
                println!("INFO {} by {} ({} faces)", info.name, info.author, info.face_count)
            }
            jobs::Event::Done(msg) => println!("DONE: {msg}"),
            jobs::Event::Failed(msg) => println!("FAILED: {msg}"),
            other => println!("{other:?}"),
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        match jobs::process_url(&agent, &cfg, &url, &mut emit, &cancel) {
            Ok(msg) => {
                println!("OK: {msg}");
                std::process::exit(0);
            }
            Err(msg) => {
                println!("ERROR: {msg}");
                std::process::exit(1);
            }
        }
    }

    let icon = image::load_from_memory(include_bytes!("../assets/logo.png"))
        .ok()
        .map(|img| {
            let rgba = img.to_rgba8();
            egui::IconData {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            }
        });
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 860.0])
        .with_min_inner_size([1040.0, 680.0])
        .with_title("Fetch3D | Model Hub v1.0");
    if let Some(icon) = icon {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Fetch3D",
        options,
        Box::new(|cc| Ok(Box::new(app::Fetch3DApp::new(cc)))),
    )
}
