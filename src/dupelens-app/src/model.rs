//! Lazy, virtualized photo grid: each list row shows up to `cols` cards of one group. Rows are produced on
//! demand, so memory follows the number of groups, not the number of thumbnails or widgets.

use crate::fmt;
use crate::{GridRow, Photo};
use dupelens_core::{GroupFile, Verification};
use slint::{Image, Model, ModelNotify, ModelRc, ModelTracker, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

const THUMB_CAP: usize = 360;

#[derive(Clone)]
pub struct GroupView {
    pub exact: bool,
    pub size: u64,
    pub verification: Option<Verification>,
    pub max_distance: u32,
    pub stale: bool,
    pub files: Vec<GroupFile>,
    /// Document groups: the weakest text match inside the group, in percent.
    pub text_percent: Option<u8>,
    /// Audio groups: the weakest match inside the group, in percent of the sound.
    pub audio_percent: Option<u8>,
    /// Video groups: the weakest match inside the group, in percent of the sampled frames.
    pub video_percent: Option<u8>,
}

impl GroupView {
    pub fn distinct_physical(&self) -> usize {
        self.files.iter().map(|f| f.physical.as_str()).collect::<HashSet<_>>().len()
    }

    fn header_texts(&self, pos: usize) -> (String, String, String, bool) {
        let phys = self.distinct_physical();
        if self.exact {
            let links = self.files.len() - phys;
            let mut sub = format!("{} each · frees {}", fmt::size(self.size), fmt::size((phys as u64).saturating_sub(1) * self.size));
            if links > 0 {
                sub.push_str(&format!(" · {} {} to the same file", links, if links == 1 { "extra link" } else { "extra links" }));
            }
            let (badge, warn) = if self.stale {
                ("From last session · rescan to refresh", true)
            } else {
                match self.verification {
                    Some(Verification::ByteIdentical) => ("Verified identical", false),
                    Some(Verification::VerifiedEarlier) => ("Verified identical (earlier scan)", false),
                    _ => ("Matched by fingerprint only", true),
                }
            };
            (format!("Duplicate group {} · {} files", pos + 1, self.files.len()), sub, badge.to_string(), warn)
        } else {
            let badge = if self.stale {
                "From last session · rescan to refresh"
            } else if self.text_percent.is_some() {
                "Same text · different file"
            } else if self.audio_percent.is_some() {
                "Same recording · different file"
            } else if self.video_percent.is_some() {
                "Same video · different file"
            } else {
                "Look alike · not identical"
            };
            let sub = match (self.text_percent, self.audio_percent, self.video_percent) {
                (Some(p), _, _) => format!("About {p}% of the text is the same · compare before removing anything"),
                (None, Some(p), _) => format!("About {p}% of the sound is the same · listen before removing anything"),
                (None, None, Some(p)) => format!("About {p}% of the picture is the same · watch before removing anything"),
                _ => "Compare before removing anything".to_string(),
            };
            (format!("Similar group {} · {} files", pos + 1, self.files.len()), sub, badge.to_string(), true)
        }
    }
}

pub struct TabData {
    pub groups: Vec<GroupView>,
    pub cols: usize,
    /// (group index, index of the first file shown in this row)
    pub grid: Vec<(u32, u32)>,
    pub group_row: Vec<u32>,
}

impl Default for TabData {
    fn default() -> Self {
        Self { groups: vec![], cols: 4, grid: vec![], group_row: vec![] }
    }
}

impl TabData {
    pub fn rebuild(&mut self) {
        let cols = self.cols.max(1);
        self.grid.clear();
        self.group_row.clear();
        for (gi, g) in self.groups.iter().enumerate() {
            self.group_row.push(self.grid.len() as u32);
            let mut start = 0;
            while start < g.files.len().max(1) {
                self.grid.push((gi as u32, start as u32));
                start += cols;
            }
        }
    }

    pub fn file_at(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let &(g, start) = self.grid.get(row)?;
        let f = start as usize + col;
        (f < self.groups.get(g as usize)?.files.len()).then_some((g as usize, f))
    }

    pub fn row_of(&self, g: usize, f: usize) -> Option<usize> {
        self.group_row.get(g).map(|&r| r as usize + f / self.cols.max(1))
    }

    pub fn rows_of_group(&self, g: usize) -> std::ops::Range<usize> {
        let start = self.group_row.get(g).copied().unwrap_or(0) as usize;
        let n = self.groups.get(g).map(|x| x.files.len()).unwrap_or(0);
        start..start + n.div_ceil(self.cols.max(1)).max(1)
    }
}

#[derive(Default)]
pub struct Shared {
    pub exact: TabData,
    pub similar: TabData,
    pub selected: HashSet<i64>,
    thumbs: HashMap<i64, Image>,
    order: VecDeque<i64>,
    pub pending: HashSet<i64>,
    pub failed: HashSet<i64>,
    /// (similar tab?, group, file) of the photo shown in the details panel
    pub current: Option<(bool, usize, usize)>,
    /// Files in these folders are never marked or removed.
    pub protected: dupelens_core::walk::ProtectedFolders,
}

impl Shared {
    pub fn tab(&self, similar: bool) -> &TabData {
        if similar { &self.similar } else { &self.exact }
    }
    pub fn tab_mut(&mut self, similar: bool) -> &mut TabData {
        if similar { &mut self.similar } else { &mut self.exact }
    }
    pub fn thumb(&self, id: i64) -> Option<Image> {
        self.thumbs.get(&id).cloned()
    }
    pub fn put_thumb(&mut self, id: i64, img: Image) {
        if self.thumbs.insert(id, img).is_none() {
            self.order.push_back(id);
            while self.order.len() > THUMB_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.thumbs.remove(&old);
                }
            }
        }
        self.pending.remove(&id);
        self.failed.remove(&id);
    }
    pub fn clear_thumbs(&mut self) {
        self.thumbs.clear();
        self.order.clear();
        self.pending.clear();
        self.failed.clear();
    }
}

