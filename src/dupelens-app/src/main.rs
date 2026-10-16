#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod demo;
mod fmt;
mod folders;
mod licensing;
mod model;
mod settings;

slint::include_modules!();

use dupelens_core::actions::{self, ActionKind, ActionPlan, ActionReport, ItemOutcome, PlanGroup};
use dupelens_core::dupfolders::{self, FolderMatch, GroupedFile};
use dupelens_core::walk::ProtectedFolders;
use dupelens_core::scan::run_scan;
use dupelens_core::select::{self, Rule};
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ExactGroup, Phase, Progress, ProgressFn, Result as CoreResult, ScanOutcome, ScanStats, SimilarGroup};
use model::{GroupView, ResultsModel, Shared};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use settings::AppSettings;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel, Weak};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Condvar;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

thread_local! {
    static CTX: RefCell<Option<Rc<Ctx>>> = const { RefCell::new(None) };
}

fn ctx() -> Option<Rc<Ctx>> {
    CTX.with(|c| c.borrow().clone())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum After {
    Nothing,
    ShowExact,
    ShowSimilar,
    Cleanup,
    ChangesThenRescan,
    Summary,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    time: i64,
    exact: Vec<ExactGroup>,
    similar: Vec<SimilarGroup>,
    stats: ScanStats,
}

struct Trace {
    path: PathBuf,
    t0: Instant,
}

impl Trace {
    fn from_env(t0: Instant) -> Option<Trace> {
        std::env::var("DUPELENS_TRACE").ok().map(|p| Trace { path: PathBuf::from(p), t0 })
    }
    fn log(&self, key: &str, value: impl std::fmt::Display) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "{:.1}\t{key}\t{value}", self.t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

struct ThumbReq {
    similar: bool,
    g: usize,
    f: usize,
    file_id: i64,
    path: PathBuf,
}

/// Newest requests first (they belong to rows on screen); oldest are dropped when the queue is long.
type ThumbQueue = Arc<(Mutex<VecDeque<ThumbReq>>, Condvar)>;
const THUMB_QUEUE_MAX: usize = 240;
const THUMB_SIDE: u32 = 200;
const THUMB_WORKERS: usize = 4;

struct PreviewReq {
    seq: u64,
    /// 0 = details panel, 1 = compare left, 2 = compare right
    slot: usize,
    path: PathBuf,
    max: u32,
    details: bool,
}

struct PreviewRes {
    seq: u64,
    slot: usize,
    image: Option<SharedPixelBuffer<Rgba8Pixel>>,
    details: Option<dupelens_core::photo::PhotoDetails>,
    error: Option<String>,
    /// Documents: the start of their text.
    text: Option<String>,
}

#[derive(Clone, Copy)]
struct CompareState {
    similar: bool,
    g: usize,
    left: usize,
    right: usize,
}

struct Ctx {
    ui: Weak<AppWindow>,
    store: Store,
    db_path: PathBuf,
    data_dir: PathBuf,
    settings: RefCell<AppSettings>,
    shared: Rc<RefCell<Shared>>,
    exact_model: Rc<ResultsModel>,
    similar_model: Rc<ResultsModel>,
    scan_cancel: RefCell<Option<CancelToken>>,
    exec_cancel: RefCell<Option<CancelToken>>,
    cancel_clicked: Arc<Mutex<Option<Instant>>>,
    cur_path: RefCell<Option<PathBuf>>,
    thumb_q: ThumbQueue,
    preview_tx: Sender<PreviewReq>,
    preview_seq: Arc<[AtomicU64; 3]>,
    compare: Cell<Option<CompareState>>,
    plan: RefCell<Option<ActionPlan>>,
    after: Cell<After>,
    folders_override: RefCell<Option<Vec<String>>>,
    folder_tree: RefCell<folders::FolderTree>,
    folder_rows: RefCell<Vec<folders::FlatRow>>,
    last_protected: RefCell<Vec<String>>,
    folder_matches: RefCell<Vec<FolderMatch>>,
    folder_swapped: RefCell<HashSet<usize>>,
    folder_dirty: Cell<bool>,
    folder_busy: Cell<bool>,
    entitlement: RefCell<licensing::Entitlement>,
    trace: Option<Trace>,
    jitter: RefCell<Vec<f32>>,
    jitter_timer: Timer,
    last_tick: Cell<Option<Instant>>,
    scan_started: Cell<Option<Instant>>,
    quit_when_done: Cell<bool>,
    demo_scan: Cell<bool>,
    history_ids: RefCell<Vec<i64>>,
    empty_list: RefCell<Vec<PathBuf>>,
    persist_handle: RefCell<Option<std::thread::JoinHandle<()>>>,
    history_batches: RefCell<Vec<Option<i64>>>,
    pending_confirm: RefCell<Option<Box<dyn Fn()>>>,
}

/// Local calendar day used for the free version's daily allowance.
fn today() -> u32 {
    chrono::Local::now().date_naive().num_days_from_ce().max(0) as u32
}

/// Some Windows setups show a minimized-and-restored window half painted (see the Slint note in docs/decisions.md D-026): only
/// the parts that changed are drawn again. Making the whole window change for a moment forces a complete repaint.
fn force_full_repaint(weak: &Weak<AppWindow>) {
    if let Some(ui) = weak.upgrade() {
        if let Some(c) = ctx() {
            if let Some(t) = &c.trace {
                t.log("repaint_forced", String::new());
            }
        }
        ui.set_repaint_token(true);
        let w = weak.clone();
        Timer::single_shot(Duration::from_millis(150), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_repaint_token(false);
            }
        });
    }
}

fn data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("DUPELENS_DATA") {
        return PathBuf::from(p);
    }
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("DupeLens")
}

fn simple(a: impl Into<String>, b: impl Into<String>, c: impl Into<String>) -> SimpleRow {
    SimpleRow { a: a.into().into(), b: b.into().into(), c: c.into().into() }
}

fn strs(v: &[String]) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(|s| s.clone().into()).collect::<Vec<slint::SharedString>>()))
}

fn rows(v: Vec<SimpleRow>) -> ModelRc<SimpleRow> {
    ModelRc::new(VecModel::from(v))
}

fn to_image(buf: SharedPixelBuffer<Rgba8Pixel>) -> Image {
    Image::from_rgba8(buf)
}

fn pixel_buffer(w: u32, h: u32, rgba: &[u8]) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba, w, h)
}

fn spawn_thumb_worker(q: ThumbQueue, ui: Weak<AppWindow>) {
    std::thread::spawn(move || loop {
        let req = {
            let (m, cv) = &*q;
            let mut items = m.lock().unwrap();
            loop {
                if let Some(r) = items.pop_front() {
                    break r;
                }
                items = cv.wait(items).unwrap();
            }
        };
        let res = if dupelens_core::kinds::category_of(&req.path) == dupelens_core::kinds::Category::Video {
            dupelens_core::video::ffmpeg().and_then(|ff| dupelens_core::video::thumbnail_rgba(ff, &req.path, THUMB_SIDE).ok()).map(|(w, h, d)| pixel_buffer(w, h, &d))
        } else {
            dupelens_core::photo::card_thumbnail(&req.path, THUMB_SIDE).ok().map(|(w, h, d, _)| pixel_buffer(w, h, &d))
        };
        let _ = ui.upgrade_in_event_loop(move |_| {
            if let Some(c) = ctx() {
                c.thumb_ready(req.similar, req.g, req.f, req.file_id, res);
            }
        });
    });
}

fn spawn_preview_worker(rx: Receiver<PreviewReq>, latest: Arc<[AtomicU64; 3]>, ui: Weak<AppWindow>) {
    std::thread::spawn(move || {
        while let Ok(req) = rx.recv() {
            if req.seq < latest[req.slot].load(Ordering::Relaxed) {
                continue; // the user already asked for something else
            }
            let cat = dupelens_core::kinds::category_of(&req.path);
            let picture = cat.has_preview();
            let details = if !req.details {
                None
            } else if cat == dupelens_core::kinds::Category::Picture {
                dupelens_core::photo::photo_details(&req.path).ok()
            } else {
                dupelens_core::photo::basic_details(&req.path).ok()
            };
            let (image, error) = if !picture || req.max == 0 {
                (None, None)
            } else if cat == dupelens_core::kinds::Category::Video {
                match dupelens_core::video::ffmpeg().map(|ff| dupelens_core::video::thumbnail_rgba(ff, &req.path, req.max)) {
                    Some(Ok((w, h, d))) => (Some(pixel_buffer(w, h, &d)), None),
                    Some(Err(e)) => (None, Some(format!("No picture could be taken from this video ({e})."))),
                    None => (None, None),
                }
            } else {
                match dupelens_core::imaging::thumbnail_rgba(&req.path, req.max) {
                    Ok((w, h, d)) => (Some(pixel_buffer(w, h, &d)), None),
                    Err(e) => (None, Some(friendly_error(&e))),
                }
            };
            let text = if picture {
                None
            } else if cat == dupelens_core::kinds::Category::Document && dupelens_core::doctext::supports(&req.path) {
                let exe = std::env::current_exe().ok();
                Some(match dupelens_core::doctext::extract_text_isolated(&req.path, exe.as_deref()) {
                    Ok(t) if dupelens_core::doctext::looks_garbled(&t) => "This document's text uses a script that could not be read correctly from the PDF, so it cannot be shown here. Files made the same way are still compared with each other.".to_string(),
                    Ok(t) => {
                        let ex = dupelens_core::doctext::excerpt(&t, 1200);
                        if ex.is_empty() { "No readable text in this document (a scanned page?).".to_string() } else { format!("Text starts:\n\n{ex}") }
                    }
                    Err(e) => format!("({e})"),
                })
            } else if cat == dupelens_core::kinds::Category::Audio && dupelens_core::audio::supports(&req.path) {
                Some(match dupelens_core::audio::info(&req.path) {
                    Ok(i) => format!("Audio file\n{}\n\nDouble-click it or press Open to play it.", i.describe()),
                    Err(e) => format!("Audio file\n({e})\n\nDouble-click it or press Open to play it."),
                })
            } else {
                None
            };
            let res = PreviewRes { seq: req.seq, slot: req.slot, image, details, error, text };
            let _ = ui.upgrade_in_event_loop(move |_| {
                if let Some(c) = ctx() {
                    c.preview_ready(res);
                }
            });
        }
    });
}

fn friendly_error(e: &dupelens_core::Error) -> String {
    let m = e.to_string();
    if m.contains("HEIF Image Extensions") {
        "Windows cannot show this HEIC/AVIF picture yet. Install Microsoft's free \"HEIF Image Extensions\" and \"HEVC Video Extensions\" (AVIF: \"AV1 Video Extension\") from the Microsoft Store, then open DupeLens again. Exact copies are found either way.".into()
    } else if m.contains("cut off") {
        "The file data is incomplete or empty; it looks damaged.".into()
    } else if m.contains("cannot be decoded") {
        "This format cannot be previewed (the file is still compared byte by byte).".into()
    } else if m.contains("os error") || m.contains("I/O") {
        "The file could not be read (moved, offline or no permission).".into()
    } else {
        "The picture could not be decoded; the file may be damaged.".into()
    }
}

fn exact_view(g: &ExactGroup, stale: bool) -> GroupView {
    GroupView { exact: true, size: g.size, verification: Some(g.verification.clone()), max_distance: 0, stale, files: g.files.clone(), text_percent: None, audio_percent: None, video_percent: None }
}

fn similar_view(g: &SimilarGroup, stale: bool) -> GroupView {
    GroupView { exact: false, size: 0, verification: None, max_distance: g.max_distance, stale, files: g.files.clone(), text_percent: g.text_percent, audio_percent: g.audio_percent, video_percent: g.video_percent }
}

fn progress_texts(p: &Progress) -> (String, String, f32) {
    let phase = p.phase.label().to_string();
    let detail = match p.phase {
        Phase::Enumerate => format!("{} found so far", fmt::plural(p.done, "file", "files")),
        Phase::Finalize => String::new(),
        _ if p.bytes_total > 0 => format!("{} of {} · {} of {}", p.done, p.total, fmt::size(p.bytes_done), fmt::size(p.bytes_total)),
        _ => format!("{} of {}", p.done, p.total),
    };
    let ratio = if matches!(p.phase, Phase::Enumerate | Phase::Reconcile | Phase::Finalize) {
        -1.0
    } else if p.bytes_total > 0 {
        (p.bytes_done as f64 / p.bytes_total as f64).clamp(0.0, 1.0) as f32
    } else if p.total > 0 {
        (p.done as f64 / p.total as f64).clamp(0.0, 1.0) as f32
    } else {
        -1.0
    };
    (phase, detail, ratio)
}

