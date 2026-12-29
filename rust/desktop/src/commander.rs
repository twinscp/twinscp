//! CXX-Qt views of the tab order and one directory. The private pipe carries
//! JSON headers and an optional tab-separated row batch, one frame per line.
#![allow(
    unsafe_code,
    clippy::unnecessary_box_returns,
    reason = "Generated QObject ABI"
)]
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QByteArray, QModelIndex, QString, QVariant};
use std::{
    io::{self, BufRead, Write},
    pin::Pin,
    sync::mpsc,
    thread,
};
use twinscp_core::commander::{Entry, Options, Panel, Tabs};

#[cxx_qt::bridge]
mod ffi {
    // SAFETY: signatures below match Qt 6 and the corresponding cxx-qt-lib aliases.
    unsafe extern "C++" {
        include!(<QAbstractListModel>);
        type QAbstractListModel;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qbytearray.h");
        type QByteArray = cxx_qt_lib::QByteArray;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(i32, active)]
        type WorkspaceModel = super::WorkspaceModelRust;
        #[qinvokable]
        fn start(self: Pin<&mut Self>) -> bool;
        #[qinvokable]
        fn expire(&self, days: i32);
        #[qinvokable]
        fn send(&self, request: &QString) -> bool;
        #[qsignal]
        fn arrived(self: Pin<&mut Self>, header: QString, rows: QByteArray);
        #[qsignal]
        fn disconnected(self: Pin<&mut Self>);
        #[qinvokable]
        fn open(self: Pin<&mut Self>, id: i32) -> bool;
        #[qinvokable]
        fn select(self: Pin<&mut Self>, id: i32);
        #[qinvokable]
        fn cycle(self: Pin<&mut Self>, backward: bool);
        #[qinvokable]
        fn relocate(self: Pin<&mut Self>, id: i32, to: i32) -> bool;
        #[qinvokable]
        fn forget(self: Pin<&mut Self>, id: i32);
        #[qinvokable]
        fn shutdown(&self) -> QString;
    }
    impl cxx_qt::Threading for WorkspaceModel {}

    // SAFETY: the three overrides use Qt's exact argument and return types.
    // Model resets are paired on the GUI thread, outside any Rust data borrow.
    unsafe extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base=QAbstractListModel]
        #[qproperty(i32, position)]
        #[qproperty(i32, version)]
        #[qproperty(QString, summary)]
        type FileModel = super::FileModelRust;
        #[cxx_override]
        #[rust_name = "row_count"]
        fn rowCount(&self, parent: &QModelIndex) -> i32;
        #[cxx_override]
        fn data(&self, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[rust_name = "role_names"]
        fn roleNames(&self) -> QHash_i32_QByteArray;
        #[inherit]
        #[rust_name = "begin_reset"]
        fn beginResetModel(self: Pin<&mut Self>);
        #[inherit]
        #[rust_name = "end_reset"]
        fn endResetModel(self: Pin<&mut Self>);
        #[qinvokable]
        fn listing(self: Pin<&mut Self>, rows: &QByteArray, parent: bool) -> bool;
        #[qinvokable]
        fn patch(self: Pin<&mut Self>, index: i32, row: &QByteArray);
        #[qinvokable]
        fn arrange(self: Pin<&mut Self>, column: i32, descending: bool, flags: i32);
        #[qinvokable]
        fn choose(self: Pin<&mut Self>, row: i32, ctrl: bool, shift: bool, focus: bool);
        #[qinvokable]
        #[cxx_name = "selectAll"]
        fn select_all(self: Pin<&mut Self>);
        #[qinvokable]
        fn marked(&self, row: i32) -> bool;
        #[qinvokable]
        fn kind(&self, row: i32) -> i32;
        #[qinvokable]
        fn snapshot(&self) -> QString;
        #[qinvokable]
        fn search(&self, prefix: &QString) -> i32;
    }
}

#[derive(Default)]
pub struct WorkspaceModelRust {
    active: i32,
    tabs: Tabs,
    sender: Option<mpsc::Sender<String>>,
}

#[forbid(unsafe_code)]
impl ffi::WorkspaceModel {
    pub fn start(mut self: Pin<&mut Self>) -> bool {
        if self.sender.is_some() {
            return true;
        }
        let (tx, rx) = mpsc::channel::<String>();
        let gui = self.qt_thread();
        // Blocking I/O never runs in an invokable. The Qt thread handle checks
        // QObject lifetime before delivering a queued frame, including at EOF.
        let writer = thread::Builder::new()
            .name("workspace-send".into())
            .spawn(move || {
                for msg in rx {
                    let mut out = io::stdout().lock();
                    if writeln!(out, "{msg}").and_then(|()| out.flush()).is_err() {
                        break;
                    }
                }
            });
        if writer.is_err() {
            return false;
        }
        let reader = thread::Builder::new()
            .name("workspace-read".into())
            .spawn(move || {
                for line in io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if gui
                        .queue(move |obj| {
                            let (header, bytes) = line.split_once('\t').unwrap_or((&line, ""));
                            obj.arrived(QString::from(header), QByteArray::from(bytes));
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                let _ = gui.queue(Self::disconnected);
            });
        if reader.is_err() {
            return false;
        }
        self.as_mut().rust_mut().sender = Some(tx);
        true
    }

    pub fn expire(&self, days: i32) {
        if self.sender.is_some()
            && let Ok(days @ 0..=365) = u16::try_from(days)
        {
            let _ = thread::Builder::new()
                .name("expire-edits".into())
                .spawn(move || twinscp_transfer::expire_copies(days));
        }
    }

    pub fn send(&self, request: &QString) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|s| s.send(request.to_string()).is_ok())
    }

