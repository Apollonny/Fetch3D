use crate::browser::BrowserSession;
use crate::config::{self, AppConfig};
use crate::embed_view::EmbedView;
use crate::halftone_bg::HalftoneBg;
use crate::jobs::{self, Event, Phase};
use crate::sketchfab::ModelInfo;
use crate::store::{StoreCategory, StoreItem, StoreQuery, StoreSort, StoreSource};
use std::collections::{HashMap, HashSet};
use egui::{
    pos2, vec2, Align, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Layout, Margin,
    Rect, Response, RichText, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui,
};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

// --- XSWARE obsidian-teal palette with cyan halftone marbling ---
const BG_WINDOW: Color32 = Color32::from_rgb(4, 10, 13);
const BG_PANEL: Color32 = Color32::from_rgba_premultiplied(6, 17, 23, 212);
const BG_CARD: Color32 = Color32::from_rgba_premultiplied(8, 20, 27, 225);
const BG_INPUT: Color32 = Color32::from_rgb(5, 13, 18);
const BG_TERMINAL: Color32 = Color32::from_rgba_premultiplied(4, 11, 15, 228);
const BG_VIEWPORT: Color32 = Color32::from_rgb(4, 10, 13);

const BORDER: Color32 = Color32::from_rgb(26, 52, 64);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(16, 35, 44);

const ACCENT: Color32 = Color32::from_rgb(0, 212, 236);
const ACCENT_HOVER: Color32 = Color32::from_rgb(125, 249, 255);
const ACCENT_INK: Color32 = Color32::from_rgb(0, 22, 28);
const ACCENT_ACTIVE_BG: Color32 = Color32::from_rgb(8, 44, 54);
const ACCENT_BORDER: Color32 = Color32::from_rgb(0, 229, 255);

const TEXT_PRIMARY: Color32 = Color32::from_rgb(240, 248, 250);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(156, 184, 194);
const TEXT_MUTED: Color32 = Color32::from_rgb(96, 126, 138);

const OK_GREEN: Color32 = Color32::from_rgb(94, 233, 181);
const WARN_AMBER: Color32 = Color32::from_rgb(255, 194, 74);
const ERR_RED: Color32 = Color32::from_rgb(255, 93, 93);