fn explorer_select(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

fn shell_open(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}

impl Ctx {
    fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window alive")
    }

    fn save_settings(&self) {
        if let Ok(j) = serde_json::to_string(&*self.settings.borrow()) {
            let _ = self.store.set_setting("app", &j);
        }
    }

    fn save_selection(&self) {
        if !self.settings.borrow().remember_results {
            return;
        }
        let ids: Vec<i64> = self.shared.borrow().selected.iter().copied().collect();
        if let Ok(j) = serde_json::to_string(&ids) {
            let _ = self.store.set_setting("selected_ids", &j);
        }
    }

    // ----- settings <-> ui -----
    fn push_settings_to_ui(&self) {
        let s = self.settings.borrow().clone();
        let ui = self.ui();
        ui.set_folders(strs(&s.folders));
        ui.set_excluded(strs(&s.excluded));
        self.refresh_folder_rows();
        ui.set_extensions_text(s.extra_types.join(" ").into());
        ui.set_kind_pictures(s.kind_pictures);
        ui.set_kind_videos(s.kind_videos);
        ui.set_kind_audio(s.kind_audio);
        ui.set_kind_documents(s.kind_documents);
        ui.set_kind_archives(s.kind_archives);
        ui.set_kind_other(s.kind_other);
        ui.set_min_size_mode(s.min_size_mode);
        ui.set_similar_on(s.similar_on);
        ui.set_docs_similar_on(s.docs_similar_on);
        ui.set_docs_strictness(s.docs_strictness);
        ui.set_audio_similar_on(s.audio_similar_on);
        ui.set_audio_strictness(s.audio_strictness);
        ui.set_video_similar_on(s.video_similar_on && dupelens_core::video::ffmpeg().is_some());
        ui.set_video_strictness(s.video_strictness);
        ui.set_remember_results(s.remember_results);
        ui.set_ffmpeg_found(dupelens_core::video::ffmpeg().is_some());
        ui.set_strictness(s.strictness as i32);
        ui.set_full_verify(s.full_verify);
        ui.set_follow_links(s.follow_links);
        ui.set_verify_bytes(s.verify_bytes);
        ui.set_io_mode(s.io_mode);
        ui.set_rule_index(s.rule_index);
        self.sync_protection(&s);
    }

    fn pull_settings_from_ui(&self) {
        let ui = self.ui();
        let mut s = self.settings.borrow_mut();
        s.similar_on = ui.get_similar_on();
        s.docs_similar_on = ui.get_docs_similar_on();
        s.docs_strictness = ui.get_docs_strictness().clamp(0, 2);
        s.audio_similar_on = ui.get_audio_similar_on();
        s.audio_strictness = ui.get_audio_strictness().clamp(0, 2);
        s.video_similar_on = ui.get_video_similar_on();
        s.video_strictness = ui.get_video_strictness().clamp(0, 2);
        s.remember_results = ui.get_remember_results();
        s.strictness = ui.get_strictness().clamp(1, 12) as u32;
        s.full_verify = ui.get_full_verify();
        s.follow_links = ui.get_follow_links();
        s.verify_bytes = ui.get_verify_bytes();
        s.io_mode = ui.get_io_mode();
        s.rule_index = ui.get_rule_index();
        let ext: Vec<String> = ui
            .get_extensions_text()
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        s.extra_types = ext;
        s.kind_pictures = ui.get_kind_pictures();
        s.kind_videos = ui.get_kind_videos();
        s.kind_audio = ui.get_kind_audio();
        s.kind_documents = ui.get_kind_documents();
        s.kind_archives = ui.get_kind_archives();
        s.kind_other = ui.get_kind_other();
        s.min_size_mode = ui.get_min_size_mode().clamp(0, 3);
        drop(s);
        self.save_settings();
    }

    fn settings_changed(&self) {
        self.pull_settings_from_ui();
    }

    // ----- results -----
    fn rebuild_tabs(&self, exact: Vec<GroupView>, similar: Vec<GroupView>) {
        {
            let mut sh = self.shared.borrow_mut();
            sh.exact.groups = exact;
            sh.exact.rebuild();
            sh.similar.groups = similar;
            sh.similar.rebuild();
            let present: HashSet<i64> = sh.exact.groups.iter().chain(sh.similar.groups.iter()).flat_map(|g| g.files.iter().map(|f| f.file_id)).collect();
            sh.selected.retain(|id| present.contains(id));
            sh.clear_thumbs();
        }
        self.exact_model.notify.reset();
        self.similar_model.notify.reset();
        self.clear_current();
        self.refresh_summaries();
        self.mark_folders_dirty();
    }

    fn refresh_summaries(&self) {
        let ui = self.ui();
        let sh = self.shared.borrow();
        let fe: usize = sh.exact.groups.iter().map(|g| g.files.len()).sum();
        let free: u64 = sh.exact.groups.iter().map(|g| (g.distinct_physical() as u64).saturating_sub(1) * g.size).sum();
        ui.set_exact_summary(format!("{} · {} · {} can be freed", fmt::plural(sh.exact.groups.len() as u64, "group", "groups"), fmt::plural(fe as u64, "file", "files"), fmt::size(free)).into());
        let fs: usize = sh.similar.groups.iter().map(|g| g.files.len()).sum();
        ui.set_similar_summary(format!("{} · {}", fmt::plural(sh.similar.groups.len() as u64, "group", "groups"), fmt::plural(fs as u64, "file", "files")).into());
        ui.set_exact_count_text(if sh.exact.groups.is_empty() { "".into() } else { sh.exact.groups.len().to_string().into() });
        ui.set_similar_count_text(if sh.similar.groups.is_empty() { "".into() } else { sh.similar.groups.len().to_string().into() });
        let stale_e = sh.exact.groups.iter().any(|g| g.stale);
        let stale_s = sh.similar.groups.iter().any(|g| g.stale);
        drop(sh);
        let note = "Results from your last session. You can still remove from here (every file is re-checked first), or scan again.";
        ui.set_exact_banner(if stale_e { note.into() } else { "".into() });
        ui.set_similar_banner(if stale_s { note.into() } else { "".into() });
        self.refresh_selection_ui();
    }

    fn active_tab(&self) -> Option<bool> {
        match self.ui().get_page() {
            1 | 6 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    fn refresh_selection_ui(&self) {
        let ui = self.ui();
        let Some(similar) = self.active_tab() else {
            ui.set_has_selection(false);
            ui.set_can_act(false);
            ui.set_selection_text("".into());
            return;
        };
        let sh = self.shared.borrow();
        let tab = sh.tab(similar);
        let (mut files, mut bytes, mut groups) = (0usize, 0u64, 0usize);
        for g in &tab.groups {
            let mut seen: HashSet<&str> = HashSet::new();
            let mut any = false;
            for f in g.files.iter().filter(|f| sh.selected.contains(&f.file_id)) {
                files += 1;
                any = true;
                if seen.insert(f.physical.as_str()) {
                    bytes += f.size;
                }
            }
            if any {
                groups += 1;
            }
        }
        let can_act = !tab.groups.is_empty() && !ui.get_busy();
        drop(sh);
        ui.set_has_selection(files > 0);
        ui.set_can_act(can_act);
        ui.set_selection_text(if files == 0 {
            "Nothing marked yet. Use \"Mark extra copies\" or tick files yourself.".into()
        } else {
            format!("{} marked ({}) in {} · one copy always stays", fmt::plural(files as u64, "file", "files"), fmt::size(bytes), fmt::plural(groups as u64, "group", "groups")).into()
        });
    }

    fn page_changed(&self, page: i32) {
        let t0 = Instant::now();
        self.page_changed_inner(page);
        self.timed("callback_page_changed_ms", t0);
    }

    fn page_changed_inner(&self, page: i32) {
        self.clear_current();
        if page == 3 {
            self.refresh_history();
        }
        if page == 6 {
            self.rebuild_folder_rows();
        }
        self.refresh_selection_ui();
    }

    fn model(&self, similar: bool) -> &Rc<ResultsModel> {
        if similar { &self.similar_model } else { &self.exact_model }
    }

    fn notify_group(&self, similar: bool, g: usize) {
        let rows = self.shared.borrow().tab(similar).rows_of_group(g);
        let m = self.model(similar);
        for r in rows {
            m.notify.row_changed(r);
        }
    }

    fn row_toggled(&self, similar: bool, row: usize, col: usize, on: bool) {
        let t0 = Instant::now();
        let gf = self.shared.borrow().tab(similar).file_at(row, col);
        if let Some((g, f)) = gf {
            self.set_marked(similar, g, f, on);
        }
        self.timed("callback_row_toggled_ms", t0);
    }

    /// Mark/unmark one file. The last unmarked copy of a group can never be marked, and neither can a file in a protected folder.
    fn set_marked(&self, similar: bool, g: usize, f: usize, on: bool) {
        // 0 = done, 1 = refused (last copy), 2 = refused (protected folder)
        let refused = {
            let mut sh = self.shared.borrow_mut();
            let Some(grp) = sh.tab(similar).groups.get(g) else { return };
            let Some(file) = grp.files.get(f) else { return };
            let id = file.file_id;
            let protected = sh.protected.contains(&file.path);
            if on {
                let others_kept = grp.files.iter().any(|x| x.file_id != id && !sh.selected.contains(&x.file_id));
                if protected {
                    2
                } else if others_kept {
                    sh.selected.insert(id);
                    0
                } else {
                    1
                }
            } else {
                sh.selected.remove(&id);
                0
            }
        };
        match refused {
            1 => self.ui().set_status_text("Every group keeps at least one copy, so the last one cannot be marked.".into()),
            2 => self.ui().set_status_text("This file is in a protected folder and is never removed.".into()),
            _ => {}
        }
        self.after_selection_change(similar, g);
    }

    /// Make one photo the keeper of its group: it (and other paths to the same physical file) stay, the rest are marked.
    fn keep_only(&self, similar: bool, g: usize, f: usize) {
        {
            let mut sh = self.shared.borrow_mut();
            let Some(grp) = sh.tab(similar).groups.get(g).cloned() else { return };
            let Some(keeper) = grp.files.get(f) else { return };
            for x in &grp.files {
                if x.physical == keeper.physical || sh.protected.contains(&x.path) {
                    sh.selected.remove(&x.file_id);
                } else {
                    sh.selected.insert(x.file_id);
                }
            }
        }
        self.after_selection_change(similar, g);
    }

    fn after_selection_change(&self, similar: bool, g: usize) {
        self.notify_group(similar, g);
        self.refresh_selection_ui();
        self.refresh_current_flags();
        self.save_selection();
    }

    fn timed(&self, name: &str, t0: Instant) {
        if let Some(t) = &self.trace {
            t.log(name, format!("{:.3}", t0.elapsed().as_secs_f64() * 1000.0));
        }
    }

    fn apply_rule(&self) {
        let t0 = Instant::now();
        let r = self.apply_rule_inner();
        self.timed("callback_apply_rule_ms", t0);
        r
    }

    fn apply_rule_inner(&self) {
        let Some(similar) = self.active_tab() else { return };
        let rule = Rule::ALL[(self.ui().get_rule_index().max(0) as usize).min(Rule::ALL.len() - 1)];
        {
            let mut sh = self.shared.borrow_mut();
            let mut add: Vec<i64> = vec![];
            let mut clear: Vec<i64> = vec![];
            let prot = sh.protected.clone();
            for g in &sh.tab(similar).groups {
                clear.extend(g.files.iter().map(|f| f.file_id));
                add.extend(select::select_for_group_protected(&g.files, rule, &|f| prot.contains(&f.path)));
            }
            for id in clear {
                sh.selected.remove(&id);
            }
            sh.selected.extend(add);
        }
        let m = if similar { &self.similar_model } else { &self.exact_model };
        m.notify.reset();
        self.refresh_selection_ui();
        self.save_selection();
        let idx = self.ui().get_rule_index();
        self.settings.borrow_mut().rule_index = idx;
        self.save_settings();
    }

    fn clear_selection(&self) {
        let t0 = Instant::now();
        self.clear_selection_inner();
        self.timed("callback_clear_selection_ms", t0);
    }

    fn clear_selection_inner(&self) {
        let Some(similar) = self.active_tab() else { return };
        {
            let mut sh = self.shared.borrow_mut();
            let ids: Vec<i64> = sh.tab(similar).groups.iter().flat_map(|g| g.files.iter().map(|f| f.file_id)).collect();
            for id in ids {
                sh.selected.remove(&id);
            }
        }
        let m = if similar { &self.similar_model } else { &self.exact_model };
        m.notify.reset();
        self.refresh_selection_ui();
        self.save_selection();
    }

    // ----- thumbnails, preview, details, compare -----
    fn need_thumb(&self, similar: bool, row: usize, col: usize) {
        let req = {
            let mut sh = self.shared.borrow_mut();
            let Some((g, f)) = sh.tab(similar).file_at(row, col) else { return };
            let file = &sh.tab(similar).groups[g].files[f];
            let (id, path) = (file.file_id, file.path.clone());
            if !dupelens_core::kinds::category_of(&path).has_preview() {
                return; // videos, audio, documents... show a kind badge instead of a picture
            }
            if sh.thumb(id).is_some() || sh.pending.contains(&id) || sh.failed.contains(&id) {
                return;
            }
            sh.pending.insert(id);
            ThumbReq { similar, g, f, file_id: id, path }
        };
        let dropped: Vec<i64> = {
            let (m, cv) = &*self.thumb_q;
            let mut q = m.lock().unwrap();
            q.push_front(req);
            let mut d = vec![];
            while q.len() > THUMB_QUEUE_MAX {
                if let Some(old) = q.pop_back() {
                    d.push(old.file_id);
                }
            }
            cv.notify_one();
            d
        };
        if !dropped.is_empty() {
            // scrolled out of view; asking again when the card reappears is allowed
            let mut sh = self.shared.borrow_mut();
            for id in dropped {
                sh.pending.remove(&id);
            }
        }
    }

    fn thumb_ready(&self, similar: bool, g: usize, f: usize, id: i64, buf: Option<SharedPixelBuffer<Rgba8Pixel>>) {
        let row = {
            let mut sh = self.shared.borrow_mut();
            match buf {
                Some(b) => sh.put_thumb(id, to_image(b)),
                None => {
                    sh.pending.remove(&id);
                    sh.failed.insert(id);
                }
            }
            let tab = sh.tab(similar);
            let same = tab.groups.get(g).and_then(|x| x.files.get(f)).map(|x| x.file_id == id).unwrap_or(false);
            if same { tab.row_of(g, f) } else { None }
        };
        if let Some(r) = row {
            self.model(similar).notify.row_changed(r);
        }
    }

    fn cols_changed(&self, similar: bool, cols: usize) {
        let cols = cols.max(1);
        let changed = {
            let mut sh = self.shared.borrow_mut();
            let tab = sh.tab_mut(similar);
            if tab.cols != cols {
                tab.cols = cols;
                tab.rebuild();
                true
            } else {
                false
            }
        };
        if changed {
            self.model(similar).notify.reset();
        }
    }

    fn current_file(&self) -> Option<(bool, usize, usize, dupelens_core::GroupFile)> {
        let sh = self.shared.borrow();
        let (similar, g, f) = sh.current?;
        let file = sh.tab(similar).groups.get(g)?.files.get(f)?.clone();
        Some((similar, g, f, file))
    }

    fn clear_current(&self) {
        let old = self.shared.borrow_mut().current.take();
        if let Some((similar, g, _)) = old {
            if g < self.shared.borrow().tab(similar).groups.len() {
                self.notify_group(similar, g);
            }
        }
        *self.cur_path.borrow_mut() = None;
        let ui = self.ui();
        ui.set_has_current(false);
        ui.set_current_selected(false);
        ui.set_preview(Image::default());
        ui.set_preview_loading(false);
        ui.set_preview_note("".into());
        ui.set_preview_title("".into());
        ui.set_details(rows(vec![]));
    }

    fn status_of(&self, similar: bool, g: usize, f: usize) -> &'static str {
        let sh = self.shared.borrow();
        let Some(grp) = sh.tab(similar).groups.get(g) else { return "" };
        let id = grp.files[f].file_id;
        if sh.selected.contains(&id) {
            "Marked for removal"
        } else if grp.files.iter().any(|x| sh.selected.contains(&x.file_id)) {
            "Keep"
        } else {
            "Not marked yet"
        }
    }

    fn refresh_current_flags(&self) {
        if let Some((similar, g, f, file)) = self.current_file() {
            let ui = self.ui();
            ui.set_current_selected(self.shared.borrow().selected.contains(&file.file_id));
            // update the status line of the details panel in place
            let status = self.status_of(similar, g, f);
            let mut d: Vec<SimpleRow> = ui.get_details().iter().collect();
            if let Some(row) = d.iter_mut().find(|r| r.a == "Status") {
                row.b = status.into();
            }
            ui.set_details(rows(d));
        }
        if let Some(cs) = self.compare.get() {
            self.refresh_compare_marks(cs);
        }
    }

    fn details_rows(&self, similar: bool, g: usize, f: usize, file: &dupelens_core::GroupFile, d: Option<&dupelens_core::photo::PhotoDetails>) -> Vec<SimpleRow> {
        let dash = || "—".to_string();
        let group = {
            let sh = self.shared.borrow();
            let n = sh.tab(similar).groups.get(g).map(|x| x.files.len()).unwrap_or(0);
            format!("{} {} · {} files", if similar { "Similar group" } else { "Duplicate group" }, g + 1, n)
        };
        let dims = match d.and_then(|d| d.width.zip(d.height)).or(file.width.zip(file.height)) {
            Some((w, h)) => format!("{w} × {h}"),
            None => dash(),
        };
        let cat = dupelens_core::kinds::category_of(&file.path);
        if cat != dupelens_core::kinds::Category::Picture {
            let ext = dupelens_core::kinds::ext_of(&file.path).to_uppercase();
            return vec![
                simple("File name", model::file_name(file), ""),
                simple("Status", self.status_of(similar, g, f), ""),
                simple("Type", if ext.is_empty() { cat.label().to_string() } else { format!("{} · {ext}", cat.label()) }, ""),
                simple("File size", fmt::size(file.size), ""),
                simple("File created", d.and_then(|d| d.created_ns).map(fmt::date).unwrap_or_else(dash), ""),
                simple("File modified", fmt::date(file.mtime_ns), ""),
                simple("Folder", model::folder(file), ""),
                simple("Group", group, ""),
            ];
        }
        vec![
            simple("File name", model::file_name(file), ""),
            simple("Status", self.status_of(similar, g, f), ""),
            simple("File size", fmt::size(file.size), ""),
            simple("Image size", dims, ""),
            simple("Date taken", d.and_then(|d| d.date_taken.clone()).unwrap_or_else(dash), ""),
            simple("Camera", d.and_then(|d| d.camera.clone()).unwrap_or_else(dash), ""),
            simple("File created", d.and_then(|d| d.created_ns).map(fmt::date).unwrap_or_else(dash), ""),
            simple("File modified", fmt::date(file.mtime_ns), ""),
            simple("Folder", model::folder(file), ""),
            simple("Resolution", d.and_then(|d| d.dpi).map(|v| format!("{:.0} DPI", v)).unwrap_or_else(dash), ""),
            simple("Bit depth", d.and_then(|d| d.bit_depth).map(|v| v.to_string()).unwrap_or_else(dash), ""),
            simple("Orientation", d.and_then(|d| d.orientation.clone()).unwrap_or_else(dash), ""),
            simple("Format", d.map(|d| d.format.clone()).unwrap_or_else(dash), ""),
            simple("Group", group, ""),
        ]
    }

    fn request_preview(&self, slot: usize, path: PathBuf, max: u32, details: bool) {
        let seq = self.preview_seq[slot].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.preview_tx.send(PreviewReq { seq, slot, path, max, details });
    }

    fn card_clicked(&self, similar: bool, row: usize, col: usize) {
        let gf = self.shared.borrow().tab(similar).file_at(row, col);
        if let Some((g, f)) = gf {
            self.show_details(similar, g, f);
        }
    }

    fn show_details(&self, similar: bool, g: usize, f: usize) {
        let old = self.shared.borrow_mut().current.replace((similar, g, f));
        if let Some((os, og, _)) = old {
            if og < self.shared.borrow().tab(os).groups.len() {
                self.notify_group(os, og);
            }
        }
        self.notify_group(similar, g);
        let Some((_, _, _, file)) = self.current_file() else { return };
        *self.cur_path.borrow_mut() = Some(file.path.clone());
        let ui = self.ui();
        ui.set_has_current(true);
        ui.set_current_selected(self.shared.borrow().selected.contains(&file.file_id));
        let cat = dupelens_core::kinds::category_of(&file.path);
        ui.set_preview(self.shared.borrow().thumb(file.file_id).unwrap_or_default());
        ui.set_preview_loading(cat.has_preview());
        ui.set_preview_note(if cat.has_preview() { "".into() } else { format!("{} file · no picture preview.\nDouble-click it or press Open to view it.", cat.label()).into() });
        ui.set_preview_title(model::file_name(&file).into());
        ui.set_details(rows(self.details_rows(similar, g, f, &file, None)));
        self.request_preview(0, file.path.clone(), if cat.has_preview() { 640 } else { 0 }, true);
    }

    fn preview_ready(&self, res: PreviewRes) {
        if res.seq != self.preview_seq[res.slot].load(Ordering::Relaxed) {
            return;
        }
        let ui = self.ui();
        match res.slot {
            0 => {
                if let Some(t) = &res.text {
                    ui.set_preview_note(t.clone().into());
                }
                if let Some(b) = res.image {
                    ui.set_preview(to_image(b));
                }
                ui.set_preview_loading(false);
                if let Some((similar, g, f, file)) = self.current_file() {
                    let mut d = self.details_rows(similar, g, f, &file, res.details.as_ref());
                    if let Some(err) = &res.error {
                        d.insert(1, simple("Problem", err.clone(), ""));
                        ui.set_status_text(format!("{}: {err}", model::file_name(&file)).into());
                    }
                    ui.set_details(rows(d));
                }
            }
            1 => {
                if let Some(t) = &res.text {
                    ui.set_cmp_left_note(t.clone().into());
                }
                ui.set_cmp_left(res.image.map(to_image).unwrap_or_default());
            }
            _ => {
                if let Some(t) = &res.text {
                    ui.set_cmp_right_note(t.clone().into());
                }
                ui.set_cmp_right(res.image.map(to_image).unwrap_or_default());
            }
        }
    }

    fn card_opened(&self, similar: bool, row: usize, col: usize) {
        let path = {
            let sh = self.shared.borrow();
            let tab = sh.tab(similar);
            tab.file_at(row, col).map(|(g, f)| tab.groups[g].files[f].path.clone())
        };
        if let Some(p) = path {
            shell_open(&p);
        }
    }

    fn keep_current(&self) {
        if let Some((similar, g, f, _)) = self.current_file() {
            self.keep_only(similar, g, f);
        }
    }

    fn toggle_current(&self) {
        if let Some((similar, g, f, file)) = self.current_file() {
            let on = !self.shared.borrow().selected.contains(&file.file_id);
            self.set_marked(similar, g, f, on);
        }
    }

    fn compare_info(file: &dupelens_core::GroupFile) -> String {
        let mut s = format!("{}\n{} · modified {}", model::folder(file), fmt::size(file.size), fmt::date(file.mtime_ns));
        if let (Some(w), Some(h)) = (file.width, file.height) {
            s.push_str(&format!(" · {w} × {h}"));
        }
        if !dupelens_core::kinds::category_of(&file.path).has_preview() {
            s.push_str("\nNo picture preview for this kind of file; use Open to view it.");
        }
        s
    }

    fn compare_open(&self) {
        let Some((similar, g, f, file)) = self.current_file() else { return };
        let right = {
            let sh = self.shared.borrow();
            let grp = &sh.tab(similar).groups[g];
            let marked = sh.selected.contains(&file.file_id);
            grp.files
                .iter()
                .enumerate()
                .filter(|(i, x)| *i != f && x.physical != file.physical && (!marked || !sh.selected.contains(&x.file_id)))
                .map(|(i, _)| i)
                .next()
                .or_else(|| (0..grp.files.len()).find(|&i| i != f))
        };
        let Some(right) = right else { return };
        let cs = CompareState { similar, g, left: f, right };
        self.compare.set(Some(cs));
        self.show_compare(cs);
        self.ui().set_compare_visible(true);
    }

    fn show_compare(&self, cs: CompareState) {
        let (l, r, n) = {
            let sh = self.shared.borrow();
            let grp = &sh.tab(cs.similar).groups[cs.g];
            (grp.files[cs.left].clone(), grp.files[cs.right].clone(), grp.files.len())
        };
        let ui = self.ui();
        ui.set_compare_title(format!("Compare · {} {} · {} files", if cs.similar { "similar group" } else { "duplicate group" }, cs.g + 1, n).into());
        ui.set_cmp_left_title(model::file_name(&l).into());
        ui.set_cmp_right_title(model::file_name(&r).into());
        ui.set_cmp_left_info(Self::compare_info(&l).into());
        ui.set_cmp_right_info(Self::compare_info(&r).into());
        ui.set_cmp_can_next(n > 2);
        ui.set_cmp_left(self.shared.borrow().thumb(l.file_id).unwrap_or_default());
        ui.set_cmp_right(self.shared.borrow().thumb(r.file_id).unwrap_or_default());
        self.refresh_compare_marks(cs);
        for (slot, file, left) in [(1usize, &l, true), (2usize, &r, false)] {
            let cat = dupelens_core::kinds::category_of(&file.path);
            let note: &str = if cat.has_preview() {
                self.request_preview(slot, file.path.clone(), 1400, false);
                ""
            } else {
                if left {
                    ui.set_cmp_left(Image::default());
                } else {
                    ui.set_cmp_right(Image::default());
                }
                if (cat == dupelens_core::kinds::Category::Document && dupelens_core::doctext::supports(&file.path))
                    || (cat == dupelens_core::kinds::Category::Audio && dupelens_core::audio::supports(&file.path))
                {
                    self.request_preview(slot, file.path.clone(), 0, false);
                    "Reading the file…"
                } else {
                    "No picture preview for this kind of file."
                }
            };
            if left {
                ui.set_cmp_left_note(note.into());
            } else {
                ui.set_cmp_right_note(note.into());
            }
        }
    }

    fn refresh_compare_marks(&self, cs: CompareState) {
        let sh = self.shared.borrow();
        let Some(grp) = sh.tab(cs.similar).groups.get(cs.g) else { return };
        let (Some(l), Some(r)) = (grp.files.get(cs.left), grp.files.get(cs.right)) else { return };
        let (lm, rm) = (sh.selected.contains(&l.file_id), sh.selected.contains(&r.file_id));
        drop(sh);
        let ui = self.ui();
        ui.set_cmp_left_marked(lm);
        ui.set_cmp_right_marked(rm);
    }

    fn compare_next(&self) {
        let Some(mut cs) = self.compare.get() else { return };
        let n = self.shared.borrow().tab(cs.similar).groups.get(cs.g).map(|x| x.files.len()).unwrap_or(0);
        if n < 3 {
            return;
        }
        let mut next = cs.right;
        loop {
            next = (next + 1) % n;
            if next != cs.left {
                break;
            }
        }
        cs.right = next;
        self.compare.set(Some(cs));
        self.show_compare(cs);
    }

    fn compare_keep(&self, side: i32) {
        let Some(cs) = self.compare.get() else { return };
        let f = if side == 0 { cs.left } else { cs.right };
        self.keep_only(cs.similar, cs.g, f);
        self.refresh_compare_marks(cs);
    }

    fn compare_open_file(&self, side: i32) {
        let Some(cs) = self.compare.get() else { return };
        let path = {
            let sh = self.shared.borrow();
            sh.tab(cs.similar).groups.get(cs.g).and_then(|grp| grp.files.get(if side == 0 { cs.left } else { cs.right })).map(|x| x.path.clone())
        };
        if let Some(p) = path {
            shell_open(&p);
        }
    }

    // ----- folder tree on the Scan page -----
    fn refresh_folder_rows(&self) {
        let flat = self.folder_tree.borrow_mut().flatten(&self.settings.borrow());
        if *self.folder_rows.borrow() == flat {
            return;
        }
        let rows: Vec<FolderRow> = flat
            .iter()
            .map(|r| FolderRow {
                kind: r.kind,
                root: r.root as i32,
                label: r.label.clone().into(),
                path: r.path.clone().into(),
                depth: r.depth,
                expandable: r.expandable,
                expanded: r.expanded,
                checked: r.checked,
                enabled: r.enabled,
                note: r.note.clone().into(),
                subfolders: r.subfolders,
                protected: r.protected,
                protect_enabled: r.protect_enabled,
            })
            .collect();
        self.ui().set_folder_rows(ModelRc::new(VecModel::from(rows)));
        *self.folder_rows.borrow_mut() = flat;
    }

    fn folder_row(&self, i: i32) -> Option<folders::FlatRow> {
        self.folder_rows.borrow().get(i as usize).cloned()
    }

    fn folder_expand(&self, i: i32) {
        let Some(r) = self.folder_row(i) else { return };
        if !r.expandable {
            return;
        }
        let open = !r.expanded;
        let need_list = open && !self.folder_tree.borrow().has_children(&r.path);
        {
            let mut t = self.folder_tree.borrow_mut();
            if open {
                t.set_expanded(&r.path, true);
            } else {
                // closing forgets what was listed, so opening again shows folders created since
                t.collapse(&r.path);
            }
            if need_list {
                t.set_loading(&r.path);
            }
        }
        self.refresh_folder_rows();
        if need_list {
            let weak = self.ui.clone();
            std::thread::spawn(move || {
                let res = folders::list_subfolders(Path::new(&r.path));
                let _ = weak.upgrade_in_event_loop(move |_| {
                    if let Some(c) = ctx() {
                        c.folder_tree.borrow_mut().set_children(&r.path, res);
                        c.refresh_folder_rows();
                    }
                });
            });
        }
    }

    fn folder_check(&self, i: i32, include: bool) {
        let Some(r) = self.folder_row(i) else { return };
        if r.kind != 1 || !r.enabled {
            return;
        }
        self.settings.borrow_mut().set_included(&r.path, include);
        self.save_settings();
        self.refresh_folder_rows();
    }

    fn folder_subfolders(&self, i: i32, on: bool) {
        let Some(r) = self.folder_row(i) else { return };
        if r.kind != 0 {
            return;
        }
        self.settings.borrow_mut().set_subfolders(&r.path, on);
        self.save_settings();
        self.refresh_folder_rows();
    }

    // ----- scanning -----
    fn add_folder_path(&self, p: String) {
        {
            let mut s = self.settings.borrow_mut();
            if !s.folders.iter().any(|f| f.eq_ignore_ascii_case(&p)) {
                s.folders.push(p);
            }
        }
        self.save_settings();
        self.push_settings_to_ui();
    }

    fn start_scan(&self, after: After) {
        let ui = self.ui();
        if ui.get_busy() {
            return;
        }
        self.pull_settings_from_ui();
        let over = self.folders_override.borrow_mut().take();
        self.demo_scan.set(over.is_some());
        let folders = over.unwrap_or_else(|| self.settings.borrow().folders.clone());
        if folders.is_empty() {
            return;
        }
        let mut s = self.settings.borrow().clone();
        s.folders = folders;
        let roots: Vec<PathBuf> = s.folders.iter().map(PathBuf::from).collect();
        let auto_io = dupelens_core::storage::recommended_io_threads(&roots);
        let mut cfg = s.to_config(auto_io);
        cfg.physical_order = dupelens_core::storage::recommended_physical_order(&roots);
        cfg.walk_threads = dupelens_core::storage::recommended_walk_threads(&roots);
        if let Some(t) = &self.trace {
            t.log("scan_start", format!("roots={} io_threads={} similar={} full_verify={}", cfg.roots.len(), cfg.io_threads, cfg.similarity.is_some(), cfg.full_verify));
        }
        self.after.set(after);
        let cancel = CancelToken::new();
        *self.scan_cancel.borrow_mut() = Some(cancel.clone());
        *self.cancel_clicked.lock().unwrap() = None;
        ui.set_busy(true);
        ui.set_stopping(false);
        ui.set_progress(-1.0);
        ui.set_phase_text("Starting…".into());
        ui.set_progress_text("".into());
        ui.set_current_file("".into());
        ui.set_scan_summary("".into());
        self.refresh_selection_ui();
        self.jitter.borrow_mut().clear();
        self.last_tick.set(None);
        self.jitter_timer.restart();
        self.scan_started.set(Some(Instant::now()));
        let weak = self.ui.clone();
        let db = self.db_path.clone();
        std::thread::spawn(move || {
            let weak2 = weak.clone();
            let progress: ProgressFn = Arc::new(move |p: &Progress| {
                let p = p.clone();
                let _ = weak2.upgrade_in_event_loop(move |ui| {
                    let (phase, detail, ratio) = progress_texts(&p);
                    ui.set_phase_text(phase.into());
                    ui.set_progress_text(detail.into());
                    ui.set_progress(ratio);
                    ui.set_current_file(p.current.clone().unwrap_or_default().into());
                });
            });
            let res: CoreResult<ScanOutcome> = match Store::open(&db) {
                Ok(store) => run_scan(&store, &cfg, &cancel, Some(progress)),
                Err(e) => Err(e),
            };
            let _ = weak.upgrade_in_event_loop(move |_| {
                if let Some(c) = ctx() {
                    c.scan_finished(res);
                }
            });
        });
    }

    fn cancel_scan(&self) {
        let t = Instant::now();
        if let Some(c) = self.scan_cancel.borrow().as_ref() {
            *self.cancel_clicked.lock().unwrap() = Some(t);
            c.cancel();
            let ui = self.ui();
            ui.set_stopping(true);
            ui.set_phase_text("Stopping…".into());
            if let Some(tr) = &self.trace {
                tr.log("cancel_ui_ack_ms", format!("{:.3}", t.elapsed().as_secs_f64() * 1000.0));
            }
        }
    }

    fn scan_finished(&self, res: CoreResult<ScanOutcome>) {
        let ui = self.ui();
        ui.set_busy(false);
        ui.set_stopping(false);
        *self.scan_cancel.borrow_mut() = None;
        let elapsed = self.scan_started.get().map(|t| t.elapsed()).unwrap_or_default();
        if let Some(t) = &self.trace {
            if let Some(c) = *self.cancel_clicked.lock().unwrap() {
                t.log("cancel_to_engine_stop_ms", format!("{:.1}", c.elapsed().as_secs_f64() * 1000.0));
            }
            let mut j = self.jitter.borrow().clone();
            if !j.is_empty() {
                j.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let q = |p: f64| j[((j.len() as f64 - 1.0) * p) as usize];
                t.log("loop_interval_ms_p50_p95_p99_max", format!("{:.2} {:.2} {:.2} {:.2} n={}", q(0.5), q(0.95), q(0.99), j[j.len() - 1], j.len()));
            }
        }
        self.jitter_timer.stop();
        match res {
            Err(e) => {
                ui.set_scan_summary(format!("The scan stopped because of an error: {e}").into());
                if let Some(t) = &self.trace {
                    t.log("scan_error", e);
                }
            }
            Ok(out) if out.cancelled => {
                ui.set_scan_summary(format!("Scan cancelled after {:.1} s. Earlier results were kept.", elapsed.as_secs_f64()).into());
                ui.set_issue_count(0);
                if let Some(t) = &self.trace {
                    t.log("scan_cancelled", format!("{:.1}", elapsed.as_secs_f64() * 1000.0));
                }
                if self.quit_when_done.get() {
                    let _ = slint::quit_event_loop();
                }
            }
            Ok(out) => self.apply_outcome(out, elapsed),
        }
        self.refresh_selection_ui();
    }

    fn apply_outcome(&self, out: ScanOutcome, elapsed: Duration) {
        let ui = self.ui();
        let st = &out.stats;
        let free: u64 = out.exact_groups.iter().map(|g| g.recoverable_bytes).sum();
        let what = if self.demo_scan.get() { "the demo pictures" } else { "your folders" };
        let mut parts = vec![format!("Scanned {} ({}) in {:.1} s.", what, fmt::plural(st.files_seen, "file", "files"), elapsed.as_secs_f64())];
        parts.push(format!("{} found ({} can be freed).", fmt::plural(out.exact_groups.len() as u64, "exact group", "exact groups"), fmt::size(free)));
        if st.groups_proven_earlier > 0 {
            parts.push(format!(
                "{} had been compared byte by byte in an earlier scan and had not changed, so {} not read again (each file is re-read before it is removed).",
                fmt::plural(st.groups_proven_earlier, "group", "groups"),
                if st.groups_proven_earlier == 1 { "it was" } else { "they were" }
            ));
        }
        if self.settings.borrow().similar_on {
            let n = out.similar_groups.iter().filter(|g| g.basis == dupelens_core::SimilarBasis::Picture).count();
            parts.push(format!("{} of similar pictures.", fmt::plural(n as u64, "group", "groups")));
        }
        if self.settings.borrow().docs_similar_on {
            let n = out.similar_groups.iter().filter(|g| g.basis == dupelens_core::SimilarBasis::Text).count();
            parts.push(format!("{} of documents with the same text ({} read).", fmt::plural(n as u64, "group", "groups"), fmt::plural(st.docs_read, "document", "documents")));
            let skipped = st.docs_short + st.docs_unsupported + st.docs_failed;
            if skipped > 0 {
                parts.push(format!("{} had no usable text (too short, scanned pages, old Office formats or unreadable).", fmt::plural(skipped, "document", "documents")));
            }
        }
        if self.settings.borrow().audio_similar_on {
            let n = out.similar_groups.iter().filter(|g| g.basis == dupelens_core::SimilarBasis::Audio).count();
            parts.push(format!("{} of the same recording ({} listened to).", fmt::plural(n as u64, "group", "groups"), fmt::plural(st.audio_read, "track", "tracks")));
            let skipped = st.audio_short + st.audio_unsupported + st.audio_failed;
            if skipped > 0 {
                parts.push(format!("{} could not be matched (too short, a format that cannot be read such as WMA, APE or Opus, or damaged).", fmt::plural(skipped, "track", "tracks")));
            }
        }
        if self.settings.borrow().video_similar_on && dupelens_core::video::ffmpeg().is_some() {
            let n = out.similar_groups.iter().filter(|g| g.basis == dupelens_core::SimilarBasis::Video).count();
            parts.push(format!("{} of the same video ({} watched).", fmt::plural(n as u64, "group", "groups"), fmt::plural(st.video_read, "video", "videos")));
            let skipped = st.video_short + st.video_failed;
            if skipped > 0 {
                parts.push(format!("{} could not be matched (too short or unreadable).", fmt::plural(skipped, "video", "videos")));
            }
        }
        parts.push(format!(
            "Since the last scan: {} new, {} changed, {} renamed, {} gone. {} read from disk.",
            st.files_added.saturating_sub(st.files_renamed),
            st.files_changed,
            st.files_renamed,
            st.files_missing.saturating_sub(st.files_renamed),
            fmt::size(st.bytes_read)
        ));
        if st.cloud_skipped > 0 {
            parts.push(format!("{} stored only online were skipped.", fmt::plural(st.cloud_skipped, "file", "files")));
        }
        if st.decode_failed > 0 {
            parts.push(format!("{} could not be opened as pictures.", fmt::plural(st.decode_failed, "file", "files")));
        }
        ui.set_scan_summary(parts.join(" ").into());
        ui.set_issue_count(out.issues.len() as i32);
        ui.set_issue_rows(rows(out.issues.iter().map(|i| simple(i.path.display().to_string(), i.message.clone(), "")).collect()));
        ui.set_last_scan_text(format!("Last scan {}", fmt::unix_secs_date(chrono::Local::now().timestamp())).into());
        if let Some(t) = &self.trace {
            t.log("scan_done_ms", format!("{:.1}", elapsed.as_secs_f64() * 1000.0));
            t.log("scan_stats", format!("{:?} exact_groups={} similar_groups={}", out.stats, out.exact_groups.len(), out.similar_groups.len()));
        }
        let exact: Vec<GroupView> = out.exact_groups.iter().map(|g| exact_view(g, false)).collect();
        let similar: Vec<GroupView> = out.similar_groups.iter().map(|g| similar_view(g, false)).collect();
        self.rebuild_tabs(exact, similar);
        self.persist_outcome(Saved { time: chrono::Local::now().timestamp(), exact: out.exact_groups, similar: out.similar_groups, stats: out.stats });
        let _ = self.store.set_setting("last_scan", &chrono::Local::now().timestamp().to_string());
        match self.after.replace(After::Nothing) {
            After::ShowExact => {
                ui.set_page(1);
                self.page_changed(1);
            }
            After::Nothing if std::env::var("DUPELENS_AUTOSCROLL").is_ok() => {
                ui.set_page(1);
                self.page_changed(1);
                if let (Some(c), Some(secs)) = (ctx(), std::env::var("DUPELENS_AUTOSCROLL").ok().and_then(|v| v.parse::<u64>().ok())) {
                    start_autoscroll(c, secs, 800);
                }
                return;
            }
            After::ShowSimilar => {
                ui.set_page(2);
                self.page_changed(2);
            }
            After::Cleanup => {
                ui.set_page(1);
                self.page_changed(1);
                ui.set_rule_index(Rule::ALL.iter().position(|r| *r == Rule::KeepShortestPath).unwrap_or(0) as i32);
                self.apply_rule();
                self.review();
            }
            After::ChangesThenRescan => {
                let _ = self.store.set_setting("demo_scanned", "1");
                if let Ok(d) = demo::ensure(&self.data_dir) {
                    let done = demo::apply_changes(&d);
                    ui.set_status_text(format!("Simulated changes: {}.", if done.is_empty() { "none left to apply (reset the demo to repeat)".to_string() } else { done.join(", ") }).into());
                    *self.folders_override.borrow_mut() = Some(vec![d.to_string_lossy().to_string()]);
                    self.start_scan(After::Summary);
                }
            }
            After::Summary => {
                ui.set_page(0);
            }
            After::Nothing => {}
        }
        if self.quit_when_done.get() {
            let _ = slint::quit_event_loop();
        }
    }

    /// Deletes the saved results of the last session (and the saved ticks).
    fn forget_saved(&self) {
        let path = self.data_dir.join("last-outcome.json");
        let prev = self.persist_handle.borrow_mut().take();
        let _ = self.store.set_setting("selected_ids", "[]");
        let h = std::thread::spawn(move || {
            if let Some(p) = prev {
                let _ = p.join();
            }
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("tmp"));
        });
        *self.persist_handle.borrow_mut() = Some(h);
    }

    /// "Clear results": the lists, the ticks, the saved copy and the summary of the last scan are gone; nothing on disk is touched.
    fn clear_results(&self) {
        let ui = self.ui();
        if ui.get_busy() {
            return;
        }
        self.rebuild_tabs(vec![], vec![]);
        self.shared.borrow_mut().selected.clear();
        self.exact_model.notify.reset();
        self.similar_model.notify.reset();
        self.refresh_selection_ui();
        self.forget_saved();
        ui.set_scan_summary("".into());
        ui.set_issue_count(0);
        ui.set_last_scan_text("".into());
        ui.set_status_text("Results cleared. Nothing was changed on your disks.".into());
    }

    /// "Start fresh": clear the results and put the folders and choices of the Scan page back to their defaults.
    fn start_fresh(&self) {
        if self.ui().get_busy() {
            return;
        }
        self.clear_results();
        self.settings.borrow_mut().reset_scan_choices();
        self.save_settings();
        self.push_settings_to_ui();
        self.ui().set_status_text("Fresh start: no folders chosen, no results, options back to their defaults.".into());
    }

    fn persist_outcome(&self, saved: Saved) {
        if !self.settings.borrow().remember_results {
            self.forget_saved();
            return;
        }
        let path = self.data_dir.join("last-outcome.json");
        let prev = self.persist_handle.borrow_mut().take();
        let h = std::thread::spawn(move || {
            if let Some(p) = prev {
                let _ = p.join();
            }
            let tmp = path.with_extension("tmp");
            if let Ok(f) = std::fs::File::create(&tmp) {
                if serde_json::to_writer(std::io::BufWriter::new(f), &saved).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
        });
        *self.persist_handle.borrow_mut() = Some(h);
    }

    fn load_previous(&self) {
        if !self.settings.borrow().remember_results {
            self.forget_saved();
            return;
        }
        let path = self.data_dir.join("last-outcome.json");
        let ok = std::fs::metadata(&path).map(|m| m.len() < 200 * 1024 * 1024).unwrap_or(false);
        if !ok {
            return;
        }
        let weak = self.ui.clone();
        std::thread::spawn(move || {
            let saved: Option<Saved> = std::fs::File::open(&path).ok().and_then(|f| serde_json::from_reader(std::io::BufReader::new(f)).ok());
            if let Some(s) = saved {
                let _ = weak.upgrade_in_event_loop(move |_| {
                    if let Some(c) = ctx() {
                        if c.shared.borrow().exact.groups.is_empty() && c.shared.borrow().similar.groups.is_empty() {
                            let exact = s.exact.iter().map(|g| exact_view(g, true)).collect();
                            let similar = s.similar.iter().map(|g| similar_view(g, true)).collect();
                            let (ne, ns): (usize, usize) = (s.exact.len(), s.similar.len());
                            c.rebuild_tabs(exact, similar);
                            if let Some(t) = &c.trace {
                                t.log("restored_results", format!("{ne} exact groups, {ns} similar groups (timestamp = ms since start)"));
                            }
                            if let Some(raw) = c.store.get_setting("selected_ids").ok().flatten() {
                                if let Ok(ids) = serde_json::from_str::<Vec<i64>>(&raw) {
                                    let present: HashSet<i64> = ids.into_iter().collect();
                                    let mut sh = c.shared.borrow_mut();
                                    let valid: HashSet<i64> = sh.exact.groups.iter().chain(sh.similar.groups.iter()).flat_map(|g| g.files.iter().map(|f| f.file_id)).collect();
                                    sh.selected = present.into_iter().filter(|i| valid.contains(i)).collect();
                                }
                                c.exact_model.notify.reset();
                                c.similar_model.notify.reset();
                                c.refresh_selection_ui();
                            }
                            c.ui().set_scan_summary(format!("Showing the results of your last scan ({}). Scan again to refresh.", fmt::unix_secs_date(s.time)).into());
                        }
                    }
                });
            }
        });
    }


    // ----- folder import and tidy-up -----
    fn add_imported(&self, res: dupelens_core::Result<dupelens_core::import::Imported>) {
        let ui = self.ui();
        match res {
            Ok(imp) => {
                let n = imp.folders.len();
                {
                    let mut s = self.settings.borrow_mut();
                    for f in imp.folders {
                        let p = f.to_string_lossy().to_string();
                        if !s.folders.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                            s.folders.push(p);
                        }
                    }
                }
                self.save_settings();
                self.push_settings_to_ui();
                let mut msg = format!("{} added from {}.", fmt::plural(n as u64, "folder", "folders"), imp.source);
                if imp.missing > 0 {
                    msg.push_str(&format!(" {} listed there no longer exist.", fmt::plural(imp.missing as u64, "folder", "folders")));
                }
                ui.set_status_text(msg.into());
            }
            Err(e) => ui.set_status_text(e.to_string().into()),
        }
    }

    fn find_empty(&self) {
        let ui = self.ui();
        let (roots, excluded) = {
            let s = self.settings.borrow();
            let roots: Vec<PathBuf> = s.folders.iter().filter(|f| !s.is_shallow(f)).map(PathBuf::from).collect();
            let excluded: Vec<PathBuf> = s.excluded.iter().chain(&s.skip).map(PathBuf::from).collect();
            (roots, excluded)
        };
        if roots.is_empty() {
            ui.set_status_text("Empty folders are only looked for in folders scanned with their subfolders.".into());
            return;
        }
        ui.set_status_text("Looking for empty folders…".into());
        let weak = self.ui.clone();
        std::thread::spawn(move || {
            let res = dupelens_core::tidy::find_empty_folders(&roots, &excluded, &CancelToken::new());
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if let Some(c) = ctx() {
                    match res {
                        Ok(list) => {
                            ui.set_empty_summary(if list.is_empty() {
                                "No empty folders were found.".into()
                            } else {
                                format!("{} can be moved to the Recycle Bin. Each one is checked again right before it is touched.", fmt::plural(list.len() as u64, "empty folder", "empty folders")).into()
                            });
                            ui.set_empty_rows(rows(list.iter().map(|p| simple(p.display().to_string(), "", "")).collect()));
                            *c.empty_list.borrow_mut() = list;
                            ui.set_empty_visible(true);
                            ui.set_status_text("".into());
                        }
                        Err(e) => ui.set_status_text(e.to_string().into()),
                    }
                }
            });
        });
    }

    fn confirm_empty(&self) {
        let list = self.empty_list.borrow().clone();
        let ui = self.ui();
        ui.set_empty_visible(false);
        let weak = self.ui.clone();
        let db = self.db_path.clone();
        std::thread::spawn(move || {
            let rep = dupelens_core::tidy::remove_empty_folders(&list, false, &CancelToken::new());
            if let Ok(store) = Store::open(&db) {
                let detail = rep.skipped.iter().take(20).map(|(p, m)| format!("{}: {m}", p.display())).collect::<Vec<_>>().join("\n");
                let _ = store.add_history("Remove empty folders (Recycle Bin)", list.len() as i64, rep.removed.len() as i64, rep.skipped.len() as i64, None, &detail);
            }
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if let Some(c) = ctx() {
                    let tail = if rep.skipped.is_empty() { "" } else { " The rest were left alone." };
                    ui.set_report_summary(format!("{} of {} empty folders moved to the Recycle Bin.{}", rep.removed.len(), list.len(), tail).into());
                    ui.set_report_rows(rows(rep.skipped.iter().map(|(p, m)| simple(p.display().to_string(), format!("Skipped: {m}"), "")).collect()));
                    ui.set_report_visible(true);
                    c.refresh_history();
                }
            });
        });
    }

    // ----- protected folders and duplicate folders -----
    /// Apply the protected-folder list to the results: nothing in a protected folder stays marked, cards show it.
    fn sync_protection(&self, s: &AppSettings) {
        if *self.last_protected.borrow() == s.protected {
            return;
        }
        *self.last_protected.borrow_mut() = s.protected.clone();
        let paths: Vec<PathBuf> = s.protected.iter().map(PathBuf::from).collect();
        let prot = ProtectedFolders::new(&paths);
        {
            let mut sh = self.shared.borrow_mut();
            let ids: Vec<i64> = sh.exact.groups.iter().chain(sh.similar.groups.iter()).flat_map(|g| g.files.iter()).filter(|f| prot.contains(&f.path)).map(|f| f.file_id).collect();
            for id in ids {
                sh.selected.remove(&id);
            }
            sh.protected = prot;
        }
        self.exact_model.notify.reset();
        self.similar_model.notify.reset();
        self.refresh_selection_ui();
        self.save_selection();
        self.mark_folders_dirty();
    }

    fn folder_protect(&self, i: i32, on: bool) {
        let Some(r) = self.folder_row(i) else { return };
        if r.kind > 1 || !r.protect_enabled {
            return;
        }
        self.settings.borrow_mut().set_protected(&r.path, on);
        self.save_settings();
        self.push_settings_to_ui();
    }

    fn mark_folders_dirty(&self) {
        self.folder_dirty.set(true);
        self.compute_folder_matches();
    }

    /// Look for folders that are complete copies of other folders (on a worker thread: it asks the index how many files each
    /// folder holds).
    fn compute_folder_matches(&self) {
        if self.folder_busy.get() || !self.folder_dirty.get() {
            return;
        }
        self.folder_dirty.set(false);
        let files: Vec<GroupedFile> = {
            let sh = self.shared.borrow();
            sh.exact.groups.iter().enumerate().flat_map(|(gi, g)| g.files.iter().map(move |f| GroupedFile { id: f.file_id, path: f.path.clone(), size: f.size, group: gi })).collect()
        };
        if files.len() < 4 {
            self.set_folder_matches(vec![]);
            return;
        }
        let prot_paths: Vec<PathBuf> = self.settings.borrow().protected.iter().map(PathBuf::from).collect();
        self.folder_busy.set(true);
        self.ui().set_folder_matches_busy(true);
        let db = self.db_path.clone();
        let weak = self.ui.clone();
        std::thread::spawn(move || {
            let found = match Store::open(&db) {
                Ok(store) => {
                    let prot = ProtectedFolders::new(&prot_paths);
                    // a failed count never claims a match
                    dupfolders::find_duplicate_folders(&files, &|d: &Path| store.count_files_under(d).unwrap_or(u64::MAX), &prot)
                }
                Err(_) => vec![],
            };
            let _ = weak.upgrade_in_event_loop(move |_| {
                if let Some(c) = ctx() {
                    c.folder_busy.set(false);
                    c.ui().set_folder_matches_busy(false);
                    c.set_folder_matches(found);
                    if c.folder_dirty.get() {
                        c.compute_folder_matches();
                    }
                }
            });
        });
    }

    fn set_folder_matches(&self, found: Vec<FolderMatch>) {
        *self.folder_matches.borrow_mut() = found;
        self.folder_swapped.borrow_mut().clear();
        let n = self.folder_matches.borrow().len();
        self.ui().set_folder_count_text(if n == 0 { "".into() } else { n.to_string().into() });
        self.rebuild_folder_rows();
    }

    /// The ids a row would mark: the copy's files, or (after "remove the other one instead") the original's.
    fn folder_row_ids(&self, i: usize) -> Vec<i64> {
        let m = self.folder_matches.borrow();
        let Some(m) = m.get(i) else { return vec![] };
        if self.folder_swapped.borrow().contains(&i) { m.original_ids.clone() } else { m.file_ids.clone() }
    }

    fn rebuild_folder_rows(&self) {
        let ui = self.ui();
        let matches = self.folder_matches.borrow();
        let swapped = self.folder_swapped.borrow();
        let sh = self.shared.borrow();
        let (mut files, mut bytes) = (0usize, 0u64);
        let rows: Vec<FolderMatchRow> = matches
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let sw = swapped.contains(&i);
                let (go, stay, ids) = if sw { (&m.original, &m.copy, &m.original_ids) } else { (&m.copy, &m.original, &m.file_ids) };
                files += m.files;
                bytes += m.bytes;
                let marked = !ids.is_empty() && ids.iter().all(|id| sh.selected.contains(id));
                let how = if m.identical {
                    "is an exact copy of".to_string()
                } else {
                    format!("is part of (the other folder has {} more)", fmt::plural(m.extra_in_original, "file", "files"))
                };
                let mut summary = format!("{} · {}", fmt::plural(m.files as u64, "file", "files"), fmt::size(m.bytes));
                if m.other_places > 0 {
                    summary.push_str(&format!(" · the same files are also in {} more", fmt::plural(m.other_places as u64, "place", "places")));
                }
                FolderMatchRow {
                    copy: fmt::display_path(go).into(),
                    keep: fmt::display_path(stay).into(),
                    how: how.into(),
                    summary: summary.into(),
                    identical: m.identical,
                    marked,
                    swapped: sw,
                    can_swap: m.identical && !sh.protected.touches_dir(&m.original),
                }
            })
            .collect();
        let n = rows.len();
        drop((matches, swapped, sh));
        ui.set_folder_matches(ModelRc::new(VecModel::from(rows)));
        ui.set_folder_matches_summary(
            if n == 0 { "No duplicate folders".into() } else { format!("{} · {} · {} can be freed", fmt::plural(n as u64, "folder", "folders"), fmt::plural(files as u64, "file", "files"), fmt::size(bytes)).into() },
        );
    }

    fn folder_set_marked(&self, ids: &[i64], on: bool) {
        {
            let mut sh = self.shared.borrow_mut();
            for id in ids {
                if on {
                    sh.selected.insert(*id);
                } else {
                    sh.selected.remove(id);
                }
            }
        }
        self.exact_model.notify.reset();
        self.refresh_selection_ui();
        self.save_selection();
        self.rebuild_folder_rows();
    }

    fn folder_match_toggle(&self, i: i32) {
        let i = i as usize;
        let ids = self.folder_row_ids(i);
        if ids.is_empty() {
            return;
        }
        let marked = {
            let sh = self.shared.borrow();
            ids.iter().all(|id| sh.selected.contains(id))
        };
        self.folder_set_marked(&ids, !marked);
    }

    fn folder_match_swap(&self, i: i32) {
        let i = i as usize;
        let was_marked = {
            let ids = self.folder_row_ids(i);
            let sh = self.shared.borrow();
            !ids.is_empty() && ids.iter().all(|id| sh.selected.contains(id))
        };
        let old = self.folder_row_ids(i);
        {
            let mut sw = self.folder_swapped.borrow_mut();
            if !sw.remove(&i) {
                sw.insert(i);
            }
        }
        if was_marked {
            // the marks move from one folder to the other
            let new = self.folder_row_ids(i);
            let mut sh = self.shared.borrow_mut();
            for id in &old {
                sh.selected.remove(id);
            }
            sh.selected.extend(new);
            drop(sh);
            self.exact_model.notify.reset();
            self.refresh_selection_ui();
            self.save_selection();
        }
        self.rebuild_folder_rows();
    }

    fn folder_match_open(&self, i: i32) {
        let i = i as usize;
        let path = {
            let m = self.folder_matches.borrow();
            m.get(i).map(|m| if self.folder_swapped.borrow().contains(&i) { m.original.clone() } else { m.copy.clone() })
        };
        if let Some(p) = path {
            shell_open(&p);
        }
    }

    fn folder_mark_all(&self, on: bool) {
        let n = self.folder_matches.borrow().len();
        let ids: Vec<i64> = (0..n).flat_map(|i| self.folder_row_ids(i)).collect();
        self.folder_set_marked(&ids, on);
    }

    // ----- licence -----
    fn refresh_license_ui(&self) {
        self.entitlement.borrow_mut().roll(today());
        {
            let e = self.entitlement.borrow();
            let ui = self.ui();
            ui.set_licensed(e.is_licensed());
            ui.set_license_banner(e.banner().into());
            ui.set_license_info(e.about_text().into());
        }
        self.update_plan_block();
    }

    /// The review dialog's "not allowed" message (empty when the removal is allowed). The demo pictures are exempt.
    fn update_plan_block(&self) {
        let n = self.plan.borrow().as_ref().map(|p| p.items.len()).unwrap_or(0);
        let reason = if self.demo_scan.get() { String::new() } else { self.entitlement.borrow().block_reason(n) };
        let trim = match self.entitlement.borrow().remaining() {
            Some(r) if !reason.is_empty() && r > 0 => format!("Remove only the first {r} files"),
            _ => String::new(),
        };
        let ui = self.ui();
        ui.set_plan_trim_label(trim.into());
        ui.set_plan_blocked(reason.into());
    }

    fn activate_key(&self) {
        let ui = self.ui();
        let text = ui.get_key_text().to_string();
        match dupelens_core::license::verify(&text) {
            Ok(l) => {
                let _ = std::fs::write(self.data_dir.join(licensing::KEY_FILE), text.trim());
                let who = if l.name.is_empty() { "you".to_string() } else { l.name.clone() };
                self.entitlement.borrow_mut().set_license(Some(l));
                ui.set_key_error("".into());
                ui.set_key_text("".into());
                ui.set_key_visible(false);
                self.refresh_license_ui();
                ui.set_status_text(format!("Thank you! Licensed to {who}. Removal is now unlimited.").into());
            }
            Err(e) => ui.set_key_error(e.to_string().into()),
        }
    }

    fn remove_license(&self) {
        let _ = std::fs::remove_file(self.data_dir.join(licensing::KEY_FILE));
        self.entitlement.borrow_mut().set_license(None);
        self.refresh_license_ui();
        self.ui().set_status_text("The key was removed from this PC.".into());
    }

    // ----- review and act -----
    fn review(&self) {
        let t0 = Instant::now();
        self.review_inner();
        self.timed("callback_review_ms", t0);
    }

    /// Rows, summary and warning of the review dialog, from the current plan.
    fn fill_plan_ui(&self, similar: bool) {
        let ui = self.ui();
        let plan_ref = self.plan.borrow();
        let Some(plan) = plan_ref.as_ref() else { return };
            let n = plan.items.len();
            let shown: Vec<SimpleRow> = plan.items.iter().take(4000).map(|i| simple(fmt::display_path(&i.path), format!("{}{}", fmt::size(i.size), if i.exact { " · identical to a copy that stays" } else { " · similar, not identical" }), "")).collect();
            let more = n.saturating_sub(4000);
            let mut shown = shown;
            if more > 0 {
                shown.push(simple(format!("…and {more} more files"), "", ""));
            }
            ui.set_plan_rows(rows(shown));
            // where Windows has no Recycle Bin (network shares, USB drives) people must know it up front
            let mut roots: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
            let mut no_bin = 0usize;
            for it in &plan.items {
                let key = dupelens_core::storage::shell_path(&it.path).components().take(3).collect::<PathBuf>().to_string_lossy().to_lowercase();
                let local = *roots.entry(key).or_insert_with(|| dupelens_core::storage::recycle_bin_supported(&it.path));
                if !local {
                    no_bin += 1;
                }
            }
            let mut text = format!("{} ({}) will be removed. Every group keeps at least one copy.", fmt::plural(n as u64, "file", "files"), fmt::size(plan.total_bytes));
            if no_bin > 0 {
                text.push_str(&format!(
                    " {} on a network or removable drive, where Windows has no Recycle Bin; with the recommended option they stay restorable from History.",
                    if no_bin == n { "All of them are".to_string() } else { format!("{no_bin} of them are") }
                ));
            }
            ui.set_plan_summary(text.into());
            ui.set_plan_warning(if similar { "These files are similar, not identical. Look at them side by side first; once removed, the difference cannot be told from the content.".into() } else { "".into() });
    }

    /// Free version: remove only as many files as are still allowed today.
    fn trim_plan(&self) {
        let Some(r) = self.entitlement.borrow().remaining() else { return };
        if let Some(plan) = self.plan.borrow_mut().as_mut() {
            plan.keep_first(r as usize);
        }
        if let Some(similar) = self.active_tab() {
            self.fill_plan_ui(similar);
        }
        self.update_plan_block();
    }

    /// One click: mark the extra copies by the chosen rule and open the review.
    fn clean_all(&self) {
        self.apply_rule_inner();
        if self.ui().get_has_selection() {
            self.review();
        }
    }

    fn review_inner(&self) {
        let Some(similar) = self.active_tab() else { return };
        let ui = self.ui();
        let result = {
            let sh = self.shared.borrow();
            let tab = sh.tab(similar);
            let groups: Vec<PlanGroup> = tab
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| PlanGroup {
                    id: i as u64 + 1,
                    exact: g.exact,
                    verified_now: g.exact && !g.stale && g.verification == Some(dupelens_core::Verification::ByteIdentical),
                    files: &g.files,
                })
                .collect();
            actions::build_plan_protected(&groups, &sh.selected, ActionKind::Hold, &|p| sh.protected.contains(p))
        };
        match result {
            Err(e) => {
                ui.set_plan_rows(rows(vec![]));
                ui.set_plan_summary("This selection cannot be used.".into());
                ui.set_plan_warning(e.to_string().into());
                *self.plan.borrow_mut() = None;
            }
            Ok(plan) => {
                *self.plan.borrow_mut() = Some(plan);
                self.fill_plan_ui(similar);
            }
        }
        ui.set_action_index(0);
        ui.set_perm_confirmed(false);
        ui.set_move_dest(self.settings.borrow().last_move_dest.clone().into());
        ui.set_executing(false);
        self.update_plan_block();
        ui.set_plan_visible(true);
    }

    fn confirm_plan(&self) {
        let ui = self.ui();
        let Some(mut plan) = self.plan.borrow().clone() else { return };
        self.entitlement.borrow_mut().roll(today());
        if !self.demo_scan.get() && !self.entitlement.borrow().allows(plan.items.len()) {
            self.update_plan_block();
            return;
        }
        plan.batch_label = format!("Removed {}", chrono::Local::now().format("%Y-%m-%d %H.%M.%S"));
        plan.holding_preferred = Some(self.data_dir.join("Removed files"));
        plan.kind = match ui.get_action_index() {
            1 => ActionKind::Recycle,
            2 => {
                let dest = ui.get_move_dest().to_string();
                if dest.trim().is_empty() {
                    return;
                }
                self.settings.borrow_mut().last_move_dest = dest.clone();
                self.save_settings();
                ActionKind::Move { dest: PathBuf::from(dest) }
            }
            3 => {
                if !ui.get_perm_confirmed() {
                    return;
                }
                ActionKind::DeletePermanently
            }
            _ => ActionKind::Hold,
        };
        let cancel = CancelToken::new();
        *self.exec_cancel.borrow_mut() = Some(cancel.clone());
        ui.set_executing(true);
        ui.set_exec_progress(-1.0);
        ui.set_exec_text("Checking each file again before touching it…".into());
        let weak = self.ui.clone();
        let db = self.db_path.clone();
        std::thread::spawn(move || {
            let store = Store::open(&db).ok();
            let w2 = weak.clone();
            let mut last = Instant::now() - Duration::from_secs(1);
            let report = actions::execute(&plan, store.as_ref(), &cancel, |i, total, path| {
                if last.elapsed() >= Duration::from_millis(60) {
                    last = Instant::now();
                    let text = format!("{} of {} · {}", i + 1, total, fmt::display_path(path));
                    let ratio = i as f32 / total.max(1) as f32;
                    let _ = w2.upgrade_in_event_loop(move |ui| {
                        ui.set_exec_text(text.into());
                        ui.set_exec_progress(ratio);
                    });
                }
            });
            let _ = weak.upgrade_in_event_loop(move |_| {
                if let Some(c) = ctx() {
                    c.exec_finished(plan, report);
                }
            });
        });
    }

    fn exec_finished(&self, plan: ActionPlan, report: ActionReport) {
        let ui = self.ui();
        *self.exec_cancel.borrow_mut() = None;
        ui.set_executing(false);
        ui.set_plan_visible(false);
        let removed: HashSet<PathBuf> = report.items.iter().filter(|i| i.outcome == ItemOutcome::Done).map(|i| i.path.clone()).collect();
        if !self.demo_scan.get() {
            let q = {
                let mut e = self.entitlement.borrow_mut();
                e.roll(today());
                e.record(removed.len());
                e.quota()
            };
            dupelens_core::quota::save(dupelens_core::quota::REG_SUBKEY, &q);
            self.refresh_license_ui();
        }
        {
            let mut sh = self.shared.borrow_mut();
            for similar in [false, true] {
                let tab = sh.tab_mut(similar);
                for g in tab.groups.iter_mut() {
                    g.files.retain(|f| !removed.contains(&f.path));
                }
                tab.groups.retain(|g| g.distinct_physical() >= 2);
                tab.rebuild();
            }
            let present: HashSet<i64> = sh.exact.groups.iter().chain(sh.similar.groups.iter()).flat_map(|g| g.files.iter().map(|f| f.file_id)).collect();
            sh.selected.retain(|id| present.contains(id));
            sh.clear_thumbs();
        }
        self.exact_model.notify.reset();
        self.similar_model.notify.reset();
        self.refresh_summaries();
        self.save_selection();
        self.mark_folders_dirty();
        let mut summary = format!("{} of {} files removed.", report.succeeded, plan.items.len());
        let held = report.held + report.held_no_recycle_bin;
        if held > 0 {
            summary.push_str(&format!(
                " {} moved to a \"DupeLens Removed Files\" folder on the same drive; restore them any time from History.",
                fmt::plural(held as u64, "file was", "files were")
            ));
        }
        if report.held_no_recycle_bin > 0 {
            summary.push_str(&format!(" ({} of them are on a drive without a Windows Recycle Bin.)", report.held_no_recycle_bin));
        }
        if report.recycled > 0 {
            summary.push_str(&format!(" {} in the Windows Recycle Bin.", fmt::plural(report.recycled as u64, "file is", "files are")));
        }
        if matches!(plan.kind, ActionKind::DeletePermanently) && report.succeeded > 0 {
            summary.push_str(" They were deleted permanently.");
        }
        if matches!(plan.kind, ActionKind::Move { .. }) && report.succeeded > 0 {
            summary.push_str(" They were moved to the folder you chose.");
        }
        if report.skipped > 0 {
            summary.push_str(&format!(" {} skipped because they changed or were no longer identical.", report.skipped));
        }
        if report.failed > 0 {
            summary.push_str(&format!(" {} could not be handled; nothing was deleted for those.", report.failed));
        }
        if report.cancelled {
            summary.push_str(&format!(" You stopped it; {} were not attempted.", report.not_attempted));
        }
        ui.set_report_summary(summary.into());
        ui.set_report_rows(rows(
            report
                .items
                .iter()
                .filter_map(|i| match &i.outcome {
                    ItemOutcome::Done => None,
                    ItemOutcome::Skipped(r) => Some(simple(fmt::display_path(&i.path), format!("Skipped: {r}"), "")),
                    ItemOutcome::Failed(r) => Some(simple(fmt::display_path(&i.path), format!("Failed: {r}"), "")),
                    ItemOutcome::NotAttempted => Some(simple(fmt::display_path(&i.path), "Not attempted (stopped)", "")),
                })
                .collect(),
        ));
        ui.set_report_visible(true);
        self.refresh_history();
        self.persist_current();
    }

    fn persist_current(&self) {
        let sh = self.shared.borrow();
        let mk = |tab: &model::TabData| -> Vec<(bool, u64, Option<dupelens_core::Verification>, u32, Vec<dupelens_core::GroupFile>, Option<u8>, Option<u8>, Option<u8>)> {
            tab.groups.iter().map(|g| (g.exact, g.size, g.verification.clone(), g.max_distance, g.files.clone(), g.text_percent, g.audio_percent, g.video_percent)).collect()
        };
        let exact: Vec<ExactGroup> = mk(&sh.exact)
            .into_iter()
            .enumerate()
            .map(|(i, (_, size, ver, _, files, _, _, _))| {
                let phys: HashSet<&str> = files.iter().map(|f| f.physical.as_str()).collect();
                ExactGroup { id: i as u64 + 1, size, hash_hex: String::new(), verification: ver.unwrap_or(dupelens_core::Verification::HashOnly), recoverable_bytes: (phys.len() as u64).saturating_sub(1) * size, files }
            })
            .collect();
        let similar: Vec<SimilarGroup> = mk(&sh.similar).into_iter().enumerate().map(|(i, (_, _, _, md, files, tp, ap, vp))| SimilarGroup {
                id: i as u64 + 1,
                threshold: 0,
                max_distance: md,
                files,
                basis: if vp.is_some() {
                    dupelens_core::SimilarBasis::Video
                } else if ap.is_some() {
                    dupelens_core::SimilarBasis::Audio
                } else if tp.is_some() {
                    dupelens_core::SimilarBasis::Text
                } else {
                    dupelens_core::SimilarBasis::Picture
                },
                text_percent: tp,
                audio_percent: ap,
                video_percent: vp,
            })
            .collect();
        drop(sh);
        self.persist_outcome(Saved { time: chrono::Local::now().timestamp(), exact, similar, stats: ScanStats::default() });
    }

    fn refresh_history(&self) {
        let list = self.store.list_history(200).unwrap_or_default();
        let ui = self.ui();
        let v: Vec<HistoryRow> = list
            .iter()
            .map(|h| {
                let held = h
                    .batch
                    .and_then(|b| self.store.held_summary(b).ok())
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, bytes)| format!("{} ({}) can still be restored", fmt::plural(n, "file", "files"), fmt::size(bytes)))
                    .unwrap_or_default();
                HistoryRow {
                    title: format!("{} · {}", fmt::unix_secs_date(h.ts), h.action).into(),
                    sub: format!("{} requested · {} done · {} not done{}", h.requested, h.succeeded, h.failed, h.destination.as_ref().map(|d| format!(" · to {d}")).unwrap_or_default()).into(),
                    note: h.detail.lines().next().unwrap_or("").to_string().into(),
                    held: held.into(),
                }
            })
            .collect();
        ui.set_history_rows(ModelRc::new(VecModel::from(v)));
        self.history_ids.replace(list.iter().map(|h| h.id).collect());
        self.history_batches.replace(list.iter().map(|h| h.batch).collect());
    }

    fn ask(&self, title: &str, text: String, button: &str, action: Box<dyn Fn()>) {
        let ui = self.ui();
        ui.set_confirm_title(title.into());
        ui.set_confirm_text(text.into());
        ui.set_confirm_button(button.into());
        *self.pending_confirm.borrow_mut() = Some(action);
        ui.set_confirm_visible(true);
    }

    fn run_batch(&self, batch: i64, purge: bool) {
        let ui = self.ui();
        ui.set_status_text(if purge { "Deleting held files…".into() } else { "Restoring files…".into() });
        let weak = self.ui.clone();
        let db = self.db_path.clone();
        std::thread::spawn(move || {
            let res = Store::open(&db).and_then(|s| if purge { dupelens_core::holding::purge(&s, batch) } else { dupelens_core::holding::restore(&s, batch) });
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if let Some(c) = ctx() {
                    match res {
                        Ok(r) => {
                            let verb = if purge { "deleted permanently" } else { "restored to where they were" };
                            let mut s = format!("{} {}.", fmt::plural(r.done as u64, "file", "files"), verb);
                            if !r.failed.is_empty() {
                                s.push_str(&format!(" {} could not be handled.", r.failed.len()));
                            }
                            if !purge && r.done > 0 {
                                s.push_str(" Scan again to see them in the results.");
                            }
                            ui.set_report_summary(s.into());
                            ui.set_report_rows(rows(r.failed.iter().map(|(p, e)| simple(fmt::display_path(p), e.clone(), "")).collect()));
                            ui.set_report_visible(true);
                        }
                        Err(e) => ui.set_status_text(e.to_string().into()),
                    }
                    ui.set_status_text("".into());
                    c.refresh_history();
                }
            });
        });
    }
}

