//! Commander state is independent of Qt and of the transport protocol.
use std::{cmp::Ordering, collections::BTreeSet};

use crate::permissions::Mode;
use serde::{Deserialize, Serialize};

#[derive(Default)]
pub struct Tabs {
    order: Vec<i32>,
    current: Option<i32>,
}

impl Tabs {
    #[must_use]
    pub fn current(&self) -> i32 {
        self.current.unwrap_or_default()
    }

    pub fn open(&mut self, id: i32) -> bool {
        if id <= 0 || self.order.contains(&id) {
            return false;
        }
        self.order.push(id);
        self.current = Some(id);
        true
    }

    pub fn select(&mut self, id: i32) {
        if self.order.contains(&id) {
            self.current = Some(id);
        }
    }

    pub fn cycle(&mut self, back: bool) {
        if let Some(i) = self.index(self.current()) {
            let n = self.order.len();
            self.current = self
                .order
                .get(if back { (i + n - 1) % n } else { (i + 1) % n })
                .copied();
        }
    }

    #[must_use]
    pub fn index(&self, id: i32) -> Option<usize> {
        self.order.iter().position(|&x| x == id)
    }

    pub fn move_to(&mut self, id: i32, to: usize) -> bool {
        let Some(from) = self.index(id) else {
            return false;
        };
        if from == to || to >= self.order.len() {
            return false;
        }
        self.order.remove(from);
        self.order.insert(to, id);
        true
    }

    pub fn close(&mut self, id: i32) {
        if let Some(i) = self.index(id) {
            self.order.remove(i);
            if self.current == Some(id) {
                self.current = self.order.get(i).or_else(|| self.order.last()).copied();
            }
        }
    }

    /// The active tab closes last so its folders win for a repeated session.
    #[must_use]
    pub fn shutdown_order(&self) -> Vec<i32> {
        let mut order = self.order.clone();
        if let Some(i) = self.index(self.current()) {
            let current = order.remove(i);
            order.push(current);
        }
        order
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Independent file panel preferences"
)]
pub struct Options {
    pub hidden: bool,
    pub natural: bool,
    pub folders_by_name: bool,
    pub bytes: bool,
}

#[derive(Deserialize, Default)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub modified: f64,
    pub date: String,
    pub mode: u32,
    pub hidden: bool,
    pub permissions_known: bool,
    #[serde(skip)]
    folded: String,
}

impl Entry {
    #[must_use]
    pub fn directory(&self) -> bool {
        self.mode & 0o170_000 == 0o040_000
    }
    #[must_use]
    pub fn regular(&self) -> bool {
        self.mode & 0o170_000 == 0o100_000
    }
    #[must_use]
    pub fn link(&self) -> bool {
        self.mode & 0o170_000 == 0o120_000
    }
    #[must_use]
    pub fn rights(&self) -> String {
        if self.name == ".." {
            return String::new();
        }
        if !self.permissions_known {
            return "—".into();
        }
        Mode::new((self.mode & 0o7777) as u16).map_or_else(String::new, Mode::symbolic)
    }
}

#[must_use]
pub fn format_size(size: u64, bytes: bool) -> String {
    if bytes {
        return size.to_string();
    }
    if size < 1024 {
        return format!("{size} B");
    }
    let mut unit = 1024_u64;
    let mut suffix = "KB";
    for next in ["MB", "GB", "TB"] {
        if size / unit < 1024 {
            break;
        }
        unit *= 1024;
        suffix = next;
    }
    // Round to the nearest tenth, ties to even, without converting large
    // file sizes to a JavaScript number.
    let ten = u128::from(size) * 10;
    let unit = u128::from(unit);
    let base = ten / unit;
    let twice = ten % unit * 2;
    let value = base + u128::from(twice > unit || twice == unit && base % 2 == 1);
    format!("{}.{} {suffix}", value / 10, value % 10)
}