pub struct ResultsModel {
    pub shared: Rc<RefCell<Shared>>,
    pub similar: bool,
    pub notify: ModelNotify,
}

impl ResultsModel {
    pub fn new(shared: Rc<RefCell<Shared>>, similar: bool) -> Rc<Self> {
        Rc::new(Self { shared, similar, notify: ModelNotify::default() })
    }
}

/// Card colour of a file kind that has no picture preview.
pub fn kind_tint(c: dupelens_core::kinds::Category) -> slint::Color {
    use dupelens_core::kinds::Category::*;
    let (r, g, b) = match c {
        Video => (109, 40, 217),
        Audio => (14, 116, 144),
        Document => (180, 83, 9),
        Archive => (75, 85, 99),
        _ => (107, 114, 128),
    };
    slint::Color::from_rgb_u8(r, g, b)
}

pub fn file_name(f: &GroupFile) -> String {
    f.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| fmt::display_path(&f.path))
}

pub fn folder(f: &GroupFile) -> String {
    f.path.parent().map(fmt::display_path).unwrap_or_default()
}

/// The end of the folder path, which is what tells copies apart ("…\Phone backup1").
pub fn short_folder(f: &GroupFile) -> String {
    let full = folder(f);
    let parts: Vec<&str> = full.split('\\').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        full
    } else {
        format!("…\\{}", parts[parts.len() - 3..].join("\\"))
    }
}

impl Model for ResultsModel {
    type Data = GridRow;

    fn row_count(&self) -> usize {
        self.shared.borrow().tab(self.similar).grid.len()
    }

    fn row_data(&self, row: usize) -> Option<GridRow> {
        let s = self.shared.borrow();
        let tab = s.tab(self.similar);
        let &(g, start) = tab.grid.get(row)?;
        let grp = tab.groups.get(g as usize)?;
        let (title, sub, badge, warn) = grp.header_texts(g as usize);
        let any_selected = grp.files.iter().any(|x| s.selected.contains(&x.file_id));
        let cards: Vec<Photo> = grp
            .files
            .iter()
            .enumerate()
            .skip(start as usize)
            .take(tab.cols.max(1))
            .map(|(fi, f)| {
                let selected = s.selected.contains(&f.file_id);
                let mut meta = format!("{} · {}", fmt::date(f.mtime_ns), fmt::size(f.size));
                if !grp.exact {
                    if let Some(d) = f.distance {
                        meta.push_str(&format!(" · diff {d}"));
                    }
                }
                let thumb = s.thumb(f.file_id);
                let cat = dupelens_core::kinds::category_of(&f.path);
                let ext = dupelens_core::kinds::ext_of(&f.path).to_uppercase();
                Photo {
                    title: file_name(f).into(),
                    meta: meta.into(),
                    folder: short_folder(f).into(),
                    ext: if ext.is_empty() { "FILE".into() } else { ext.chars().take(5).collect::<String>().into() },
                    kindname: cat.label().into(),
                    tint: kind_tint(cat),
                    state: if !cat.has_preview() { 3 } else if thumb.is_some() { 1 } else if s.failed.contains(&f.file_id) { 2 } else { 0 },
                    thumb: thumb.unwrap_or_default(),
                    selected,
                    protected: s.protected.contains(&f.path),
                    keep: !selected && any_selected,
                    current: s.current == Some((self.similar, g as usize, fi)),
                }
            })
            .collect();
        Some(GridRow {
            first: start == 0,
            title: if start == 0 { title.into() } else { format!("{title} (continued)").into() },
            sub: sub.into(),
            badge: badge.into(),
            warn,
            cards: ModelRc::new(VecModel::from(cards)),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