const FORMAT_GRID: [(&str, &str); 5] = [
    ("fbx", "FBX"),
    ("obj", "OBJ"),
    ("glb", "GLB"),
    ("gltf", "GLTF"),
    ("blend", "BLENDER"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobState {
    Idle,
    FetchingInfo,
    Downloading,
    Converting,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    fn is_busy(self) -> bool {
        matches!(
            self,
            Self::FetchingInfo | Self::Downloading | Self::Converting | Self::Cancelling
        )
    }

    fn from_phase(phase: Phase) -> Self {
        match phase {
            Phase::FetchingInfo => Self::FetchingInfo,
            Phase::Downloading => Self::Downloading,
            Phase::Converting => Self::Converting,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::FetchingInfo => "Fetching",
            Self::Downloading => "Downloading",
            Self::Converting => "Converting",
            Self::Cancelling => "Cancelling",
            Self::Succeeded => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Idle | Self::Succeeded => OK_GREEN,
            Self::FetchingInfo | Self::Downloading | Self::Converting | Self::Cancelling => {
                WARN_AMBER
            }
            Self::Failed => ERR_RED,
            Self::Cancelled => TEXT_SECONDARY,
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum NavTab {
    Hub,
    Store,
    Settings,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum ConsoleTab {
    Terminal,
    Errors,
}

#[derive(Clone, Copy)]
enum IconKind {
    Cube,
    Store,
    Settings,
    Textures,
    Vertices,
    Polygons,
    Animations,
    Materials,
    Unscramble,
    Download,
    Check,
}

struct BatchRow {
    url: String,
    ok: bool,
}

struct LogEntry {
    time: String,
    text: String,
}

pub struct Fetch3DApp {
    cfg: AppConfig,
    nav: NavTab,
    console_tab: ConsoleTab,
    console_open: bool,
    embed: EmbedView,
    embed_error: Option<String>,
    /// Hidden WebView2 that fetches WAF-protected pages (CGTrader) off-thread.
    browser: BrowserSession,
    halftone: HalftoneBg,
    viewport_rect: Option<Rect>,
    url: String,
    batch_enabled: bool,
    desc_expanded: bool,
    batch_text: String,
    auto_advance_queue: bool,
    info: Option<ModelInfo>,
    thumb_url: String,
    thumb_tex: Option<TextureHandle>,
    logo_tex: Option<TextureHandle>,
    discord_tex: Option<TextureHandle>,
    log: Vec<LogEntry>,
    progress: f32,
    job_state: JobState,
    cancel_token: Option<jobs::CancelToken>,
    status: String,
    results: Vec<BatchRow>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    ok_count: usize,
    fail_count: usize,
    last_folder: Option<String>,
    cfg_msg: String,
    warning_popup: Option<(String, String)>,
    mcp_pids: std::sync::Arc<std::sync::Mutex<Vec<u32>>>,
    mcp_poll_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mcp_last_poll: Option<std::time::Instant>,
    selected_viewer_idx: usize,
    download_all_viewers: bool,
    // Store browser state
    store_query: String,
    store_source: StoreSource,
    store_category: StoreCategory,
    store_sort: StoreSort,
    store_only_3d: bool,
    store_animated_only: bool,
    store_max_faces: Option<u64>,
    store_items: Vec<StoreItem>,
    store_notes: Vec<String>,
    store_loading: bool,
    store_page: u32,
    store_sf_cursor: Option<String>,
    store_fab_cursor: Option<String>,
    store_cgt_has_more: bool,
    store_thumbs: HashMap<String, TextureHandle>,
    store_thumbs_pending: HashSet<String>,
    store_cancel: Option<jobs::CancelToken>,
    store_searched: bool,
    store_last_autoload_count: usize,
}

impl Fetch3DApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_studio_theme(&cc.egui_ctx);

        let (tx, rx) = mpsc::channel();
        let cfg = AppConfig::load();
        let logo_tex = load_embedded_tex(&cc.egui_ctx, "fetch3d_logo", include_bytes!("../assets/logo.png"));
        let discord_tex = load_embedded_tex(&cc.egui_ctx, "fetch3d_discord", include_bytes!("../assets/discord.png"));
        let mut app = Self {
            cfg,
            nav: NavTab::Hub,
            console_tab: ConsoleTab::Terminal,
            console_open: true,
            embed: EmbedView::default(),
            embed_error: None,
            browser: BrowserSession::default(),
            halftone: HalftoneBg::default(),
            viewport_rect: None,
            url: String::new(),
            batch_enabled: false,
            desc_expanded: false,
            batch_text: String::new(),
            auto_advance_queue: false,
            info: None,
            thumb_url: String::new(),
            thumb_tex: None,
            logo_tex,
            discord_tex,
            log: Vec::new(),
            progress: 0.0,
            job_state: JobState::Idle,
            cancel_token: None,
            status: "Ready".into(),
            results: Vec::new(),
            tx,
            rx,
            ok_count: 0,
            fail_count: 0,
            last_folder: None,
            cfg_msg: String::new(),
            warning_popup: None,
            mcp_pids: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            mcp_poll_busy: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            mcp_last_poll: None,
            selected_viewer_idx: 0,
            download_all_viewers: false,
            store_query: String::new(),
            store_source: StoreSource::All,
            store_category: StoreCategory::All,
            store_sort: StoreSort::Relevance,
            store_only_3d: true,
            store_animated_only: false,
            store_max_faces: None,
            store_items: Vec::new(),
            store_notes: Vec::new(),
            store_loading: false,
            store_page: 1,
            store_sf_cursor: None,
            store_fab_cursor: None,
            store_cgt_has_more: false,
            store_thumbs: HashMap::new(),
            store_thumbs_pending: HashSet::new(),
            store_cancel: None,
            store_searched: false,
            store_last_autoload_count: 0,
        };
        crate::bridge::start();
        crate::bridge::set_repaint_ctx(cc.egui_ctx.clone());
        app.push_log(format!(
            "System: Fetch3D ready | osgconv: {} | blender: {}",
            if app.cfg.osgconv_path.is_empty() {
                "not set"
            } else {
                &app.cfg.osgconv_path
            },
            if app.cfg.blender_path.is_empty() {
                "not set"
            } else {
                &app.cfg.blender_path
            },
        ));
        app
    }

    fn push_log(&mut self, text: String) {
        self.log.push(LogEntry {
            time: timestamp_now(),
            text,
        });
        if self.log.len() > 500 {
            let drop = self.log.len() - 500;
            self.log.drain(0..drop);
        }
    }

    fn start_job(&mut self, state: JobState) -> jobs::CancelToken {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel_token = Some(cancel.clone());
        self.job_state = state;
        cancel
    }

    fn request_cancel(&mut self) {
        if !self.job_state.is_busy() || self.job_state == JobState::Cancelling {
            return;
        }
        if let Some(cancel) = &self.cancel_token {
            cancel.store(true, Ordering::Relaxed);
            self.job_state = JobState::Cancelling;
            self.status = "Cancelling after current step...".into();
        }
    }

    fn cancellation_requested(&self) -> bool {
        self.cancel_token
            .as_ref()
            .map(|cancel| cancel.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    fn finish_cancelled(&mut self) {
        self.job_state = JobState::Cancelled;
        self.cancel_token = None;
        self.auto_advance_queue = false;
        self.status = "Cancelled".into();
        self.push_log("System: Job cancelled by user (partial folder cleaned up if newly created)".into());
    }

    fn enqueue_url(&mut self, raw_url: &str) -> bool {
        let normalized = jobs::normalize_input(raw_url);
        if normalized.is_empty() {
            return false;
        }
        let existing = self.batch_urls();
        if existing.iter().any(|u| u == &normalized) {
            self.status = "Already in queue".into();
            return false;
        }
        if !self.batch_text.is_empty() && !self.batch_text.ends_with('\n') {
            self.batch_text.push('\n');
        }
        self.batch_text.push_str(&normalized);
        self.batch_text.push('\n');
        self.batch_enabled = true;
        self.auto_advance_queue = true;
        let count = existing.len() + 1;
        self.status = format!("Queued next ({count} in queue)");
        self.push_log(format!("Queue: Added #{count} -> {normalized}"));
        true
    }

    fn remove_queued_index(&mut self, idx: usize) {
        let mut urls = self.batch_urls();
        if idx < urls.len() {
            let removed = urls.remove(idx);
            self.batch_text = if urls.is_empty() {
                String::new()
            } else {
                format!("{}\n", urls.join("\n"))
            };
            if urls.is_empty() {
                self.auto_advance_queue = false;
            }
            self.push_log(format!("Queue: Removed {removed}"));
        }
    }

    fn clear_queue(&mut self) {
        self.batch_text.clear();
        self.auto_advance_queue = false;
        self.results.clear();
        self.push_log("Queue: Cleared".into());
    }

    fn start_next_queued(&mut self, ctx: &egui::Context) -> bool {
        if !self.auto_advance_queue {
            return false;
        }
        let mut urls = self.batch_urls();
        if urls.is_empty() {
            self.auto_advance_queue = false;
            return false;
        }
        let next = urls.remove(0);
        self.batch_text = if urls.is_empty() {
            String::new()
        } else {
            format!("{}\n", urls.join("\n"))
        };
        if urls.is_empty() {
            self.auto_advance_queue = false;
        }
        self.push_log(format!("Queue: Starting next -> {next} ({} left)", urls.len()));
        self.url = next;
        self.trigger_download(ctx);
        true
    }

    fn trigger_fetch(&mut self, ctx: &egui::Context) {
        if self.job_state.is_busy() || self.url.trim().is_empty() {
            return;
        }
        // Bare model ids and scheme-less CGTrader paths become real URLs.
        self.url = jobs::normalize_input(&self.url);
        self.progress = 0.0;
        self.status = "Fetching model info...".into();
        self.last_folder = None;
        self.info = None;
        self.thumb_tex = None;
        self.thumb_url.clear();
        self.embed_error = None;
        self.desc_expanded = false;
        self.selected_viewer_idx = 0;
        self.download_all_viewers = false;
        self.embed.clear_url();
        let cancel = self.start_job(JobState::FetchingInfo);
        jobs::spawn_fetch(ctx.clone(), self.tx.clone(), self.url.clone(), cancel);
    }

    fn trigger_download(&mut self, ctx: &egui::Context) {
        if self.job_state.is_busy() || self.url.trim().is_empty() {
            return;
        }
        let target_url = jobs::normalize_input(&self.url);
        self.url = target_url.clone();
        let same_model = self
            .info
            .as_ref()
            .map(|i| i.source_url.trim() == target_url)
            .unwrap_or(false);
        let multi_viewers = if same_model {
            self.info
                .as_ref()
                .filter(|i| i.viewer_urls.len() > 1)
                .map(|i| i.viewer_urls.clone())
        } else {
            None
        };
        self.progress = 0.0;
        self.status = "Starting download...".into();
        self.last_folder = None;
        if !same_model {
            self.info = None;
            self.thumb_tex = None;
            self.thumb_url.clear();
            self.selected_viewer_idx = 0;
            self.download_all_viewers = false;
            self.embed.clear_url();
        }
        let cancel = self.start_job(JobState::Downloading);
        if let Some(viewers) = multi_viewers {
            if self.download_all_viewers {
                self.results.clear();
                self.status = format!("Downloading all {} viewers...", viewers.len());
                jobs::spawn_batch(ctx.clone(), self.tx.clone(), self.cfg.clone(), viewers, cancel);
            } else {
                let chosen = viewers
                    .get(self.selected_viewer_idx)
                    .cloned()
                    .unwrap_or(target_url);
                jobs::spawn_download(ctx.clone(), self.tx.clone(), self.cfg.clone(), chosen, cancel);
            }
        } else {
            jobs::spawn_download(
                ctx.clone(),
                self.tx.clone(),
                self.cfg.clone(),
                target_url,
                cancel,
            );
        }
    }

    fn trigger_batch(&mut self, ctx: &egui::Context) {
        let urls = self.batch_urls();
        if self.job_state.is_busy() || urls.is_empty() {
            return;
        }
        self.results.clear();
        self.progress = 0.0;
        self.status = format!("Batch running ({} URLs)", urls.len());
        self.last_folder = None;
        let cancel = self.start_job(JobState::Downloading);
        jobs::spawn_batch(ctx.clone(), self.tx.clone(), self.cfg.clone(), urls, cancel);
    }

    fn batch_urls(&self) -> Vec<String> {
        self.batch_text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        for line in crate::bridge::drain_logs() {
            self.push_log(line);
        }
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Log(line) => self.push_log(line),
                Event::Phase(phase) => {
                    if self.job_state != JobState::Cancelling {
                        self.job_state = JobState::from_phase(phase);
                        self.status = match phase {
                            Phase::FetchingInfo => "Fetching model info...".into(),
                            Phase::Downloading => "Downloading model files...".into(),
                            Phase::Converting => "Converting model...".into(),
                        };
                    }
                }
                Event::Progress(p) => self.progress = p.clamp(0.0, 1.0),
                Event::Info(info) => {
                    if info.uid.starts_with("mview-") {
                        self.thumb_url = info.source_url.clone();
                    } else if !info.thumbnail_url.is_empty() && info.thumbnail_url != self.thumb_url {
                        self.thumb_url = info.thumbnail_url.clone();
                        jobs::spawn_thumbnail(
                            ctx.clone(),
                            self.tx.clone(),
                            info.thumbnail_url.clone(),
                        );
                    }
                    self.embed_error = None;
                    self.info = Some(info);
                }
                Event::Thumbnail {
                    url,
                    width,
                    height,
                    rgba,
                } => {
                    if url == self.thumb_url && rgba.len() == width * height * 4 {
                        let image = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                        self.thumb_tex = Some(ctx.load_texture(
                            format!("thumb-{url}"),
                            image,
                            TextureOptions::LINEAR,
                        ));
                    }
                }
                Event::PathPicked { target, path } => {
                    match target {
                        "output" => self.cfg.output_path = path,
                        "blender" => self.cfg.blender_path = path,
                        _ => {}
                    }
                    let _ = self.cfg.save();
                }
                Event::InfoFetched => {
                    if self.cancellation_requested() {
                        self.finish_cancelled();
                    } else {
                        self.job_state = JobState::Succeeded;
                        self.cancel_token = None;
                        self.progress = 1.0;
                        self.status = "Model info ready".into();
                    }
                }
                Event::Done(message) => {
                    if self.cancellation_requested() {
                        self.finish_cancelled();
                    } else {
                        self.job_state = JobState::Succeeded;
                        self.cancel_token = None;
                        self.progress = 1.0;
                        self.status = "Done".into();
                        self.ok_count += 1;
                        if let Some(folder) = jobs::extract_done_folder(&message) {
                            self.last_folder = Some(folder);
                        }
                        self.push_log(format!("System: Saved at: {message}"));
                        self.start_next_queued(ctx);
                    }
                }
                Event::Failed(message) => {
                    if self.cancellation_requested() {
                        self.finish_cancelled();
                    } else {
                        self.job_state = JobState::Failed;
                        self.cancel_token = None;
                        self.status = format!("Failed: {message}");
                        self.fail_count += 1;
                        self.push_log(format!("FAILED: {message}"));
                        if message.contains("no Marmoset (.mview) viewer")
                            || message.contains("no viewer models found")
                        {
                            self.warning_popup = Some((
                                "No 3D Viewer Available".into(),
                                "This CGTrader model does not have a Marmoset (.mview) 3D viewer, so it cannot be fetched or downloaded.".into(),
                            ));
                        } else if message.contains("no 3D preview on this Fab listing") {
                            self.warning_popup = Some((
                                "No 3D Preview Available".into(),
                                "This Fab listing does not expose a WebGL2 3D preview viewer, so it cannot be fetched or downloaded.".into(),
                            ));
                        }
                        self.start_next_queued(ctx);
                    }
                }
                Event::Cancelled => self.finish_cancelled(),
                Event::BatchItem {
                    url, ok, message, ..
                } => {
                    if ok {
                        self.ok_count += 1;
                    } else {
                        self.fail_count += 1;
                    }
                    self.push_log(format!(
                        "{} {url} — {message}",
                        if ok { "OK" } else { "ERR" }
                    ));
                    self.results.push(BatchRow { url, ok });
                }
                Event::BatchDone { ok, failed } => {
                    if self.cancellation_requested() {
                        self.finish_cancelled();
                    } else {
                        self.job_state = JobState::Succeeded;
                        self.cancel_token = None;
                        self.progress = 1.0;
                        self.status = format!("Batch done — {ok} ok, {failed} failed");
                        self.push_log(format!("Batch finished: {ok} ok, {failed} failed"));
                    }
                }
                Event::StoreBatch(batch) => {
                    match batch.source {
                        "sketchfab" => self.store_sf_cursor = batch.sf_cursor,
                        "fab" => self.store_fab_cursor = batch.fab_cursor,
                        "cgtrader" => self.store_cgt_has_more = batch.cgt_has_more,
                        _ => {}
                    }
                    let prefix = match batch.source {
                        "fab" => "Fab",
                        "cgtrader" => "CGTrader",
                        _ => "Sketchfab",
                    };
                    let existing: HashSet<String> =
                        self.store_items.iter().map(|i| i.url.clone()).collect();
                    for it in batch.items {
                        if !existing.contains(&it.url) {
                            self.store_items.push(it);
                        }
                    }
                    let note = if batch.note.contains(" err:") {
                        batch.note
                    } else {
                        let count = self.store_items.iter().filter(|i| i.source == batch.source).count();
                        let label = match batch.source {
                            "fab" if self.store_only_3d => "Fab (3D)",
                            "fab" => "Fab",
                            "cgtrader" if self.store_only_3d => "CGTrader (3D)",
                            "cgtrader" => "CGTrader",
                            _ => "Sketchfab",
                        };
                        format!("{label}: {count}")
                    };
                    self.store_notes.retain(|n| !n.starts_with(prefix));
                    self.store_notes.push(note);
                }
                Event::StoreDone => {
                    self.store_loading = false;
                    self.store_cancel = None;
                }
                Event::StoreThumb {
                    url,
                    width,
                    height,
                    rgba,
                } => {
                    self.store_thumbs_pending.remove(&url);
                    if self.store_thumbs.len() >= 1500 {
                        self.store_thumbs.clear();
                    }
                    let img = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    let tex = ctx.load_texture(
                        format!("store_thumb_{url}"),
                        img,
                        TextureOptions::LINEAR,
                    );
                    self.store_thumbs.insert(url, tex);
                }
            }
            ctx.request_repaint();
        }
    }

    fn top_nav_bar(&mut self, ui: &mut Ui) {
        Frame::new()
            .fill(BG_PANEL)
            .inner_margin(Margin::symmetric(14, 9))
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Brand emblem + Fetch3D wordmark
                    let (logo_r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                    if let Some(tex) = &self.logo_tex {
                        ui.painter().image(
                            tex.id(),
                            logo_r,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        draw_icon(ui.painter(), logo_r.center(), 18.0, IconKind::Cube, ACCENT_HOVER);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(
                            RichText::new("Fetch")
                                .strong()
                                .size(15.5)
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new("3D")
                                .strong()
                                .size(15.5)
                                .color(ACCENT_BORDER),
                        );
                    });

                    // Subtle vertical hairline divider
                    ui.add_space(10.0);
                    let (div_r, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
                    ui.painter()
                        .rect_filled(div_r, CornerRadius::ZERO, BORDER);
                    ui.add_space(10.0);

                    // Floating segmented nav capsule (XSWARE pill style)
                    Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::symmetric(4, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                for (tab, icon, label) in [
                                    (NavTab::Hub, IconKind::Cube, "Model Hub"),
                                    (NavTab::Store, IconKind::Store, "Store"),
                                    (NavTab::Settings, IconKind::Settings, "Settings"),
                                ] {
                                    if nav_pill(ui, icon, label, self.nav == tab).clicked() {
                                        self.nav = tab;
                                        if tab == NavTab::Store && !self.store_searched && !self.store_loading {
                                            self.trigger_store_search(ui.ctx(), false);
                                        }
                                    }
                                }
                                let (sep_r, _) = ui.allocate_exact_size(vec2(1.0, 14.0), Sense::hover());
                                ui.painter().rect_filled(sep_r, CornerRadius::ZERO, BORDER);
                                if discord_nav_pill(ui, self.discord_tex.as_ref())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(DISCORD_URL)
                                    .clicked()
                                {
                                    open_external_url(DISCORD_URL);
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        // Status pill
                        Frame::new()
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(11, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (dot_rect, _) =
                                        ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot_rect.center(),
                                        3.5,
                                        self.job_state.color(),
                                    );
                                    ui.label(
                                        RichText::new(self.job_state.label())
                                            .size(11.5)
                                            .color(self.job_state.color()),
                                    );
                                });
                            });

                        // Stats counter pill
                        Frame::new()
                            .fill(BG_INPUT)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    ui.label(
                                        RichText::new(format!("{} ok", self.ok_count))
                                            .size(11.0)
                                            .color(OK_GREEN),
                                    );
                                    ui.label(
                                        RichText::new("·")
                                            .size(11.0)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(format!("{} fail", self.fail_count))
                                            .size(11.0)
                                            .color(if self.fail_count > 0 {
                                                ERR_RED
                                            } else {
                                                TEXT_SECONDARY
                                            }),
                                    );
                                });
                            });

                        if self.job_state.is_busy() && self.job_state != JobState::Cancelling {
                            if secondary_button(ui, "Cancel", vec2(68.0, 28.0)).clicked() {
                                self.request_cancel();
                            }
                        }
                    });
                });
            });
    }

    fn url_bar(&mut self, ui: &mut Ui) {
        const BAR_H: f32 = 34.0;
        Frame::new()
            .fill(BG_WINDOW)
            .inner_margin(Margin::symmetric(14, 10))
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.set_min_height(BAR_H);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.spacing_mut().interact_size.y = BAR_H;
                    ui.label(
                        RichText::new("SOURCE URL:")
                            .size(11.5)
                            .strong()
                            .color(TEXT_SECONDARY),
                    );
                    let fetch_w = 84.0;
                    let input_w = (ui.available_width() - fetch_w - 10.0).max(160.0);
                    let hint = "Sketchfab / CGTrader / Fab URL or model id, or .mview path";
                    let resp = Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.add_sized(
                                vec2(input_w - 22.0, 18.0),
                                egui::TextEdit::singleline(&mut self.url)
                                    .frame(Frame::NONE)
                                    .text_color(TEXT_PRIMARY)
                                    .hint_text(RichText::new(hint).color(TEXT_MUTED)),
                            )
                        })
                        .inner;
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.trigger_fetch(ui.ctx());
                    }

                    let can_fetch = !self.job_state.is_busy() && !self.url.trim().is_empty();
                    if ui
                        .add_enabled_ui(can_fetch, |ui| {
                            secondary_button(ui, "Fetch", vec2(fetch_w, BAR_H))
                        })
                        .inner
                        .clicked()
                    {
                        self.trigger_fetch(ui.ctx());
                    }
                });
            });
    }

    fn left_sidebar(&mut self, ui: &mut Ui) {
        let mut add_current_to_batch = false;
        let mut remove_queue_idx: Option<usize> = None;
        let mut clear_queue = false;
        let mut start_batch = false;
        let mut start_download = false;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);

                // Model info card
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // Thumbnail box
                            let (thumb_rect, _) =
                                ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                            ui.painter()
                                .rect_filled(thumb_rect, CornerRadius::same(6), BG_INPUT);
                            if let Some(tex) = &self.thumb_tex {
                                ui.painter().image(
                                    tex.id(),
                                    thumb_rect,
                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                draw_icon(
                                    ui.painter(),
                                    thumb_rect.center(),
                                    18.0,
                                    IconKind::Cube,
                                    TEXT_MUTED,
                                );
                            }
                            ui.painter().rect_stroke(
                                thumb_rect,
                                CornerRadius::same(6),
                                Stroke::new(1.0, BORDER),
                                egui::StrokeKind::Inside,
                            );

                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                if let Some(info) = &self.info {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&info.name)
                                                .strong()
                                                .size(13.5)
                                                .color(TEXT_PRIMARY),
                                        )
                                        .wrap(),
                                    );
                                    let author = if info.author.is_empty() {
                                        "unknown"
                                    } else {
                                        &info.author
                                    };
                                    ui.label(
                                        RichText::new(format!("by {author}"))
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("No model loaded")
                                            .strong()
                                            .size(13.0)
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.label(
                                        RichText::new("Paste URL and click Fetch")
                                            .size(11.0)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                        });
                        ui.add_space(8.0);
                        Frame::new()
                            .fill(BG_INPUT)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        r.center(),
                                        11.0,
                                        IconKind::Cube,
                                        TEXT_SECONDARY,
                                    );
                                    ui.label(
                                        RichText::new("3D Model")
                                            .size(10.5)
                                            .color(TEXT_SECONDARY),
                                    );
                                });
                            });
                        if let Some(viewer_count) = self
                            .info
                            .as_ref()
                            .map(|i| i.viewer_urls.len())
                            .filter(|&n| n > 1)
                        {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                for idx in 0..viewer_count {
                                    let active = !self.download_all_viewers
                                        && self.selected_viewer_idx == idx;
                                    if format_chip(ui, &format!("V{}", idx + 1), active, vec2(32.0, 22.0)).clicked() {
                                        self.selected_viewer_idx = idx;
                                        self.download_all_viewers = false;
                                        self.embed_error = None;
                                    }
                                }
                                if format_chip(ui, "All", self.download_all_viewers, vec2(36.0, 22.0)).clicked() {
                                    self.download_all_viewers = !self.download_all_viewers;
                                }
                            });
                        }
                    });

                ui.add_space(6.0);

                // 2x2 Stats grid
                let (tex_n, vert_n, poly_n, anim_n) = if let Some(info) = &self.info {
                    (
                        format_count(info.texture_count),
                        format_count(info.vertex_count),
                        format_count(info.face_count),
                        format!("{} Clips", info.animation_count),
                    )
                } else {
                    ("—".into(), "—".into(), "—".into(), "—".into())
                };
                let gap = 6.0;
                let card_w = ((ui.available_width() - gap) * 0.5).max(90.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    stat_card(ui, card_w, IconKind::Textures, "Textures", &tex_n);
                    stat_card(ui, card_w, IconKind::Vertices, "Vertices", &vert_n);
                });
                ui.add_space(gap);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    stat_card(ui, card_w, IconKind::Polygons, "Polygons", &poly_n);
                    stat_card(ui, card_w, IconKind::Animations, "Animations", &anim_n);
                });

                ui.add_space(6.0);

                // Description card with compact truncation + Show more toggle
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let full_desc = self
                            .info
                            .as_ref()
                            .map(|i| i.description.trim())
                            .filter(|s| !s.is_empty());
                        if let Some(full) = full_desc {
                            const LIMIT: usize = 95;
                            let char_count = full.chars().count();
                            let needs_toggle = char_count > LIMIT;
                            let shown = if self.desc_expanded || !needs_toggle {
                                full.to_string()
                            } else {
                                let mut s: String = full.chars().take(LIMIT).collect();
                                s.push_str("...");
                                s
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shown).size(11.0).color(TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                            if needs_toggle {
                                ui.add_space(2.0);
                                let toggle_txt = if self.desc_expanded {
                                    "Show less"
                                } else {
                                    "Show more"
                                };
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(toggle_txt)
                                                .size(10.5)
                                                .strong()
                                                .color(ACCENT_BORDER),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    self.desc_expanded = !self.desc_expanded;
                                }
                            }
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Model description will appear after fetching.")
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                )
                                .wrap(),
                            );
                        }
                    });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // Download task list header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("DOWNLOAD TASK LIST")
                            .size(10.5)
                            .strong()
                            .color(TEXT_SECONDARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let batch_lbl = if self.batch_enabled {
                            "[BATCH: ON]"
                        } else {
                            "[BATCH: OFF]"
                        };
                        let batch_col = if self.batch_enabled {
                            ACCENT_HOVER
                        } else {
                            TEXT_MUTED
                        };
                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(batch_lbl).size(10.5).strong().color(batch_col),
                                )
                                .sense(Sense::click()),
                            )
                            .clicked()
                        {
                            self.batch_enabled = !self.batch_enabled;
                        }
                    });
                });
                ui.add_space(6.0);

                let urls = self.batch_urls();
                Frame::new()
                    .fill(BG_INPUT)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if urls.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Queue is empty.")
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                                if !self.url.trim().is_empty() {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("+ Add URL").clicked() {
                                            add_current_to_batch = true;
                                        }
                                    });
                                }
                            });
                        } else {
                            ScrollArea::vertical()
                                .id_salt("queue_scroll")
                                .max_height(132.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for (i, u) in urls.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("{}", i + 1))
                                                    .size(11.0)
                                                    .color(TEXT_MUTED),
                                            );
                                            let short = shorten_url(u, 20);
                                            ui.label(
                                                RichText::new(short)
                                                    .size(11.0)
                                                    .color(TEXT_SECONDARY),
                                            )
                                            .on_hover_text(u);
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if ui
                                                    .small_button("×")
                                                    .on_hover_text("Remove from queue")
                                                    .clicked()
                                                {
                                                    remove_queue_idx = Some(i);
                                                }
                                                let bar_w = 28.0;
                                                let (rect, _) = ui.allocate_exact_size(
                                                    vec2(bar_w, 4.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    rect,
                                                    CornerRadius::same(2),
                                                    BORDER,
                                                );
                                                let fill_frac = self
                                                    .results
                                                    .iter()
                                                    .find(|r| &r.url == u)
                                                    .map(|_| 1.0)
                                                    .unwrap_or(
                                                        if i == self.results.len()
                                                            && self.job_state.is_busy()
                                                        {
                                                            self.progress
                                                        } else {
                                                            0.0
                                                        },
                                                    );
                                                if fill_frac > 0.0 {
                                                    let fill_col = self
                                                        .results
                                                        .iter()
                                                        .find(|r| &r.url == u)
                                                        .map(|r| if r.ok { OK_GREEN } else { ERR_RED })
                                                        .unwrap_or(ACCENT);
                                                    let fill_rect = Rect::from_min_size(
                                                        rect.min,
                                                        vec2(rect.width() * fill_frac, rect.height()),
                                                    );
                                                    ui.painter().rect_filled(
                                                        fill_rect,
                                                        CornerRadius::same(2),
                                                        fill_col,
                                                    );
                                                }
                                            });
                                        });
                                    }
                                });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let cur_norm = jobs::normalize_input(&self.url);
                                if !cur_norm.is_empty() && !urls.iter().any(|x| x == &cur_norm) {
                                    if ui.small_button("+ Add current").clicked() {
                                        add_current_to_batch = true;
                                    }
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button("Clear").clicked() {
                                        clear_queue = true;
                                    }
                                    ui.label(
                                        RichText::new(format!("{} queued", urls.len()))
                                            .size(10.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                        }
                    });

                ui.add_space(6.0);
                let full_w = ui.available_width();
                let open_target = self
                    .last_folder
                    .as_deref()
                    .filter(|p| !p.trim().is_empty() && std::path::Path::new(p).exists())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let out = self.cfg.output_path.trim();
                        if !out.is_empty() {
                            out.to_string()
                        } else {
                            config::default_output_dir().to_string_lossy().into_owned()
                        }
                    });
                let open_resp = secondary_button(ui, "Open Model Folder", vec2(full_w, 30.0));
                if open_resp.clicked() {
                    open_folder(&open_target);
                }
                open_resp.on_hover_text(&open_target);

                ui.add_space(6.0);
                let can_batch = !self.job_state.is_busy() && !urls.is_empty();
                if ui
                    .add_enabled_ui(can_batch, |ui| {
                        secondary_button(ui, "Start Batch Download", vec2(full_w, 30.0))
                    })
                    .inner
                    .clicked()
                {
                    start_batch = true;
                }

                ui.add_space(6.0);
                if self.job_state.is_busy() {
                    let cancelling = self.job_state == JobState::Cancelling;
                    let label = if cancelling { "CANCELLING..." } else { "CANCEL DOWNLOAD" };
                    let clicked = ui
                        .add_enabled_ui(!cancelling, |ui| {
                            let resp = ui.add_sized(
                                vec2(full_w, 36.0),
                                egui::Button::new(
                                    RichText::new(label)
                                        .size(12.0)
                                        .strong()
                                        .color(if cancelling { TEXT_MUTED } else { Color32::WHITE }),
                                )
                                .fill(if cancelling {
                                    BG_CARD
                                } else {
                                    Color32::from_rgb(168, 42, 42)
                                })
                                .stroke(Stroke::new(1.0, ERR_RED))
                                .corner_radius(CornerRadius::same(8)),
                            );
                            resp
                        })
                        .inner
                        .clicked();
                    if clicked {
                        self.request_cancel();
                    }
                } else {
                    let can_dl = !self.url.trim().is_empty();
                    if ui
                        .add_enabled_ui(can_dl, |ui| {
                            primary_button(ui, "DOWNLOAD MODEL", vec2(full_w, 36.0))
                        })
                        .inner
                        .clicked()
                    {
                        start_download = true;
                    }
                }
            });

        if let Some(idx) = remove_queue_idx {
            self.remove_queued_index(idx);
        }
        if clear_queue {
            self.clear_queue();
        }
        if add_current_to_batch {
            let current = self.url.clone();
            self.enqueue_url(&current);
        }
        if start_batch {
            self.trigger_batch(ui.ctx());
        }
        if start_download {
            self.trigger_download(ui.ctx());
        }
    }

    fn right_sidebar(&mut self, ui: &mut Ui) {
        let mut dirty = false;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(2.0);

                // EXPORT FORMATS
                section_header(ui, "EXPORT FORMATS");
                ui.add_space(2.0);
                let gap = 5.0;
                let inner_w = (ui.available_width() - 4.0).max(180.0);
                let btn_w = ((inner_w - gap) * 0.5).max(80.0);
                for pair in FORMAT_GRID.chunks(2) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let chip_w = if pair.len() == 1 { inner_w } else { btn_w };
                        for (key, label) in pair {
                            let selected = self
                                .cfg
                                .formats
                                .iter()
                                .any(|f| f.eq_ignore_ascii_case(key));
                            if format_chip(ui, label, selected, vec2(chip_w, 23.0)).clicked() {
                                if selected {
                                    self.cfg.formats.retain(|f| !f.eq_ignore_ascii_case(key));
                                } else {
                                    self.cfg.formats.push((*key).to_string());
                                }
                                dirty = true;
                            }
                        }
                    });
                    ui.add_space(3.0);
                }

                if !crate::blender::is_available(&self.cfg.blender_path)
                    && (self.cfg.wants("blend") || self.cfg.wants("fbx"))
                {
                    ui.label(
                        RichText::new("FBX/BLEND need Blender — GLB/glTF/OBJ work without it")
                            .size(10.0)
                            .color(WARN_AMBER),
                    );
                    ui.add_space(2.0);
                }

                ui.add_space(1.0);
                ui.separator();
                ui.add_space(2.0);

                // CONFIGURATION
                section_header(ui, "CONFIGURATION");
                ui.add_space(2.0);
                dirty |= config_toggle_row(
                    ui,
                    IconKind::Textures,
                    "Include Textures",
                    &mut self.cfg.include_textures,
                );
                dirty |= config_toggle_row(
                    ui,
                    IconKind::Animations,
                    "Include Animations",
                    &mut self.cfg.include_animations,
                );
                dirty |= config_toggle_row(
                    ui,
                    IconKind::Materials,
                    "Include Materials",
                    &mut self.cfg.include_materials,
                );
                dirty |= config_toggle_row(
                    ui,
                    IconKind::Unscramble,
                    "Unscramble Textures",
                    &mut self.cfg.unscramble_textures,
                );

                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // PATHS & DIRECTORIES
                section_header(ui, "PATHS & DIRECTORIES");
                ui.add_space(2.0);

                if path_row(ui, "Output Path", &mut self.cfg.output_path) {
                    jobs::spawn_browse_folder(
                        ui.ctx().clone(),
                        self.tx.clone(),
                        "output",
                        self.cfg.output_path.clone(),
                    );
                }
                ui.add_space(2.0);
                if path_row(ui, "Blender Path", &mut self.cfg.blender_path) {
                    jobs::spawn_browse_file(
                        ui.ctx().clone(),
                        self.tx.clone(),
                        "blender",
                        "Blender (blender.exe)|blender.exe|All files (*.*)|*.*",
                        self.cfg.blender_path.clone(),
                    );
                }
                ui.add_space(4.0);
                let detect_w = (ui.available_width() - 4.0).max(120.0);
                if secondary_button(ui, "Auto-detect Paths", vec2(detect_w, 24.0)).clicked() {
                    if self.cfg.output_path.trim().is_empty() {
                        self.cfg.output_path = config::default_output_dir()
                            .to_string_lossy()
                            .into_owned();
                    }
                    if let Some(p) = config::detect_blender() {
                        self.cfg.blender_path = p;
                    }
                    if let Some(p) = config::detect_osgconv() {
                        self.cfg.osgconv_path = p;
                    }
                    dirty = true;
                }
            });

        if dirty {
            let _ = self.cfg.save();
        }
    }

    fn viewport_stage(&mut self, ui: &mut Ui) {
        self.viewport_rect = None;
        let has_live_viewer = self
            .info
            .as_ref()
            .map(|i| {
                i.uid.len() == 32
                    || ((i.uid.starts_with("cgt-") || i.uid.starts_with("fab-"))
                        && !i.osgjs_url.is_empty())
            })
            .unwrap_or(false);

        let avail = ui.available_size();
        let (stage_rect, _) = ui.allocate_exact_size(avail, Sense::hover());
        let painter = ui.painter_at(stage_rect);

        // Subtle translucent glass backdrop so the single full-window halftone shines through
        let stage_fill = if has_live_viewer && self.embed_error.is_none() {
            BG_VIEWPORT
        } else {
            Color32::from_rgba_unmultiplied(4, 10, 13, 60)
        };
        painter.rect_filled(stage_rect, CornerRadius::same(10), stage_fill);

        if has_live_viewer && self.embed_error.is_none() {
            painter.text(
                stage_rect.center(),
                Align2::CENTER_CENTER,
                "Loading interactive 3D viewer...",
                FontId::proportional(13.0),
                TEXT_MUTED,
            );
            self.viewport_rect = Some(stage_rect.shrink(1.0));
        } else if let Some(err) = &self.embed_error {
            painter.text(
                stage_rect.center(),
                Align2::CENTER_CENTER,
                format!("Live 3D error: {err}"),
                FontId::proportional(12.5),
                ERR_RED,
            );
        } else if let Some(tex) = &self.thumb_tex {
            let max_r = stage_rect.shrink(28.0);
            let ts = tex.size_vec2();
            let scale = (max_r.width() / ts.x.max(1.0)).min(max_r.height() / ts.y.max(1.0));
            let fit_r = Rect::from_center_size(max_r.center(), ts * scale);
            painter.image(
                tex.id(),
                fit_r,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.text(
                pos2(stage_rect.center().x, stage_rect.bottom() - 14.0),
                Align2::CENTER_CENTER,
                "Marmoset .mview preview — click Download to convert to GLB / OBJ / BLEND / FBX",
                FontId::proportional(11.0),
                TEXT_SECONDARY,
            );
        } else {
            draw_empty_viewport(&painter, stage_rect.center());
        }

        painter.rect_stroke(
            stage_rect,
            CornerRadius::same(10),
            Stroke::new(1.0, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
    }

    fn trigger_store_search(&mut self, ctx: &egui::Context, append: bool) {
        let q_text = self.store_query.trim().to_string();
        if let Some(prev) = self.store_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        if !append {
            self.store_page = 1;
            self.store_sf_cursor = None;
            self.store_fab_cursor = None;
            self.store_cgt_has_more = false;
            self.store_items.clear();
            self.store_notes.clear();
            self.store_last_autoload_count = 0;
        } else {
            self.store_page += 1;
        }
        self.store_searched = true;
        self.store_loading = true;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.store_cancel = Some(cancel.clone());
        let query = StoreQuery {
            query: q_text,
            source: self.store_source,
            category: self.store_category,
            sort: self.store_sort,
            only_3d_preview: self.store_only_3d,
            animated_only: self.store_animated_only,
            max_faces: self.store_max_faces,
            page: self.store_page,
            sf_cursor: if append { self.store_sf_cursor.clone() } else { None },
            fab_cursor: if append { self.store_fab_cursor.clone() } else { None },
        };
        let cached_thumbs: HashSet<String> = self.store_thumbs.keys().cloned().collect();
        jobs::spawn_store_search(ctx.clone(), self.tx.clone(), query, cached_thumbs, cancel);
    }

    fn store_page(&mut self, ui: &mut Ui) {
        let mut run_search = false;
        let mut load_more = false;
        let mut open_preview: Option<String> = None;
        let mut start_download: Option<String> = None;

        // Symmetrical single-row marketplace filter bar (uniform 28px height & vertical midline)
        const CTRL_H: f32 = 28.0;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), CTRL_H),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.spacing_mut().interact_size.y = CTRL_H;
                ui.spacing_mut().button_padding = vec2(10.0, 0.0);
                ui.visuals_mut().widgets.inactive.corner_radius = CornerRadius::same(7);
                ui.visuals_mut().widgets.hovered.corner_radius = CornerRadius::same(7);
                ui.visuals_mut().widgets.active.corner_radius = CornerRadius::same(7);

                let filter_btn_bg = Color32::from_rgb(12, 23, 30);
                let pill_stroke = Stroke::new(1.0, BORDER);

                // Source dropdown
                egui::ComboBox::from_id_salt("store_src_cb")
                    .selected_text(RichText::new(format!("Source: {}", self.store_source.label())).size(11.5).color(TEXT_PRIMARY))
                    .width(120.0)
                    .height(CTRL_H * 6.0)
                    .show_ui(ui, |ui| {
                        for src in [StoreSource::All, StoreSource::Sketchfab, StoreSource::Fab, StoreSource::CgTrader] {
                            if ui.selectable_value(&mut self.store_source, src, src.label()).clicked() {
                                run_search = true;
                            }
                        }
                    });

                // Universal model category dropdown
                egui::ComboBox::from_id_salt("store_cat_cb")
                    .selected_text(RichText::new(format!("Type: {}", self.store_category.label())).size(11.5).color(TEXT_PRIMARY))
                    .width(124.0)
                    .height(CTRL_H * 10.0)
                    .show_ui(ui, |ui| {
                        for cat in StoreCategory::ALL {
                            if ui.selectable_value(&mut self.store_category, cat, cat.label()).clicked() {
                                run_search = true;
                            }
                        }
                    });

                // Toggle pills
                for (label, flag) in [
                    ("3D Preview", &mut self.store_only_3d),
                    ("Animated", &mut self.store_animated_only),
                ] {
                    let active = *flag;
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(label)
                                .size(11.5)
                                .color(if active { ACCENT_HOVER } else { TEXT_PRIMARY }),
                        )
                        .fill(if active { ACCENT_ACTIVE_BG } else { filter_btn_bg })
                        .stroke(if active { Stroke::new(1.0, ACCENT_BORDER) } else { pill_stroke })
                        .corner_radius(CornerRadius::same(7))
                        .min_size(vec2(0.0, CTRL_H)),
                    );
                    if resp.clicked() {
                        *flag = !*flag;
                        run_search = true;
                    }
                }

                // Max tris dropdown
                let tris_label = match self.store_max_faces {
                    None => "Polys: Any",
                    Some(10_000) => "Polys: ≤10k",
                    Some(50_000) => "Polys: ≤50k",
                    Some(150_000) => "Polys: ≤150k",
                    Some(_) => "Polys: Custom",
                };
                egui::ComboBox::from_id_salt("store_tris_cb")
                    .selected_text(RichText::new(tris_label).size(11.5).color(TEXT_PRIMARY))
                    .width(104.0)
                    .height(CTRL_H * 6.0)
                    .show_ui(ui, |ui| {
                        for (lbl, cap) in [("Any", None), ("≤ 10k", Some(10_000)), ("≤ 50k", Some(50_000)), ("≤ 150k", Some(150_000))] {
                            if ui.selectable_value(&mut self.store_max_faces, cap, lbl).clicked() {
                                run_search = true;
                            }
                        }
                    });

                // Right-aligned search + sort with exact shared midline
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.spacing_mut().interact_size.y = CTRL_H;
                    ui.spacing_mut().button_padding = vec2(10.0, 0.0);

                    egui::ComboBox::from_id_salt("store_sort_cb")
                        .selected_text(RichText::new(format!("Sort: {}", self.store_sort.label())).size(11.5).color(TEXT_PRIMARY))
                        .width(134.0)
                        .height(CTRL_H * 6.0)
                        .show_ui(ui, |ui| {
                            for s in [StoreSort::Relevance, StoreSort::Likes, StoreSort::Views, StoreSort::Recent] {
                                if ui.selectable_value(&mut self.store_sort, s, s.label()).clicked() {
                                    run_search = true;
                                }
                            }
                        });
                    if secondary_button(ui, "Search", vec2(68.0, CTRL_H)).clicked() {
                        run_search = true;
                    }
                    let input_w = (ui.available_width() - 8.0).clamp(120.0, 260.0);
                    let resp = Frame::new()
                        .fill(BG_INPUT)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.add_sized(
                                vec2(input_w - 22.0, 16.0),
                                egui::TextEdit::singleline(&mut self.store_query)
                                    .frame(Frame::NONE)
                                    .text_color(TEXT_PRIMARY)
                                    .hint_text(RichText::new("Search models...").color(TEXT_MUTED)),
                            )
                        })
                        .inner;
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        run_search = true;
                    }
                });
            },
        );

        // Subtle single-line status strip
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            if self.store_loading {
                ui.spinner();
                let txt = if self.store_notes.is_empty() {
                    "Loading 3D models...".to_string()
                } else {
                    format!("{}  ·  loading more...", self.store_notes.join("  ·  "))
                };
                ui.label(RichText::new(txt).size(11.0).color(TEXT_SECONDARY));
            } else if !self.store_notes.is_empty() {
                let has_err = self.store_notes.iter().any(|n| n.contains(" err:"));
                ui.label(
                    RichText::new(self.store_notes.join("  ·  "))
                        .size(11.0)
                        .color(if has_err { WARN_AMBER } else { TEXT_MUTED }),
                );
            } else {
                ui.label(
                    RichText::new("Showing interactive 3D preview models across supported marketplaces.")
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
            }
        });

        ui.add_space(8.0);

        if self.store_items.is_empty() && !self.store_loading {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(6, 17, 23, 120))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(10))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.30);
                        let (icon_r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                        draw_icon(ui.painter(), icon_r.center(), 28.0, IconKind::Store, ACCENT);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("No matching 3D models found")
                                .size(14.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Try clearing filters or selecting another source.")
                                .size(11.5)
                                .color(TEXT_SECONDARY),
                        );
                    });
                });
        } else {
            let scroll_out = ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let gap = 10.0;
                    let avail_w = ui.available_width();
                    // Dense 5-col pure-image gallery grid on wide windows, 3-4 cols on smaller.
                    let cols = ((avail_w + gap) / 236.0).floor().clamp(3.0, 5.0) as usize;
                    let card_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(176.0);
                    let card_h = (card_w * 0.5625).round().clamp(102.0, 148.0);

                    for row in self.store_items.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for item in row {
                                let (card_r, card_resp) =
                                    ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                                let card_resp = card_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let p = ui.painter_at(card_r);
                                let cr = CornerRadius::same(8);

                                // Full-bleed pure 16:9 image tile (cover-crop UV, zero extra footer).
                                p.rect_filled(card_r, cr, Color32::from_rgb(13, 25, 33));
                                if let Some(tex) = self.store_thumbs.get(&item.thumbnail_url) {
                                    let ts = tex.size_vec2();
                                    let img_aspect = (ts.x / ts.y.max(1.0)).max(0.01);
                                    let box_aspect = (card_r.width() / card_r.height().max(1.0)).max(0.01);
                                    let uv = if img_aspect > box_aspect {
                                        let keep = box_aspect / img_aspect;
                                        let pad = (1.0 - keep) * 0.5;
                                        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
                                    } else {
                                        let keep = img_aspect / box_aspect;
                                        let pad = (1.0 - keep) * 0.5;
                                        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
                                    };
                                    p.image(tex.id(), card_r, uv, Color32::WHITE);
                                } else {
                                    draw_icon(&p, card_r.center(), 20.0, IconKind::Cube, TEXT_MUTED);
                                }

                                // Top corner badges overlaid on image
                                let (src_lbl, src_col) = match item.source {
                                    "fab" => ("FAB", WARN_AMBER),
                                    "cgtrader" => ("CGT", Color32::from_rgb(138, 180, 255)),
                                    _ => ("SF", ACCENT_HOVER),
                                };
                                let sb = Rect::from_min_size(card_r.min + vec2(6.0, 6.0), vec2(28.0, 16.0));
                                p.rect_filled(sb, CornerRadius::same(4), Color32::from_rgba_unmultiplied(4, 10, 13, 215));
                                p.text(sb.center(), Align2::CENTER_CENTER, src_lbl, FontId::proportional(9.0), src_col);

                                if item.has_3d_preview {
                                    let b3 = Rect::from_min_size(
                                        pos2(card_r.right() - 29.0, card_r.top() + 6.0),
                                        vec2(23.0, 16.0),
                                    );
                                    p.rect_filled(b3, CornerRadius::same(4), Color32::from_rgba_unmultiplied(8, 44, 54, 228));
                                    p.text(b3.center(), Align2::CENTER_CENTER, "3D", FontId::proportional(9.0), OK_GREEN);
                                }
                                if item.animation_count > 0 {
                                    let right_edge = if item.has_3d_preview { card_r.right() - 33.0 } else { card_r.right() - 6.0 };
                                    let ba = Rect::from_min_size(
                                        pos2(right_edge - 32.0, card_r.top() + 6.0),
                                        vec2(32.0, 16.0),
                                    );
                                    p.rect_filled(ba, CornerRadius::same(4), Color32::from_rgba_unmultiplied(45, 34, 8, 228));
                                    p.text(ba.center(), Align2::CENTER_CENTER, "ANIM", FontId::proportional(8.5), WARN_AMBER);
                                }

                                // Check hover across whole tile so floating buttons only intercept while visible.
                                let hovered = ui.rect_contains_pointer(card_r);
                                let mut pv_clicked = false;
                                let mut dl_clicked = false;
                                if hovered {
                                    let pv_r = Rect::from_min_size(
                                        pos2(card_r.center().x - 68.0, card_r.center().y - 13.0),
                                        vec2(64.0, 26.0),
                                    );
                                    let dl_r = Rect::from_min_size(
                                        pos2(card_r.center().x + 4.0, card_r.center().y - 13.0),
                                        vec2(70.0, 26.0),
                                    );
                                    let pv_resp = ui
                                        .interact(pv_r, card_resp.id.with("pv"), Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let dl_resp = ui
                                        .interact(dl_r, card_resp.id.with("dl"), Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    pv_clicked = pv_resp.clicked();
                                    dl_clicked = dl_resp.clicked();

                                    p.rect_filled(card_r, cr, Color32::from_rgba_unmultiplied(4, 10, 13, 132));
                                    p.rect_filled(
                                        pv_r,
                                        CornerRadius::same(5),
                                        if pv_resp.hovered() {
                                            Color32::from_rgba_unmultiplied(24, 52, 64, 245)
                                        } else {
                                            Color32::from_rgba_unmultiplied(10, 26, 34, 235)
                                        },
                                    );
                                    p.rect_stroke(pv_r, CornerRadius::same(5), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
                                    p.text(pv_r.center(), Align2::CENTER_CENTER, "Preview", FontId::proportional(10.5), TEXT_PRIMARY);

                                    let already_queued = self
                                        .batch_text
                                        .lines()
                                        .any(|l| l.trim() == item.url.trim());
                                    let dl_lbl = if self.job_state.is_busy() {
                                        if already_queued { "Queued" } else { "+ Queue" }
                                    } else {
                                        "Download"
                                    };
                                    p.rect_filled(
                                        dl_r,
                                        CornerRadius::same(5),
                                        if already_queued && self.job_state.is_busy() {
                                            Color32::from_rgb(38, 66, 74)
                                        } else if dl_resp.hovered() {
                                            ACCENT_HOVER
                                        } else {
                                            ACCENT
                                        },
                                    );
                                    p.text(
                                        dl_r.center(),
                                        Align2::CENTER_CENTER,
                                        dl_lbl,
                                        FontId::proportional(10.5),
                                        if already_queued && self.job_state.is_busy() {
                                            TEXT_PRIMARY
                                        } else {
                                            ACCENT_INK
                                        },
                                    );
                                }

                                // Compact bottom overlay scrim with left-aligned title + price/stat
                                let scrim_h = 34.0;
                                let scrim_r = Rect::from_min_max(
                                    pos2(card_r.left(), card_r.bottom() - scrim_h),
                                    card_r.max,
                                );
                                p.rect_filled(
                                    scrim_r,
                                    CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 },
                                    Color32::from_rgba_unmultiplied(4, 10, 13, 192),
                                );
                                let max_chars = ((card_w - 64.0) / 6.3).max(8.0) as usize;
                                let short_title: String = if item.title.chars().count() > max_chars {
                                    format!("{}…", item.title.chars().take(max_chars.saturating_sub(1)).collect::<String>())
                                } else {
                                    item.title.clone()
                                };
                                p.text(
                                    pos2(card_r.left() + 8.0, scrim_r.top() + 10.0),
                                    Align2::LEFT_CENTER,
                                    short_title,
                                    FontId::proportional(11.2),
                                    TEXT_PRIMARY,
                                );
                                let sub = if let Some(rt) = item.rating {
                                    format!("★ {:.1} ({})", rt, item.rating_count)
                                } else if item.face_count > 0 {
                                    format!("{} tris", format_count(item.face_count))
                                } else if !item.author.is_empty() {
                                    item.author.clone()
                                } else {
                                    item.source.to_string()
                                };
                                p.text(
                                    pos2(card_r.left() + 8.0, scrim_r.top() + 23.5),
                                    Align2::LEFT_CENTER,
                                    sub,
                                    FontId::proportional(9.5),
                                    if item.rating.is_some() { WARN_AMBER } else { TEXT_SECONDARY },
                                );

                                if dl_clicked {
                                    start_download = Some(item.url.clone());
                                } else if pv_clicked || card_resp.clicked() {
                                    open_preview = Some(item.url.clone());
                                }

                                p.rect_stroke(
                                    card_r,
                                    cr,
                                    Stroke::new(
                                        1.0,
                                        if hovered { ACCENT_BORDER } else { BORDER_SUBTLE },
                                    ),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        });
                        ui.add_space(gap);
                    }

                    let has_more = self.store_sf_cursor.is_some()
                        || self.store_fab_cursor.is_some()
                        || self.store_cgt_has_more;
                    if self.store_loading && !self.store_items.is_empty() {
                        ui.add_space(6.0);
                        ui.vertical_centered(|ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Loading more 3D models...").size(11.0).color(TEXT_SECONDARY));
                            });
                        });
                        ui.add_space(10.0);
                    } else if has_more {
                        ui.add_space(12.0);
                    }
                });

            // Infinite scroll: prefetch the next batch when within 900px of the bottom.
            let has_more = self.store_sf_cursor.is_some()
                || self.store_fab_cursor.is_some()
                || self.store_cgt_has_more;
            let remaining = scroll_out.content_size.y - (scroll_out.state.clamped_offset().y + scroll_out.inner_rect.height());
            if has_more
                && !self.store_loading
                && !self.store_items.is_empty()
                && self.store_items.len() != self.store_last_autoload_count
                && remaining < 900.0
            {
                self.store_last_autoload_count = self.store_items.len();
                load_more = true;
            }
        }

        if run_search {
            self.trigger_store_search(ui.ctx(), false);
        } else if load_more {
            self.trigger_store_search(ui.ctx(), true);
        }
        if let Some(u) = open_preview {
            self.url = u;
            self.nav = NavTab::Hub;
            self.trigger_fetch(ui.ctx());
        } else if let Some(u) = start_download {
            if self.job_state.is_busy() {
                self.enqueue_url(&u);
            } else {
                self.url = u;
                self.nav = NavTab::Hub;
                self.trigger_download(ui.ctx());
            }
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Pipeline Settings")
                                .strong()
                                .size(16.0)
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(10.0);

                        if path_row(ui, "Output Folder", &mut self.cfg.output_path) {
                            jobs::spawn_browse_folder(
                                ui.ctx().clone(),
                                self.tx.clone(),
                                "output",
                                self.cfg.output_path.clone(),
                            );
                        }
                        ui.add_space(8.0);
                        if path_row(ui, "Blender Executable", &mut self.cfg.blender_path) {
                            jobs::spawn_browse_file(
                                ui.ctx().clone(),
                                self.tx.clone(),
                                "blender",
                                "Blender (blender.exe)|blender.exe|All files (*.*)|*.*",
                                self.cfg.blender_path.clone(),
                            );
                        }

                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, "Save Settings", vec2(140.0, 34.0)).clicked() {
                                match self.cfg.save() {
                                    Ok(()) => self.cfg_msg = "Settings saved.".into(),
                                    Err(e) => self.cfg_msg = format!("Save failed: {e}"),
                                }
                            }
                            if secondary_button(ui, "Auto-detect Tools", vec2(140.0, 34.0))
                                .clicked()
                            {
                                self.cfg.output_path = config::default_output_dir()
                                    .to_string_lossy()
                                    .into_owned();
                                let mut found = Vec::new();
                                let mut missing = Vec::new();
                                match config::detect_blender() {
                                    Some(p) => {
                                        self.cfg.blender_path = p;
                                        found.push("Blender");
                                    }
                                    None => missing.push("blender.exe"),
                                }
                                match config::detect_osgconv() {
                                    Some(p) => {
                                        self.cfg.osgconv_path = p;
                                        found.push("osgconv");
                                    }
                                    None => missing.push("osgconv.exe"),
                                }
                                self.cfg_msg = if missing.is_empty() {
                                    format!("Detected: {}", found.join(" + "))
                                } else {
                                    format!("Not found: {}", missing.join(", "))
                                };
                            }
                            if !self.cfg_msg.is_empty() {
                                ui.label(
                                    RichText::new(&self.cfg_msg)
                                        .size(12.0)
                                        .color(TEXT_SECONDARY),
                                );
                            }
                        });
                    });

                ui.add_space(12.0);

                // MCP Server integration card
                let needs_poll = self
                    .mcp_last_poll
                    .map(|t| t.elapsed() >= std::time::Duration::from_secs(4))
                    .unwrap_or(true);
                if needs_poll
                    && self
                        .mcp_poll_busy
                        .compare_exchange(
                            false,
                            true,
                            std::sync::atomic::Ordering::AcqRel,
                            std::sync::atomic::Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    self.mcp_last_poll = Some(std::time::Instant::now());
                    let slot = std::sync::Arc::clone(&self.mcp_pids);
                    let busy = std::sync::Arc::clone(&self.mcp_poll_busy);
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let pids = crate::mcp::find_running_mcp_pids();
                        if let Ok(mut guard) = slot.lock() {
                            *guard = pids;
                        }
                        busy.store(false, std::sync::atomic::Ordering::Release);
                        ctx.request_repaint();
                    });
                }
                let active_mcp_pids = self
                    .mcp_pids
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();

                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Enable Fetch3D as an MCP server")
                                    .strong()
                                    .size(15.0)
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if toggle_switch(ui, &mut self.cfg.mcp_enabled).clicked() {
                                    self.cfg.mcp_enabled = !self.cfg.mcp_enabled;
                                    match self.cfg.save() {
                                        Ok(()) => {
                                            self.cfg_msg = if self.cfg.mcp_enabled {
                                                "MCP server enabled.".into()
                                            } else {
                                                "MCP server disabled.".into()
                                            };
                                        }
                                        Err(e) => self.cfg_msg = format!("Save failed: {e}"),
                                    }
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let (dot_col, status_text) = if !self.cfg.mcp_enabled {
                                (WARN_AMBER, "Disabled in Settings".to_string())
                            } else if active_mcp_pids.is_empty() {
                                (TEXT_MUTED, "No client connected".to_string())
                            } else {
                                let list = active_mcp_pids
                                    .iter()
                                    .map(u32::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                let noun = if active_mcp_pids.len() == 1 {
                                    "client"
                                } else {
                                    "clients"
                                };
                                (
                                    OK_GREEN,
                                    format!("{} {noun} connected (PID {list})", active_mcp_pids.len()),
                                )
                            };
                            let (dot_rect, _) =
                                ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dot_rect.center(), 3.5, dot_col);
                            ui.label(
                                RichText::new(status_text)
                                    .size(11.5)
                                    .color(TEXT_SECONDARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("18 tools · stdio")
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                        });
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);

                        egui::CollapsingHeader::new(
                            RichText::new("Setup Instructions")
                                .strong()
                                .size(12.5)
                                .color(TEXT_PRIMARY),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Paste this snippet into your MCP client (Antigravity, Claude Desktop, Cursor, VS Code) to let AI agents search, preview visually, download, and convert models.",
                                )
                                .size(11.5)
                                .color(TEXT_SECONDARY),
                            );
                            ui.add_space(8.0);

                            let exe_path = std::env::current_exe()
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_else(|_| "Fetch3D.exe".into());
                            let clean_exe = exe_path.strip_prefix(r"\\?\").unwrap_or(&exe_path);
                            let snippet = serde_json::to_string_pretty(&serde_json::json!({
                                "mcpServers": {
                                    "fetch3d": {
                                        "command": clean_exe,
                                        "args": ["--mcp"]
                                    }
                                }
                            }))
                            .unwrap_or_default();

                            Frame::new()
                                .fill(BG_INPUT)
                                .stroke(Stroke::new(1.0, BORDER))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(&snippet)
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT_PRIMARY),
                                    );
                                });

                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, "Copy JSON Config", vec2(150.0, 32.0))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(snippet.clone());
                                    self.cfg_msg = "MCP JSON config copied.".into();
                                }
                                if secondary_button(ui, "Copy Command", vec2(130.0, 32.0))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(format!("\"{clean_exe}\" --mcp"));
                                    self.cfg_msg = "MCP command copied.".into();
                                }
                            });

                            ui.add_space(10.0);
                            section_header(ui, "AVAILABLE TOOLS");
                            ui.add_space(4.0);
                            let tools = [
                                "search_sketchfab",
                                "browse_models_grid",
                                "list_categories",
                                "preview_model_image",
                                "fetch_model_info",
                                "compare_models",
                                "inspect_model",
                                "download_model",
                                "batch_download",
                                "export_model_format",
                                "get_model_files",
                                "list_downloaded_models",
                                "get_downloaded_model",
                                "delete_downloaded_model",
                                "open_folder",
                                "get_config",
                                "set_config",
                                "detect_tools",
                            ];
                            let cols = if ui.available_width() > 920.0 { 6 } else { 4 };
                            for row in tools.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    for t in row {
                                        Frame::new()
                                            .fill(BG_INPUT)
                                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                                            .corner_radius(CornerRadius::same(5))
                                            .inner_margin(Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(*t)
                                                            .monospace()
                                                            .size(10.5)
                                                            .color(TEXT_SECONDARY),
                                                    )
                                                    .extend(),
                                                );
                                            });
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        });
                    });
            });
    }

    fn console_panel(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.available_width());

        // Tab header bar
        egui::Panel::top("console_tab_header")
            .frame(
                Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    let error_count = self.log.iter().filter(|e| is_error_line(&e.text)).count();
                    let err_label = if error_count > 0 {
                        format!("ERRORS ({error_count})")
                    } else {
                        "ERRORS".into()
                    };
                    for (tab, label) in [
                        (ConsoleTab::Terminal, "TERMINAL".to_string()),
                        (ConsoleTab::Errors, err_label),
                    ] {
                        let active = self.console_tab == tab;
                        let text_col = if tab == ConsoleTab::Errors && error_count > 0 {
                            ERR_RED
                        } else if active {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        };
                        let resp = ui.add(
                            egui::Label::new(
                                RichText::new(&label)
                                    .size(11.0)
                                    .strong()
                                    .color(text_col),
                            )
                            .sense(Sense::click()),
                        );
                        if active {
                            let r = resp.rect;
                            let line_col = if tab == ConsoleTab::Errors && error_count > 0 {
                                ERR_RED
                            } else {
                                ACCENT_BORDER
                            };
                            ui.painter().line_segment(
                                [
                                    pos2(r.left() - 2.0, r.bottom() + 4.0),
                                    pos2(r.right() + 2.0, r.bottom() + 4.0),
                                ],
                                Stroke::new(2.0, line_col),
                            );
                        }
                        if resp.clicked() {
                            self.console_tab = tab;
                            self.console_open = true;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(if self.console_open { "×" } else { "^" })
                            .clicked()
                        {
                            self.console_open = !self.console_open;
                        }
                        if ui.small_button("Clear").clicked() {
                            self.log.clear();
                        }
                        if ui.small_button("Copy").clicked() {
                            let text = self
                                .log
                                .iter()
                                .filter(|l| {
                                    self.console_tab == ConsoleTab::Terminal
                                        || is_error_line(&l.text)
                                })
                                .map(|l| format!("[{}] {}", l.time, l.text))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.ctx().copy_text(text);
                        }
                    });
                });
            });

        // Inline status strip at bottom of terminal
        egui::Panel::bottom("console_status_strip")
            .frame(
                Frame::new()
                    .fill(BG_TERMINAL)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if self.job_state.is_busy() {
                        ui.spinner();
                    } else {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        draw_icon(
                            ui.painter(),
                            r.center(),
                            12.0,
                            IconKind::Check,
                            self.job_state.color(),
                        );
                    }
                    ui.label(
                        RichText::new(&self.status)
                            .size(11.5)
                            .color(self.job_state.color()),
                    );
                    if self.job_state.is_busy() || (self.progress > 0.0 && self.progress < 1.0) {
                        ui.add_space(10.0);
                        let p = self.progress.clamp(0.0, 1.0);
                        let bar_size = vec2(180.0, 6.0);
                        let (bar_rect, _) = ui.allocate_exact_size(bar_size, Sense::hover());
                        ui.painter().rect_filled(bar_rect, CornerRadius::same(3), BG_INPUT);
                        ui.painter().rect_stroke(
                            bar_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.0, BORDER),
                            egui::StrokeKind::Inside,
                        );
                        if p > 0.0 {
                            let fill_rect = Rect::from_min_size(
                                bar_rect.min,
                                vec2((bar_rect.width() * p).max(4.0).min(bar_rect.width()), bar_rect.height()),
                            );
                            ui.painter().rect_filled(fill_rect, CornerRadius::same(3), ACCENT);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("{:>3.0}%", p * 100.0))
                                .size(11.0)
                                .monospace()
                                .color(TEXT_SECONDARY),
                        );
                    }
                    if let Some(folder) = self.last_folder.clone() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Open folder").clicked() {
                                open_folder(&folder);
                            }
                        });
                    }
                });
            });

        if self.console_open {
            ScrollArea::vertical()
                .id_salt("console_log_scroll")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new()
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            let mut shown = 0usize;
                            for entry in &self.log {
                                let show = match self.console_tab {
                                    ConsoleTab::Terminal => true,
                                    ConsoleTab::Errors => is_error_line(&entry.text),
                                };
                                if !show {
                                    continue;
                                }
                                shown += 1;
                                let color = if is_error_line(&entry.text) {
                                    ERR_RED
                                } else if entry.text.contains("Saved at:")
                                    || entry.text.starts_with("OK ")
                                    || entry.text.contains("Done:")
                                {
                                    OK_GREEN
                                } else {
                                    TEXT_PRIMARY
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new(format!("[{}]", entry.time))
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(&entry.text)
                                            .monospace()
                                            .size(11.5)
                                            .color(color),
                                    );
                                });
                            }
                            if self.console_tab == ConsoleTab::Errors && shown == 0 {
                                ui.label(
                                    RichText::new("No errors.")
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            }
                        });
                });
        }
    }

    fn footer_bar(&self, ui: &mut Ui) {
        Frame::new()
            .fill(BG_PANEL)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .inner_margin(Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
                    draw_icon(ui.painter(), r.center(), 12.0, IconKind::Download, TEXT_MUTED);
                    ui.label(
                        RichText::new("3D Model Downloader")
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "UTF-8  |  Fetch3D v1.0  |  Status: {}",
                                self.job_state.label()
                            ))
                            .size(10.5)
                            .color(TEXT_MUTED),
                        );
                    });
                });
            });
    }
}