fn natural_cmp(mut left: &str, mut right: &str) -> Ordering {
    // Compare digit runs without parsing them into fixed-width integers.
    while !left.is_empty() && !right.is_empty() {
        let digits = left.as_bytes()[0].is_ascii_digit();
        if digits != right.as_bytes()[0].is_ascii_digit() {
            return if digits {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let split = |c: char| c.is_ascii_digit() != digits;
        let (a, rest_a) = left.split_at(left.find(split).unwrap_or(left.len()));
        let (b, rest_b) = right.split_at(right.find(split).unwrap_or(right.len()));
        let cmp = if digits {
            let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
            a.len().cmp(&b.len()).then_with(|| a.cmp(b))
        } else {
            a.cmp(b)
        };
        if !cmp.is_eq() {
            return cmp;
        }
        (left, right) = (rest_a, rest_b);
    }
    left.len().cmp(&right.len())
}

#[derive(Default)]
pub struct Panel {
    // Row identities are the original listing offsets, not positions after sorting.
    entries: Vec<Entry>,
    order: Vec<usize>,
    options: Options,
    sort: u8,
    descending: bool,
    current: Option<usize>,
    anchor: Option<usize>,
    selected: BTreeSet<usize>,
    folders: usize,
    files: usize,
}

#[derive(Serialize)]
pub struct Selection<'a> {
    pub current: Option<usize>,
    pub selected: Vec<usize>,
    pub preview: Vec<&'a str>,
    pub regular: bool,
    pub chmod: bool,
}

impl Panel {
    pub fn replace(&mut self, mut entries: Vec<Entry>, parent: bool) {
        if parent {
            entries.push(Entry {
                name: "..".into(),
                mode: 0o040_000,
                ..Entry::default()
            });
        }
        for e in &mut entries {
            e.folded = e.name.to_lowercase();
        }
        self.entries = entries;
        self.selected.clear();
        self.current = None;
        self.rebuild();
    }

    pub fn update(&mut self, index: usize, mut entry: Entry) {
        if let Some(old) = self.entries.get_mut(index) {
            if old.name == entry.name {
                std::mem::swap(&mut entry.folded, &mut old.folded);
                *old = entry;
                self.rebuild();
            }
        }
    }

    pub fn arrange(&mut self, options: Options, column: u8, descending: bool) {
        self.options = options;
        self.sort = column;
        self.descending = descending;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let entries = &self.entries;
        let opts = self.options;
        self.order.clear();
        self.folders = 0;
        self.files = 0;
        for (i, e) in entries.iter().enumerate() {
            if e.name != ".." {
                if !opts.hidden && (e.hidden || e.name.starts_with('.')) {
                    continue;
                }
                if e.directory() {
                    self.folders += 1;
                } else {
                    self.files += 1;
                }
            }
            self.order.push(i);
        }
        let rank = |e: &Entry| {
            if e.name == ".." {
                0
            } else if e.directory() {
                1
            } else {
                2
            }
        };
        self.order.sort_by(|&a, &b| {
            let (x, y) = (&entries[a], &entries[b]);
            let kind = rank(x).cmp(&rank(y));
            if !kind.is_eq() {
                return kind;
            }
            let col = if opts.folders_by_name && x.directory() {
                0
            } else {
                self.sort
            };
            let cmp = match col {
                1 => x.size.cmp(&y.size),
                2 => x.modified.total_cmp(&y.modified),
                3 => x.mode.cmp(&y.mode),
                _ if opts.natural => natural_cmp(&x.folded, &y.folded),
                _ => x.folded.cmp(&y.folded),
            };
            if self.descending { cmp.reverse() } else { cmp }
        });
        self.selected.retain(|&i| {
            entries.get(i).is_some_and(|e| {
                e.name == ".." || opts.hidden || !e.hidden && !e.name.starts_with('.')
            })
        });
        if self.cursor().is_none() {
            self.current = self
                .order
                .iter()
                .find(|i| self.selected.contains(i))
                .copied()
                .or_else(|| self.order.first().copied());
            if let Some(i) = self.current {
                self.selected.insert(i);
            }
        }
        self.anchor = self.cursor();
    }

    #[must_use]
    pub fn summary(&self) -> String {
        format!("Папок: {}    Файлов: {}", self.folders, self.files)
    }
    #[must_use]
    pub fn cursor(&self) -> Option<usize> {
        self.current
            .and_then(|id| self.order.iter().position(|&i| i == id))
    }
    #[must_use]
    pub fn count(&self) -> usize {
        self.order.len()
    }
    #[must_use]
    pub fn at(&self, row: usize) -> Option<&Entry> {
        self.order.get(row).and_then(|&i| self.entries.get(i))
    }
    #[must_use]
    pub fn marked(&self, row: usize) -> bool {
        self.order
            .get(row)
            .is_some_and(|i| self.selected.contains(i))
    }

    pub fn select_all(&mut self) {
        self.selected = self.order.iter().copied().collect();
    }

    pub fn select(&mut self, row: usize, ctrl: bool, shift: bool, focus_only: bool) {
        let Some(&id) = self.order.get(row) else {
            return;
        };
        let base = self.anchor.unwrap_or(row);
        self.current = Some(id);
        if focus_only {
            return;
        }
        if !ctrl {
            self.selected.clear();
        }
        if shift {
            if let Some(range) = self.order.get(base.min(row)..=base.max(row)) {
                self.selected.extend(range);
            }
        } else {
            self.anchor = Some(row);
            if !self.selected.insert(id) {
                self.selected.remove(&id);
            }
        }
    }

    #[must_use]
    pub fn selection(&self) -> Selection<'_> {
        let selected: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|&i| self.selected.contains(&i) && self.entries[i].name != "..")
            .collect();
        let preview = selected
            .iter()
            .take(10)
            .map(|&i| self.entries[i].name.as_str())
            .collect();
        let current = self.current.filter(|&i| self.entries[i].name != "..");
        let entry = current.and_then(|i| self.entries.get(i));
        Selection {
            current,
            selected,
            preview,
            regular: entry.is_some_and(Entry::regular),
            chmod: entry.is_some_and(|e| e.regular() || e.directory()),
        }
    }

    #[must_use]
    pub fn size(&self, entry: &Entry) -> String {
        if entry.directory() {
            String::new()
        } else {
            format_size(entry.size, self.options.bytes)
        }
    }
}