fn main() {
    // helper mode: the program started by itself to read the text of one PDF (see dupelens_core::doctext)
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--extract-text" {
        std::process::exit(dupelens_core::doctext::helper_main(Path::new(&args[2])));
    }
    let t0 = Instant::now();
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("index.db");
    let store = Store::open(&db_path).expect("open index");
    let settings: AppSettings = store.get_setting("app").ok().flatten().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();

    let stored_key = std::fs::read_to_string(dir.join(licensing::KEY_FILE)).ok();
    let stored_quota = dupelens_core::quota::load(dupelens_core::quota::REG_SUBKEY);
    let ui = AppWindow::new().expect("window");
    let shared = Rc::new(RefCell::new(Shared::default()));
    let exact_model = ResultsModel::new(shared.clone(), false);
    let similar_model = ResultsModel::new(shared.clone(), true);
    let em: Rc<dyn Model<Data = GridRow>> = exact_model.clone();
    let sm: Rc<dyn Model<Data = GridRow>> = similar_model.clone();
    ui.set_exact_model(ModelRc::from(em));
    ui.set_similar_model(ModelRc::from(sm));
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    {
        use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
        let weak = ui.as_weak();
        let was_minimized = Rc::new(Cell::new(false));
        ui.window().on_winit_window_event(move |_, ev| {
            match ev {
                winit::event::WindowEvent::Occluded(false) | winit::event::WindowEvent::Focused(true) => force_full_repaint(&weak),
                winit::event::WindowEvent::Resized(size) => {
                    if size.width == 0 || size.height == 0 {
                        was_minimized.set(true);
                    } else if was_minimized.replace(false) {
                        force_full_repaint(&weak);
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }
    ui.set_rules(strs(&Rule::ALL.iter().map(|r| r.label().to_string()).collect::<Vec<_>>()));
    ui.set_data_folder_text(format!("Everything DupeLens remembers (settings, the file index and history) is stored in {}.", dir.display()).into());

    let thumb_q: ThumbQueue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
    for _ in 0..THUMB_WORKERS {
        spawn_thumb_worker(thumb_q.clone(), ui.as_weak());
    }
    let preview_seq: Arc<[AtomicU64; 3]> = Arc::new([AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)]);
    let (preview_tx, preview_rx) = channel::<PreviewReq>();
    spawn_preview_worker(preview_rx, preview_seq.clone(), ui.as_weak());

    let c = Rc::new(Ctx {
        ui: ui.as_weak(),
        store,
        db_path,
        data_dir: dir.clone(),
        settings: RefCell::new(settings),
        shared,
        exact_model,
        similar_model,
        scan_cancel: RefCell::new(None),
        exec_cancel: RefCell::new(None),
        cancel_clicked: Arc::new(Mutex::new(None)),
        cur_path: RefCell::new(None),
        thumb_q,
        preview_tx,
        preview_seq,
        compare: Cell::new(None),
        plan: RefCell::new(None),
        after: Cell::new(After::Nothing),
        folders_override: RefCell::new(None),
        folder_tree: RefCell::new(folders::FolderTree::default()),
        folder_rows: RefCell::new(vec![]),
        last_protected: RefCell::new(vec![]),
        folder_matches: RefCell::new(vec![]),
        folder_swapped: RefCell::new(HashSet::new()),
        folder_dirty: Cell::new(false),
        folder_busy: Cell::new(false),
        entitlement: RefCell::new(licensing::Entitlement::new(stored_key, stored_quota, today())),
        trace: Trace::from_env(t0),
        jitter: RefCell::new(vec![]),
        jitter_timer: Timer::default(),
        last_tick: Cell::new(None),
        scan_started: Cell::new(None),
        quit_when_done: Cell::new(false),
        demo_scan: Cell::new(false),
        history_ids: RefCell::new(vec![]),
        empty_list: RefCell::new(vec![]),
        persist_handle: RefCell::new(None),
        history_batches: RefCell::new(vec![]),
        pending_confirm: RefCell::new(None),
    });
    CTX.with(|x| *x.borrow_mut() = Some(c.clone()));
    wire(&ui, &c);
    c.push_settings_to_ui();
    c.refresh_history();
    ui.set_status_text(format!("Index: {} files remembered", c.store.file_count().unwrap_or(0)).into());
    if let Some(ts) = c.store.get_setting("last_scan").ok().flatten().and_then(|s| s.parse::<i64>().ok()) {
        ui.set_last_scan_text(format!("Last scan {}", fmt::unix_secs_date(ts)).into());
    }
    c.load_previous();

    // Test hooks: synthetic result sets and a programmatic scroll, used only by the performance harness.
    if let Some(n) = std::env::var("DUPELENS_SYNTHETIC").ok().and_then(|v| v.parse::<usize>().ok()) {
        let mut groups = Vec::with_capacity(n);
        for g in 0..n {
            let files = (0..3)
                .map(|k| dupelens_core::GroupFile {
                    file_id: (g * 3 + k) as i64 + 1,
                    path: PathBuf::from(format!("C:\\synthetic\\album{:05}\\group{:07}\\copy{}.jpg", g / 100, g, k)),
                    size: 1_000_000 + (g as u64 % 5000),
                    mtime_ns: 1_700_000_000_000_000_000 + g as i64 * 1_000_000_000,
                    physical: format!("syn:{g}:{k}"),
                    width: None,
                    height: None,
                    distance: None,
                })
                .collect();
            groups.push(GroupView { exact: true, size: 1_000_000 + (g as u64 % 5000), verification: Some(dupelens_core::Verification::ByteIdentical), max_distance: 0, stale: false, files, text_percent: None, audio_percent: None, video_percent: None });
        }
        c.rebuild_tabs(groups, vec![]);
        ui.set_page(1);
        c.refresh_selection_ui();
        if let Some(t) = &c.trace {
            t.log("synthetic_groups", n);
        }
        if let Some(secs) = std::env::var("DUPELENS_AUTOSCROLL").ok().and_then(|v| v.parse::<u64>().ok()) {
            start_autoscroll(c.clone(), secs, 1500);
        }
    }

    // Automation hooks used by the benchmark harness (no effect for normal use).
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--scan") {
        if let Some(folder) = args.get(i + 1) {
            let mut s = c.settings.borrow_mut();
            s.folders = vec![folder.clone()];
            s.similar_on = args.iter().any(|a| a == "--similar");
            s.full_verify = args.iter().any(|a| a == "--full-verify");
            drop(s);
            c.push_settings_to_ui();
            c.quit_when_done.set(args.iter().any(|a| a == "--quit-when-done"));
            let cancel_after: Option<u64> = args.iter().position(|a| a == "--cancel-after-ms").and_then(|j| args.get(j + 1)).and_then(|v| v.parse().ok());
            let c2 = c.clone();
            Timer::single_shot(Duration::from_millis(300), move || {
                c2.start_scan(After::Nothing);
                if let Some(ms) = cancel_after {
                    let c3 = c2.clone();
                    Timer::single_shot(Duration::from_millis(ms), move || c3.cancel_scan());
                }
            });
        }
    }

    if args.iter().any(|a| a == "--find-empty") {
        let c2 = c.clone();
        Timer::single_shot(Duration::from_millis(600), move || c2.find_empty());
    }

    ui.show().expect("show");
    if let Some(t) = &c.trace {
        t.log("window_shown_ms", format!("{:.1}", t0.elapsed().as_secs_f64() * 1000.0));
    }
    let c2 = c.clone();
    Timer::single_shot(Duration::from_millis(0), move || {
        if let Some(t) = &c2.trace {
            t.log("first_event_loop_turn_ms", "");
        }
    });
    slint::run_event_loop().expect("event loop");
    if let Some(cancel) = c.scan_cancel.borrow().as_ref() {
        cancel.cancel();
    }
    // let a pending results save finish so closing right after a scan never loses it
    if let Some(h) = c.persist_handle.borrow_mut().take() {
        let _ = h.join();
    }
    if let Some(t) = &c.trace {
        t.log("exit", "");
    }
}

/// Test hook: scroll the exact-duplicates grid programmatically, then report event-loop timing and the
/// thumbnail pipeline state after it settles.
fn start_autoscroll(c: Rc<Ctx>, secs: u64, delay_ms: u64) {
    Timer::single_shot(Duration::from_millis(delay_ms), move || {
        c.jitter.borrow_mut().clear();
        c.last_tick.set(None);
        c.jitter_timer.restart();
        let start = Instant::now();
        let c3 = c.clone();
        let scroller = Rc::new(Timer::default());
        let s2 = scroller.clone();
        scroller.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let ui = c3.ui();
            let y = ui.get_exact_scroll_y();
            ui.set_exact_scroll_y(y - 60.0);
            if start.elapsed() > Duration::from_secs(secs) {
                s2.stop();
                c3.jitter_timer.stop();
                let mut j = c3.jitter.borrow().clone();
                j.sort_by(|a, b| a.partial_cmp(b).unwrap());
                if let Some(t) = &c3.trace {
                    if !j.is_empty() {
                        let q = |p: f64| j[((j.len() as f64 - 1.0) * p) as usize];
                        t.log("scroll_loop_interval_ms_p50_p95_p99_max", format!("{:.2} {:.2} {:.2} {:.2} n={} final_scroll_y={}", q(0.5), q(0.95), q(0.99), j[j.len() - 1], j.len(), ui.get_exact_scroll_y()));
                    }
                }
                let c4 = c3.clone();
                Timer::single_shot(Duration::from_millis(4000), move || {
                    if let Some(t) = &c4.trace {
                        let sh = c4.shared.borrow();
                        let queued = c4.thumb_q.0.lock().unwrap().len();
                        t.log("thumb_state_after_settle", format!("pending={} failed={} queued={}", sh.pending.len(), sh.failed.len(), queued));
                    }
                    if std::env::var("DUPELENS_AUTOQUIT").is_ok() {
                        let _ = slint::quit_event_loop();
                    }
                });
            }
        });
        std::mem::forget(scroller);
    });
}