impl eframe::App for Fetch3DApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.drain_events(ui.ctx());
        self.viewport_rect = None;

        // Paint XSWARE verbatim GPU halftone shader ONCE behind the entire app chrome
        let full_rect = ui.max_rect();
        let bg_painter = ui.ctx().layer_painter(egui::LayerId::background());
        bg_painter.rect_filled(full_rect, CornerRadius::ZERO, BG_WINDOW);
        let mut bg_ui = ui.new_child(egui::UiBuilder::new().max_rect(full_rect));
        bg_ui.set_clip_rect(full_rect);
        self.halftone.paint(&mut bg_ui, full_rect, 0.40, 7.0);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));

        egui::Panel::top("fetch3d_top_nav")
            .frame(Frame::new().fill(BG_PANEL))
            .show(ui, |ui| self.top_nav_bar(ui));

        if self.nav == NavTab::Hub {
            egui::Panel::top("fetch3d_url_bar")
                .frame(Frame::new().fill(BG_WINDOW))
                .show(ui, |ui| self.url_bar(ui));
        }

        egui::Panel::bottom("fetch3d_footer")
            .frame(Frame::new().fill(BG_PANEL))
            .show(ui, |ui| self.footer_bar(ui));

        let console_panel = egui::Panel::bottom("fetch3d_console")
            .frame(Frame::new().fill(BG_TERMINAL));
        if self.console_open {
            console_panel
                .resizable(true)
                .default_size(165.0)
                .min_size(110.0)
                .max_size(340.0)
                .show(ui, |ui| self.console_panel(ui));
        } else {
            console_panel
                .resizable(false)
                .exact_size(58.0)
                .show(ui, |ui| self.console_panel(ui));
        }

        match self.nav {
            NavTab::Hub => {
                egui::Panel::left("fetch3d_left_sidebar")
                    .default_size(272.0)
                    .min_size(240.0)
                    .max_size(320.0)
                    .frame(
                        Frame::new()
                            .fill(BG_PANEL)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .inner_margin(Margin::symmetric(12, 8)),
                    )
                    .show(ui, |ui| self.left_sidebar(ui));

                egui::Panel::right("fetch3d_right_sidebar")
                    .default_size(286.0)
                    .min_size(260.0)
                    .max_size(340.0)
                    .frame(
                        Frame::new()
                            .fill(BG_PANEL)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .inner_margin(Margin::symmetric(14, 10)),
                    )
                    .show(ui, |ui| self.right_sidebar(ui));

                egui::CentralPanel::default()
                    .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(Margin::same(10)))
                    .show(ui, |ui| self.viewport_stage(ui));
            }
            NavTab::Store => {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(Margin::same(14)))
                    .show(ui, |ui| self.store_page(ui));
            }
            NavTab::Settings => {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(Margin::same(16)))
                    .show(ui, |ui| self.settings_page(ui));
            }
        }

        // Drive the stealth page fetcher (CGTrader/WAF fallback). Jobs running on
        // worker threads block on it, so it must be serviced every frame; its
        // lifecycle notes land in the console so a stall is visible.
        let mut browser_lines: Vec<String> = Vec::new();
        {
            let mut sink = |m: String| browser_lines.push(m);
            self.browser.service(frame, &mut sink);
        }
        for line in browser_lines {
            self.push_log(format!("[browser] {line}"));
        }

        if let Some((title, body)) = self.warning_popup.clone() {
            let mut close = ui.input(|i| {
                i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)
            });
            let screen_rect = ui.ctx().content_rect();
            egui::Area::new(egui::Id::unique("warning_popup_backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen_rect.min)
                .show(ui.ctx(), |ui| {
                    let (_, resp) = ui.allocate_exact_size(screen_rect.size(), Sense::click());
                    ui.painter().rect_filled(
                        screen_rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(0, 0, 0, 155),
                    );
                    if resp.clicked() {
                        close = true;
                    }
                });
            egui::Area::new(egui::Id::unique("warning_popup_modal"))
                .order(egui::Order::Tooltip)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.5, WARN_AMBER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(22, 18))
                        .show(ui, |ui| {
                            ui.set_width(360.0);
                            ui.label(
                                RichText::new(title)
                                    .size(15.0)
                                    .strong()
                                    .color(WARN_AMBER),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(body)
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(14.0);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if primary_button(ui, "OK", vec2(84.0, 30.0)).clicked() {
                                    close = true;
                                }
                            });
                        });
                });
            if close {
                self.warning_popup = None;
            }
        }

        // Sync native child WebView2 with the active viewport rectangle
        let embed_sketchfab_url = if self.nav == NavTab::Hub
            && self.embed_error.is_none()
            && self.warning_popup.is_none()
        {
            self.info
                .as_ref()
                .filter(|i| i.uid.len() == 32)
                .map(|i| sketchfab_embed_url(&i.uid))
        } else {
            None
        };
        let embed_fab_url = if embed_sketchfab_url.is_none()
            && self.nav == NavTab::Hub
            && self.embed_error.is_none()
            && self.warning_popup.is_none()
        {
            self.info
                .as_ref()
                .filter(|i| i.uid.starts_with("fab-"))
                .and_then(|i| {
                    i.viewer_urls
                        .get(self.selected_viewer_idx)
                        .filter(|u| !u.is_empty())
                        .or_else(|| (!i.osgjs_url.is_empty()).then_some(&i.osgjs_url))
                        .cloned()
                })
        } else {
            None
        };
        let embed_mview_url = if embed_sketchfab_url.is_none()
            && embed_fab_url.is_none()
            && self.nav == NavTab::Hub
            && self.embed_error.is_none()
            && self.warning_popup.is_none()
        {
            self.info
                .as_ref()
                .filter(|i| i.uid.starts_with("cgt-"))
                .and_then(|i| {
                    i.viewer_urls
                        .get(self.selected_viewer_idx)
                        .filter(|u| !u.is_empty())
                        .or_else(|| (!i.osgjs_url.is_empty()).then_some(&i.osgjs_url))
                        .cloned()
                })
        } else {
            None
        };
        let embed_target = if let Some(u) = embed_sketchfab_url.as_deref() {
            Some(crate::embed_view::EmbedTarget::Url(u))
        } else if let Some(u) = embed_fab_url.as_deref() {
            Some(crate::embed_view::EmbedTarget::Url(u))
        } else if let Some(m) = embed_mview_url.as_deref() {
            Some(crate::embed_view::EmbedTarget::Html {
                key: m,
                html: marmoset_embed_html(m),
            })
        } else {
            None
        };
        if let Err(e) = self.embed.sync(frame, self.viewport_rect, embed_target) {
            self.embed_error = Some(e.clone());
            self.push_log(format!("Viewer: {e}"));
        }
    }
}