    fn sync(mut self: Pin<&mut Self>) {
        let current = self.tabs.current();
        self.as_mut().set_active(current);
    }

    pub fn open(mut self: Pin<&mut Self>, id: i32) -> bool {
        let ok = self.as_mut().rust_mut().tabs.open(id);
        self.sync();
        ok
    }
    pub fn select(mut self: Pin<&mut Self>, id: i32) {
        self.as_mut().rust_mut().tabs.select(id);
        self.sync();
    }
    pub fn cycle(mut self: Pin<&mut Self>, backward: bool) {
        self.as_mut().rust_mut().tabs.cycle(backward);
        self.sync();
    }
    pub fn relocate(mut self: Pin<&mut Self>, id: i32, to: i32) -> bool {
        usize::try_from(to).is_ok_and(|i| self.as_mut().rust_mut().tabs.move_to(id, i))
    }
    pub fn forget(mut self: Pin<&mut Self>, id: i32) {
        self.as_mut().rust_mut().tabs.close(id);
        self.sync();
    }
    pub fn shutdown(&self) -> QString {
        QString::from(&serde_json::json!(self.tabs.shutdown_order()).to_string())
    }
}

#[derive(Default)]
pub struct FileModelRust {
    position: i32,
    version: i32,
    summary: QString,
    panel: Panel,
}

fn index(row: Option<usize>) -> i32 {
    row.and_then(|n| i32::try_from(n).ok()).unwrap_or(-1)
}

#[forbid(unsafe_code)]
impl ffi::FileModel {
    fn row_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() {
            0
        } else {
            i32::try_from(self.panel.count()).unwrap_or(i32::MAX)
        }
    }

    #[allow(clippy::unused_self, reason = "Qt virtual override")]
    fn role_names(&self) -> ffi::QHash_i32_QByteArray {
        let mut roles = ffi::QHash_i32_QByteArray::default();
        for (role, name) in [
            (0, "fileName"),
            (257, "fileSize"),
            (258, "modified"),
            (259, "rights"),
            (260, "directory"),
        ] {
            roles.insert(role, QByteArray::from(name));
        }
        roles
    }

    fn data(&self, model_index: &QModelIndex, role: i32) -> QVariant {
        let Some(entry) = usize::try_from(model_index.row())
            .ok()
            .and_then(|i| self.panel.at(i))
        else {
            return QVariant::default();
        };
        match role {
            0 => QVariant::from(&QString::from(&entry.name)),
            257 => QVariant::from(&QString::from(&self.panel.size(entry))),
            258 => QVariant::from(&QString::from(&entry.date)),
            259 => QVariant::from(&QString::from(&entry.rights())),
            260 => QVariant::from(&entry.directory()),
            _ => QVariant::default(),
        }
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let position = index(self.panel.cursor());
        let next = self.version.wrapping_add(1) & i32::MAX;
        self.as_mut().set_position(position);
        self.set_version(next);
    }

    fn reset(mut self: Pin<&mut Self>, change: impl FnOnce(&mut Panel)) {
        self.as_mut().begin_reset();
        change(&mut self.as_mut().rust_mut().panel);
        self.as_mut().end_reset();
        let summary = QString::from(&self.panel.summary());
        self.as_mut().set_summary(summary);
        self.refresh();
    }

    pub fn listing(self: Pin<&mut Self>, rows: &QByteArray, parent: bool) -> bool {
        let Ok(entries) = serde_json::from_slice::<Vec<Entry>>(rows.as_slice()) else {
            return false;
        };
        self.reset(|panel| panel.replace(entries, parent));
        true
    }

    pub fn patch(self: Pin<&mut Self>, row: i32, data: &QByteArray) {
        if let (Ok(i), Ok(entry)) = (
            usize::try_from(row),
            serde_json::from_slice(data.as_slice()),
        ) {
            self.reset(|panel| panel.update(i, entry));
        }
    }

    pub fn arrange(self: Pin<&mut Self>, column: i32, descending: bool, flags: i32) {
        let options = Options {
            hidden: flags & 1 != 0,
            natural: flags & 2 != 0,
            folders_by_name: flags & 4 != 0,
            bytes: flags & 8 != 0,
        };
        self.reset(|panel| {
            panel.arrange(
                options,
                u8::try_from(column).unwrap_or_default(),
                descending,
            );
        });
    }

    pub fn choose(mut self: Pin<&mut Self>, row: i32, ctrl: bool, shift: bool, focus: bool) {
        if let Ok(i) = usize::try_from(row) {
            self.as_mut().rust_mut().panel.select(i, ctrl, shift, focus);
            self.refresh();
        }
    }

    pub fn select_all(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().panel.select_all();
        self.refresh();
    }

    pub fn marked(&self, row: i32) -> bool {
        usize::try_from(row).is_ok_and(|i| self.panel.marked(i))
    }

    pub fn kind(&self, row: i32) -> i32 {
        let Some(entry) = usize::try_from(row).ok().and_then(|i| self.panel.at(i)) else {
            return 0;
        };
        if entry.name == ".." {
            1
        } else if entry.directory() || entry.link() {
            2
        } else if entry.regular() {
            3
        } else {
            0
        }
    }
    pub fn snapshot(&self) -> QString {
        QString::from(&serde_json::json!(self.panel.selection()).to_string())
    }
    pub fn search(&self, prefix: &QString) -> i32 {
        let prefix = prefix.to_string().to_lowercase();
        index((0..self.panel.count()).find(|&i| {
            self.panel
                .at(i)
                .is_some_and(|e| e.name.to_lowercase().starts_with(&prefix))
        }))
    }
}