fn wire(ui: &AppWindow, c: &Rc<Ctx>) {
    let w = ui.as_weak();

    {
        let c = c.clone();
        ui.on_import_photos(move || {
            let weak = c.ui.clone();
            std::thread::spawn(move || {
                let res = dupelens_core::import::windows_photos_folders();
                let _ = weak.upgrade_in_event_loop(move |_| {
                    if let Some(c) = ctx() {
                        c.add_imported(res);
                    }
                });
            });
        });
    }
    {
        let c = c.clone();
        ui.on_import_lightroom(move || {
            let weak = c.ui.clone();
            std::thread::spawn(move || {
                if let Some(p) = rfd::FileDialog::new().set_title("Choose a Lightroom catalog").add_filter("Lightroom catalog", &["lrcat"]).pick_file() {
                    let res = dupelens_core::import::lightroom_folders(&p);
                    let _ = weak.upgrade_in_event_loop(move |_| {
                        if let Some(c) = ctx() {
                            c.add_imported(res);
                        }
                    });
                }
            });
        });
    }
    {
        let c = c.clone();
        ui.on_find_empty(move || c.find_empty());
    }
    {
        let c = c.clone();
        ui.on_confirm_empty(move || c.confirm_empty());
    }
    {
        let c = c.clone();
        ui.on_add_folder(move || {
            let weak = c.ui.clone();
            std::thread::spawn(move || {
                if let Some(p) = rfd::FileDialog::new().set_title("Choose a folder to scan").pick_folder() {
                    let _ = weak.upgrade_in_event_loop(move |_| {
                        if let Some(c) = ctx() {
                            c.add_folder_path(p.to_string_lossy().to_string());
                        }
                    });
                }
            });
        });
    }
    {
        let c = c.clone();
        ui.on_clear_results(move || c.clear_results());
    }
    {
        let c = c.clone();
        ui.on_start_fresh(move || c.start_fresh());
    }
    {
        let c = c.clone();
        ui.on_remove_folder(move |i| {
            c.settings.borrow_mut().remove_folder(i as usize);
            c.save_settings();
            c.push_settings_to_ui();
        });
    }
    {
        let c = c.clone();
        ui.on_folder_expand(move |i| c.folder_expand(i));
    }
    {
        let c = c.clone();
        ui.on_folder_check(move |i, v| c.folder_check(i, v));
    }
    {
        let c = c.clone();
        ui.on_folder_subfolders(move |i, v| c.folder_subfolders(i, v));
    }
    {
        let c = c.clone();
        ui.on_start_scan(move || c.start_scan(After::Nothing));
    }
    {
        let c = c.clone();
        ui.on_cancel_scan(move || c.cancel_scan());
    }
    {
        let c = c.clone();
        ui.on_starter_task(move |i| {
            let ui = c.ui();
            let demo_dir = match demo::ensure(&c.data_dir) {
                Ok(d) => d,
                Err(e) => {
                    ui.set_scan_summary(e.into());
                    return;
                }
            };
            let folder = demo_dir.to_string_lossy().to_string();
            *c.folders_override.borrow_mut() = Some(vec![folder]);
            match i {
                0 => {
                    ui.set_similar_on(false);
                    c.pull_settings_from_ui();
                    c.start_scan(After::ShowExact);
                }
                1 => {
                    ui.set_similar_on(true);
                    ui.set_strictness(8);
                    c.pull_settings_from_ui();
                    c.start_scan(After::ShowSimilar);
                }
                2 => {
                    ui.set_similar_on(false);
                    c.pull_settings_from_ui();
                    let first = c.store.get_setting("demo_scanned").ok().flatten().is_none();
                    if first {
                        c.start_scan(After::ChangesThenRescan);
                    } else {
                        let done = demo::apply_changes(&demo_dir);
                        ui.set_status_text(format!("Simulated changes: {}.", if done.is_empty() { "none left (reset the demo to repeat)".to_string() } else { done.join(", ") }).into());
                        c.start_scan(After::Summary);
                    }
                }
                _ => {
                    ui.set_similar_on(false);
                    c.pull_settings_from_ui();
                    c.start_scan(After::Cleanup);
                }
            }
        });
    }
    {
        let c = c.clone();
        ui.on_show_issues(move || c.ui().set_issues_visible(true));
    }
    {
        let c = c.clone();
        ui.on_card_clicked(move |similar, row, col| c.card_clicked(similar, row as usize, col as usize));
    }
    {
        let c = c.clone();
        ui.on_card_toggled(move |similar, row, col, on| c.row_toggled(similar, row as usize, col as usize, on));
    }
    {
        let c = c.clone();
        ui.on_card_opened(move |similar, row, col| c.card_opened(similar, row as usize, col as usize));
    }
    {
        let c = c.clone();
        ui.on_need_thumb(move |similar, row, col| c.need_thumb(similar, row as usize, col as usize));
    }
    {
        let c = c.clone();
        ui.on_cols_changed(move |similar, n| c.cols_changed(similar, n.max(1) as usize));
    }
    {
        let c = c.clone();
        ui.on_keep_current(move || c.keep_current());
    }
    {
        let c = c.clone();
        ui.on_toggle_current(move || c.toggle_current());
    }
    {
        let c = c.clone();
        ui.on_compare_open(move || c.compare_open());
    }
    {
        let c = c.clone();
        ui.on_compare_next(move || c.compare_next());
    }
    {
        let c = c.clone();
        ui.on_compare_keep(move |side| c.compare_keep(side));
    }
    {
        let c = c.clone();
        ui.on_compare_open_file(move |side| c.compare_open_file(side));
    }
    {
        let c = c.clone();
        ui.on_apply_rule(move || c.apply_rule());
    }
    {
        let c = c.clone();
        ui.on_clear_selection(move || c.clear_selection());
    }
    {
        let c = c.clone();
        ui.on_review(move || c.review());
    }
    {
        let c = c.clone();
        ui.on_confirm_plan(move || c.confirm_plan());
    }
    {
        let c = c.clone();
        ui.on_cancel_plan(move || {
            c.ui().set_plan_visible(false);
            *c.plan.borrow_mut() = None;
        });
    }
    {
        let c = c.clone();
        ui.on_cancel_exec(move || {
            if let Some(t) = c.exec_cancel.borrow().as_ref() {
                t.cancel();
            }
        });
    }
    {
        let c = c.clone();
        ui.on_browse_dest(move || {
            let weak = c.ui.clone();
            std::thread::spawn(move || {
                if let Some(p) = rfd::FileDialog::new().set_title("Choose where to move the files").pick_folder() {
                    let _ = weak.upgrade_in_event_loop(move |ui| ui.set_move_dest(p.to_string_lossy().to_string().into()));
                }
            });
        });
    }
    {
        let c = c.clone();
        ui.on_close_report(move || c.ui().set_report_visible(false));
    }
    {
        let c = c.clone();
        ui.on_reveal(move || {
            if let Some(p) = c.cur_path.borrow().as_ref() {
                explorer_select(p);
            }
        });
    }
    {
        let c = c.clone();
        ui.on_open_file(move || {
            if let Some(p) = c.cur_path.borrow().as_ref() {
                shell_open(p);
            }
        });
    }
    {
        let c = c.clone();
        ui.on_delete_history(move |i| {
            let id = c.history_ids.borrow().get(i as usize).copied();
            if let Some(id) = id {
                let _ = c.store.delete_history(id);
                c.refresh_history();
            }
        });
    }
    {
        let c = c.clone();
        ui.on_restore_history(move |i| {
            if let Some(Some(b)) = c.history_batches.borrow().get(i as usize).copied() {
                c.run_batch(b, false);
            }
        });
    }
    {
        let c = c.clone();
        ui.on_purge_history(move |i| {
            let Some(Some(b)) = c.history_batches.borrow().get(i as usize).copied() else { return };
            let (n, bytes) = c.store.held_summary(b).unwrap_or((0, 0));
            let c2 = c.clone();
            c.ask(
                "Delete for good?",
                format!("{} ({}) will be deleted permanently and can no longer be restored. The copies that were kept are not touched.", fmt::plural(n, "held file", "held files"), fmt::size(bytes)),
                "Delete for good",
                Box::new(move || c2.run_batch(b, true)),
            );
        });
    }
    {
        let c = c.clone();
        ui.on_confirm_yes(move || {
            let action = c.pending_confirm.borrow_mut().take();
            if let Some(a) = action {
                a();
            }
        });
    }
    {
        let c = c.clone();
        ui.on_clear_history(move || {
            let _ = c.store.clear_history();
            c.refresh_history();
        });
    }
    {
        let c = c.clone();
        ui.on_add_exclusion(move || {
            let weak = c.ui.clone();
            std::thread::spawn(move || {
                if let Some(p) = rfd::FileDialog::new().set_title("Choose a folder to leave out of scans").pick_folder() {
                    let _ = weak.upgrade_in_event_loop(move |_| {
                        if let Some(c) = ctx() {
                            {
                                let mut s = c.settings.borrow_mut();
                                let p = p.to_string_lossy().to_string();
                                if !s.excluded.iter().any(|e| e.eq_ignore_ascii_case(&p)) {
                                    s.excluded.push(p);
                                }
                            }
                            c.save_settings();
                            c.push_settings_to_ui();
                        }
                    });
                }
            });
        });
    }
    {
        let c = c.clone();
        ui.on_remove_exclusion(move |i| {
            {
                let mut s = c.settings.borrow_mut();
                if (i as usize) < s.excluded.len() {
                    s.excluded.remove(i as usize);
                }
            }
            c.save_settings();
            c.push_settings_to_ui();
        });
    }
    {
        let c = c.clone();
        ui.on_settings_changed(move || c.settings_changed());
    }
    {
        let c = c.clone();
        ui.on_reset_demo(move || {
            let ui = c.ui();
            match demo::reset(&c.data_dir) {
                Ok(p) => {
                    let _ = c.store.set_setting("demo_scanned", "");
                    ui.set_status_text(format!("Demo pictures restored in {}", p.display()).into());
                }
                Err(e) => ui.set_status_text(e.into()),
            }
        });
    }
    {
        let c = c.clone();
        ui.on_open_data_folder(move || shell_open(&c.data_dir));
    }
    c.refresh_license_ui();
    {
        let c = c.clone();
        ui.on_folder_protect(move |i, v| c.folder_protect(i, v));
    }
    {
        let c = c.clone();
        ui.on_folder_match_toggle(move |i| c.folder_match_toggle(i));
    }
    {
        let c = c.clone();
        ui.on_folder_match_swap(move |i| c.folder_match_swap(i));
    }
    {
        let c = c.clone();
        ui.on_folder_match_open(move |i| c.folder_match_open(i));
    }
    {
        let c = c.clone();
        ui.on_folder_mark_all(move || c.folder_mark_all(true));
    }
    {
        let c = c.clone();
        ui.on_folder_unmark_all(move || c.folder_mark_all(false));
    }
    {
        let c = c.clone();
        ui.on_clean_all(move || c.clean_all());
    }
    {
        let c = c.clone();
        ui.on_trim_plan(move || c.trim_plan());
    }
    ui.on_open_license(|| {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
            shell_open(&dir.join("LICENSE.txt"));
        }
    });
    ui.on_buy_now(|| {
        let _ = std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", licensing::BUY_URL]).spawn();
    });
    {
        let c = c.clone();
        ui.on_open_key_dialog(move || {
            let ui = c.ui();
            ui.set_key_error("".into());
            ui.set_key_visible(true);
        });
    }
    {
        let c = c.clone();
        ui.on_activate_key(move || c.activate_key());
    }
    {
        let c = c.clone();
        ui.on_remove_license(move || {
            c.ask(
                "Remove the key from this PC?",
                "DupeLens goes back to the free version on this PC (15 removals per day). Keep your key somewhere safe; you can enter it again at any time or on another PC.".into(),
                "Remove key",
                Box::new(|| {
                    if let Some(c) = ctx() {
                        c.remove_license();
                    }
                }),
            );
        });
    }
    ui.on_open_website(|i| {
        let url = match i {
            0 => "https://automatebd.xyz",
            _ => "https://imamchowdhury.com",
        };
        // opens the default browser; only these fixed addresses can be opened from the app
        let _ = std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn();
    });
    ui.on_open_notices(|| {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
            shell_open(&dir.join("THIRD_PARTY_NOTICES.txt"));
        }
    });
    {
        let c = c.clone();
        ui.on_page_changed(move |p| c.page_changed(p));
    }
    let _ = w;
    let c2 = c.clone();
    c.jitter_timer.start(TimerMode::Repeated, Duration::from_millis(10), move || {
        let now = Instant::now();
        if let Some(prev) = c2.last_tick.replace(Some(now)) {
            let mut j = c2.jitter.borrow_mut();
            if j.len() < 200_000 {
                j.push(now.duration_since(prev).as_secs_f32() * 1000.0);
            }
        }
    });
    c.jitter_timer.stop();
}