// --- Theme & reusable studio widgets ---

fn apply_studio_theme(ctx: &egui::Context) {
    // Embed XSWARE's Lexend Deca font with default egui fallbacks for full glyph coverage
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "lexend_deca".to_owned(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/LexendDeca-Regular.ttf"))
            .into(),
    );
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        prop.insert(0, "lexend_deca".to_owned());
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_CARD;
    visuals.panel_fill = BG_PANEL;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = BG_CARD;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(12, 34, 44);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_BORDER);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = ACCENT_ACTIVE_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_BORDER);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
}

fn nav_pill(ui: &mut Ui, icon: IconKind, label: &str, active: bool) -> Response {
    let text_w = label.len() as f32 * 7.2;
    let size = vec2(text_w + 40.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if active {
        ACCENT_ACTIVE_BG
    } else if resp.hovered() {
        BG_CARD
    } else {
        Color32::TRANSPARENT
    };
    let border = if active {
        Stroke::new(1.0, ACCENT_BORDER)
    } else {
        Stroke::NONE
    };
    ui.painter().rect_filled(rect, CornerRadius::same(14), bg);
    if border != Stroke::NONE {
        ui.painter()
            .rect_stroke(rect, CornerRadius::same(14), border, egui::StrokeKind::Inside);
    }
    let fg = if active {
        TEXT_PRIMARY
    } else if resp.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    draw_icon(
        ui.painter(),
        pos2(rect.left() + 16.0, rect.center().y),
        14.0,
        icon,
        if active { ACCENT_HOVER } else { fg },
    );
    ui.painter().text(
        pos2(rect.left() + 29.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        fg,
    );
    resp
}

const DISCORD_URL: &str = "https://discord.gg/zFn7K93Exw";
const DISCORD_ICON_COLOR: Color32 = Color32::from_rgb(139, 149, 255); // XSWARE #8b95ff

fn open_external_url(url: &str) {
    // eframe is built without the `links` feature, so ctx().open_url() is a no-op.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn load_embedded_tex(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    image::load_from_memory(bytes).ok().map(|img| {
        let rgba = img.to_rgba8();
        let color_img = ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            &rgba.into_raw(),
        );
        ctx.load_texture(name, color_img, TextureOptions::LINEAR)
    })
}

fn discord_nav_pill(ui: &mut Ui, tex: Option<&TextureHandle>) -> Response {
    let label = "Community";
    let size = vec2(label.len() as f32 * 7.2 + 43.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let bg = if hovered {
        Color32::from_rgba_unmultiplied(88, 101, 242, 42)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(14), bg);
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(17.0, 17.0));
    let icon_tint = if hovered { Color32::WHITE } else { DISCORD_ICON_COLOR };
    if let Some(tex) = tex {
        ui.painter().image(
            tex.id(),
            icon_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            icon_tint,
        );
    }
    let fg = if hovered { TEXT_PRIMARY } else { TEXT_SECONDARY };
    ui.painter().text(
        pos2(rect.left() + 33.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        fg,
    );
    resp
}

fn primary_button(ui: &mut Ui, label: &str, size: egui::Vec2) -> Response {
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if !enabled {
        Color32::from_rgb(16, 56, 66)
    } else if resp.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.5),
        if enabled {
            ACCENT_INK
        } else {
            Color32::from_rgba_unmultiplied(240, 248, 250, 120)
        },
    );
    resp
}

fn secondary_button(ui: &mut Ui, label: &str, size: egui::Vec2) -> Response {
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if resp.hovered() && enabled {
        Color32::from_rgb(41, 48, 62)
    } else {
        BG_CARD
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.0),
        if enabled { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    resp
}

fn format_chip(ui: &mut Ui, label: &str, selected: bool, size: egui::Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if selected {
        ACCENT_ACTIVE_BG
    } else if resp.hovered() {
        Color32::from_rgb(38, 44, 56)
    } else {
        BG_INPUT
    };
    let border = if selected { ACCENT_BORDER } else { BORDER };
    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        if selected { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    resp
}

fn section_header(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(10.5)
            .strong()
            .color(TEXT_SECONDARY),
    );
}

fn stat_card(ui: &mut Ui, width: f32, icon: IconKind, label: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), BG_CARD);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );
    draw_icon(
        ui.painter(),
        pos2(rect.left() + 14.0, rect.top() + 14.0),
        11.5,
        icon,
        TEXT_SECONDARY,
    );
    ui.painter().text(
        pos2(rect.left() + 26.0, rect.top() + 14.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(10.0),
        TEXT_SECONDARY,
    );
    ui.painter().text(
        pos2(rect.left() + 10.0, rect.top() + 31.0),
        Align2::LEFT_CENTER,
        value,
        FontId::proportional(14.0),
        TEXT_PRIMARY,
    );
}

fn config_toggle_row(ui: &mut Ui, icon: IconKind, label: &str, value: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        draw_icon(
            ui.painter(),
            ir.center(),
            12.0,
            icon,
            if *value { ACCENT_HOVER } else { TEXT_SECONDARY },
        );
        ui.label(RichText::new(label).size(11.5).color(TEXT_PRIMARY));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if toggle_switch(ui, value).clicked() {
                *value = !*value;
                changed = true;
            }
        });
    });
    changed
}

fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 18.0), Sense::click());
    let track_bg = if *on {
        ACCENT
    } else {
        Color32::from_rgb(56, 63, 78)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(9), track_bg);
    let knob_x = if *on {
        rect.right() - 9.0
    } else {
        rect.left() + 9.0
    };
    ui.painter()
        .circle_filled(pos2(knob_x, rect.center().y), 6.5, Color32::WHITE);
    resp
}

fn path_row(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        *value = stripped.to_string();
    }
    ui.label(RichText::new(label).size(11.0).color(TEXT_SECONDARY));
    ui.add_space(1.0);
    let mut browse_clicked = false;
    let total_w = (ui.available_width() - 4.0).max(160.0);
    let gap = 5.0;
    let btn_w = 58.0;
    let field_w = (total_w - btn_w - gap).max(76.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        Frame::new()
            .fill(BG_INPUT)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.add_sized(
                    vec2(field_w - 18.0, 16.0),
                    egui::TextEdit::singleline(value)
                        .frame(Frame::NONE)
                        .text_color(TEXT_PRIMARY)
                        .font(FontId::proportional(11.0)),
                );
            });
        if secondary_button(ui, "Browse", vec2(btn_w, 24.0)).clicked() {
            browse_clicked = true;
        }
    });
    browse_clicked
}

fn draw_empty_viewport(painter: &egui::Painter, center: egui::Pos2) {
    let s = 48.0;
    let c = center + vec2(0.0, -18.0);
    let top = pos2(c.x, c.y - s);
    let left = pos2(c.x - s * 0.86, c.y - s * 0.35);
    let right = pos2(c.x + s * 0.86, c.y - s * 0.35);
    let mid = pos2(c.x, c.y + s * 0.15);
    let bot = pos2(c.x, c.y + s);
    let bleft = pos2(c.x - s * 0.86, c.y + s * 0.42);
    let bright = pos2(c.x + s * 0.86, c.y + s * 0.42);

    let stroke = Stroke::new(1.5, Color32::from_rgba_unmultiplied(0, 229, 255, 150));
    for (a, b) in [
        (top, left),
        (top, right),
        (left, mid),
        (right, mid),
        (left, bleft),
        (right, bright),
        (mid, bot),
        (bleft, bot),
        (bright, bot),
    ] {
        painter.line_segment([a, b], stroke);
    }
    painter.text(
        c + vec2(0.0, s + 28.0),
        Align2::CENTER_CENTER,
        "Paste a Sketchfab / CGTrader / Fab URL or .mview file path",
        FontId::proportional(12.5),
        TEXT_SECONDARY,
    );
}

fn draw_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, kind: IconKind, color: Color32) {
    let r = size * 0.46;
    let st = Stroke::new(1.4, color);
    match kind {
        IconKind::Cube | IconKind::Polygons => {
            let pts = [
                pos2(center.x, center.y - r),
                pos2(center.x + r * 0.88, center.y - r * 0.45),
                pos2(center.x + r * 0.88, center.y + r * 0.45),
                pos2(center.x, center.y + r),
                pos2(center.x - r * 0.88, center.y + r * 0.45),
                pos2(center.x - r * 0.88, center.y - r * 0.45),
            ];
            for i in 0..6 {
                painter.line_segment([pts[i], pts[(i + 1) % 6]], st);
            }
            painter.line_segment([pts[5], center], st);
            painter.line_segment([pts[1], center], st);
            painter.line_segment([center, pts[3]], st);
        }
        IconKind::Store => {
            let gap = r * 0.22;
            let cell = r * 0.72;
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let c = pos2(center.x + dx * (cell * 0.5 + gap * 0.5), center.y + dy * (cell * 0.5 + gap * 0.5));
                painter.rect_stroke(
                    Rect::from_center_size(c, vec2(cell, cell)),
                    CornerRadius::same(1),
                    st,
                    egui::StrokeKind::Middle,
                );
            }
        }
        IconKind::Settings => {
            painter.circle_stroke(center, r * 0.72, st);
            painter.circle_filled(center, r * 0.25, color);
        }
        IconKind::Textures => {
            let box_r = Rect::from_center_size(center, vec2(r * 1.9, r * 1.65));
            painter.rect_stroke(box_r, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            // Sun dot + clean horizon peak
            painter.circle_filled(
                pos2(box_r.left() + box_r.width() * 0.30, box_r.top() + box_r.height() * 0.32),
                1.2,
                color,
            );
            let p1 = pos2(box_r.left() + 1.0, box_r.bottom() - 1.2);
            let p2 = pos2(box_r.left() + box_r.width() * 0.42, center.y + r * 0.05);
            let p3 = pos2(box_r.left() + box_r.width() * 0.62, center.y + r * 0.32);
            let p4 = pos2(box_r.left() + box_r.width() * 0.78, center.y - r * 0.02);
            let p5 = pos2(box_r.right() - 1.0, box_r.bottom() - 1.2);
            painter.line_segment([p1, p2], st);
            painter.line_segment([p2, p3], st);
            painter.line_segment([p3, p4], st);
            painter.line_segment([p4, p5], st);
        }
        IconKind::Materials => {
            // Shaded material sphere with specular highlight + rim curve
            let rad = r * 0.88;
            painter.circle_stroke(center, rad, st);
            let spec = pos2(center.x - rad * 0.32, center.y - rad * 0.32);
            painter.circle_filled(spec, 1.5, color);
            // Curved equatorial/terminator shading arc
            let pts = [
                pos2(center.x - rad * 0.72, center.y + rad * 0.25),
                pos2(center.x - rad * 0.20, center.y + rad * 0.62),
                pos2(center.x + rad * 0.42, center.y + rad * 0.56),
                pos2(center.x + rad * 0.78, center.y + rad * 0.12),
            ];
            for w in pts.windows(2) {
                painter.line_segment([w[0], w[1]], st);
            }
        }
        IconKind::Vertices => {
            let a = pos2(center.x - r * 0.7, center.y + r * 0.5);
            let b = pos2(center.x, center.y - r * 0.7);
            let c = pos2(center.x + r * 0.7, center.y + r * 0.3);
            painter.line_segment([a, b], st);
            painter.line_segment([b, c], st);
            for p in [a, b, c] {
                painter.circle_filled(p, 1.8, color);
            }
        }
        IconKind::Animations => {
            // Keyframe diamond + motion trail line (standard 3D animation icon)
            let d = r * 0.62;
            let cx = center.x + r * 0.22;
            let top = pos2(cx, center.y - d);
            let right = pos2(cx + d, center.y);
            let bot = pos2(cx, center.y + d);
            let left = pos2(cx - d, center.y);
            painter.line_segment([top, right], st);
            painter.line_segment([right, bot], st);
            painter.line_segment([bot, left], st);
            painter.line_segment([left, top], st);
            painter.circle_filled(pos2(cx, center.y), 1.4, color);
            // Leading keyframe ticks
            painter.line_segment(
                [pos2(center.x - r * 0.92, center.y - r * 0.32), pos2(center.x - r * 0.52, center.y - r * 0.32)],
                st,
            );
            painter.line_segment(
                [pos2(center.x - r * 0.92, center.y + r * 0.05), pos2(center.x - r * 0.62, center.y + r * 0.05)],
                st,
            );
            painter.line_segment(
                [pos2(center.x - r * 0.92, center.y + r * 0.42), pos2(center.x - r * 0.55, center.y + r * 0.42)],
                st,
            );
        }
        IconKind::Unscramble => {
            // Clean 2x2 texture tile grid with bottom-right tile filled (tile unscrambling)
            let s = r * 0.72;
            let g = r * 0.22;
            let tl = Rect::from_min_size(pos2(center.x - g - s, center.y - g - s), vec2(s, s));
            let tr = Rect::from_min_size(pos2(center.x + g, center.y - g - s), vec2(s, s));
            let bl = Rect::from_min_size(pos2(center.x - g - s, center.y + g), vec2(s, s));
            let br = Rect::from_min_size(pos2(center.x + g, center.y + g), vec2(s, s));
            painter.rect_stroke(tl, CornerRadius::same(1), st, egui::StrokeKind::Middle);
            painter.rect_filled(tr, CornerRadius::same(1), color);
            painter.rect_filled(bl, CornerRadius::same(1), color);
            painter.rect_stroke(br, CornerRadius::same(1), st, egui::StrokeKind::Middle);
        }
        IconKind::Download => {
            painter.line_segment([pos2(center.x, center.y - r), pos2(center.x, center.y + r * 0.45)], st);
            painter.line_segment([pos2(center.x - r * 0.55, center.y), pos2(center.x, center.y + r * 0.5)], st);
            painter.line_segment([pos2(center.x + r * 0.55, center.y), pos2(center.x, center.y + r * 0.5)], st);
            painter.line_segment([pos2(center.x - r * 0.8, center.y + r * 0.9), pos2(center.x + r * 0.8, center.y + r * 0.9)], st);
        }
        IconKind::Check => {
            painter.line_segment([pos2(center.x - r * 0.7, center.y), pos2(center.x - r * 0.15, center.y + r * 0.55)], st);
            painter.line_segment([pos2(center.x - r * 0.15, center.y + r * 0.55), pos2(center.x + r * 0.75, center.y - r * 0.5)], st);
        }
    }
}

fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn shorten_url(url: &str, max_chars: usize) -> String {
    let count = url.chars().count();
    if count <= max_chars {
        url.to_string()
    } else {
        let mut s: String = url.chars().take(max_chars.saturating_sub(3)).collect();
        s.push_str("...");
        s
    }
}

fn sketchfab_embed_url(uid: &str) -> String {
    format!(
        "https://sketchfab.com/models/{uid}/embed?autostart=1&ui_theme=dark&ui_infos=0&ui_watermark=0&ui_stop=0"
    )
}

fn marmoset_embed_html(mview_url: &str) -> String {
    let url_js = serde_json::to_string(mview_url).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
  html, body {{ margin:0; padding:0; width:100%; height:100%; overflow:hidden; background:#040a0d; }}
</style>
<script src="https://viewer.marmoset.co/main/marmoset.js"></script>
</head>
<body>
<script>
  try {{
    var v = new marmoset.WebViewer(window.innerWidth, window.innerHeight, {url_js});
    v.autoStart = true;
    document.body.appendChild(v.domRoot);
    window.addEventListener('resize', function() {{ v.resize(window.innerWidth, window.innerHeight); }});
  }} catch (e) {{
    document.body.style.color = '#ff5d5d';
    document.body.style.fontFamily = 'sans-serif';
    document.body.style.padding = '16px';
    document.body.textContent = 'Marmoset viewer error: ' + e;
  }}
</script>
</body>
</html>"#
    )
}

fn open_folder(path: &str) {
    let p = std::path::Path::new(path);
    if !p.exists() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

fn is_error_line(text: &str) -> bool {
    text.contains("FAILED")
        || text.starts_with("ERR")
        || text.contains(" failed")
        || text.contains("Cannot ")
        || text.contains("error:")
}

fn timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_count_adds_commas() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(142317), "142,317");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn shorten_url_truncates_cleanly() {
        assert_eq!(shorten_url("https://a.com", 20), "https://a.com");
        assert_eq!(
            shorten_url("https://sketchfab.com/3d-models/test", 22),
            "https://sketchfab.c..."
        );
    }

    #[test]
    fn is_error_line_matches_failure_messages() {
        assert!(is_error_line("FAILED: timeout"));
        assert!(is_error_line("ERR https://..."));
        assert!(is_error_line("Thumbnail fetch failed: 404"));
        assert!(!is_error_line("Done: Fox -> model.glb"));
        assert!(!is_error_line("Saved texture 00.png"));
    }

    #[test]
    fn sketchfab_embed_url_builds_dark_autostart_link() {
        let u = sketchfab_embed_url("44eaf4fac27a4c5da0e1c3aa8adeb4b8");
        assert!(u.starts_with("https://sketchfab.com/models/44eaf4fac27a4c5da0e1c3aa8adeb4b8/embed?"));
        assert!(u.contains("autostart=1"));
        assert!(u.contains("ui_theme=dark"));
    }

    #[test]
    fn extract_done_folder_handles_all_job_formats() {
        assert_eq!(
            jobs::extract_done_folder("Orc -> C:\\Models\\Orc (blend, obj)"),
            Some("C:\\Models\\Orc".to_string())
        );
        assert_eq!(
            jobs::extract_done_folder("Orc -> C:\\Users\\Me (Work)\\Orc (blend)"),
            Some("C:\\Users\\Me (Work)\\Orc".to_string())
        );
        assert_eq!(
            jobs::extract_done_folder("already present: C:\\Models\\Orc"),
            Some("C:\\Models\\Orc".to_string())
        );
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(jobs::extract_done_folder(&dir), Some(dir));
        assert_eq!(
            jobs::extract_done_folder("listing done: 2 downloaded, 1 skipped, 0 failed"),
            None
        );
    }
}
