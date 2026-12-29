#![allow(
    unsafe_code,
    clippy::unnecessary_box_returns,
    reason = "CXX-Qt generates the QObject ABI and boxed storage for the Rust object"
)]

use std::{pin::Pin, sync::OnceLock};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QString, QUrl};
use serde_json::json;
use std::sync::mpsc;
use twinscp_core::permissions::Mode;

// One process hosts exactly one dialog. Only owned values survive Qt teardown.
pub enum Choice {
    Confirmed,
    Permissions(Mode),
    Prefix { source: String, target: String },
}

pub static CHOICE: OnceLock<Choice> = OnceLock::new();

#[cxx_qt::bridge]
pub mod ffi {
    // SAFETY: both Qt value types and their Rust aliases come from cxx-qt-lib.
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type ManagerModel = super::ManagerModelRust;

        #[qinvokable]
        fn dispatch(self: Pin<&mut Self>, request: &QString);

        #[qsignal]
        fn completed(self: Pin<&mut Self>, result: QString);

        #[qinvokable]
        #[cxx_name = "localPath"]
        fn local_path(&self, url: &QUrl) -> QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(i32, bits)]
        #[qproperty(QString, octal)]
        #[qproperty(QString, symbolic)]
        #[qproperty(bool, valid)]
        type DialogModel = super::DialogModelRust;

        #[qinvokable]
        fn confirm(&self);

        #[qinvokable]
        fn edit(self: Pin<&mut Self>, digits: &QString);

        #[qinvokable]
        fn toggle(self: Pin<&mut Self>, mask: i32);

        #[qinvokable]
        #[cxx_name = "acceptMode"]
        fn accept_mode(&self) -> bool;

        #[qinvokable]
        #[cxx_name = "acceptPaths"]
        fn accept_paths(&self, source: &QString, target: &QString) -> bool;
    }
    impl cxx_qt::Threading for ManagerModel {}
}

#[derive(Default)]
pub struct ManagerModelRust {
    sender: Option<mpsc::Sender<String>>,
}

#[forbid(unsafe_code)]
impl ffi::ManagerModel {
    #[allow(clippy::unused_self, reason = "Invoked by QML on this instance")]
    pub fn local_path(&self, url: &QUrl) -> QString {
        url.to_local_file().unwrap_or_default()
    }

    pub fn dispatch(mut self: Pin<&mut Self>, request: &QString) {
        if self.sender.is_none() {
            let (tx, rx) = mpsc::channel::<String>();
            let gui = self.qt_thread();
            // Only owned Rust values cross threads. Dropping this QObject closes
            // the channel. A late reply cannot dereference a deleted QObject.
            let worker = std::thread::Builder::new()
                .name("sessions".into())
                .spawn(move || {
                    let mut manager =
                        twinscp_core::manager::Manager::<crate::NativeVault>::default();
                    for input in rx {
                        let result = serde_json::from_str(&input)
                            .map_err(anyhow::Error::from)
                            .and_then(|v| manager.execute(v, &mut crate::host))
                            .unwrap_or_else(|e| json!({"error":e.to_string()}))
                            .to_string();
                        if gui
                            .queue(move |obj| obj.completed(QString::from(&result)))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            if worker.is_ok() {
                self.as_mut().rust_mut().sender = Some(tx);
            }
        }
        if self
            .sender
            .as_ref()
            .is_none_or(|s| s.send(request.to_string()).is_err())
        {
            self.completed(QString::from(
                r#"{"error":"Не удалось запустить менеджер сессий."}"#,
            ));
        }
    }
}

#[derive(Default)]
pub struct DialogModelRust {
    bits: i32,
    octal: QString,
    symbolic: QString,
    valid: bool,
}

#[forbid(unsafe_code)]
impl ffi::DialogModel {
    #[allow(clippy::unused_self, reason = "Invoked on the dialog instance")]
    pub fn confirm(&self) {
        let _ = CHOICE.set(Choice::Confirmed);
    }

    pub fn edit(mut self: Pin<&mut Self>, digits: &QString) {
        let parsed = Mode::parse(&digits.to_string());
        self.as_mut().set_octal(digits.clone());
        self.as_mut().set_valid(parsed.is_some());
        // While typing, keep the last valid checkbox selection and special bits.
        if let Some(mode) = parsed {
            self.as_mut().set_bits(i32::from(mode.bits()));
            self.as_mut().set_symbolic(QString::from(&mode.symbolic()));
        }
    }

    pub fn toggle(self: Pin<&mut Self>, mask: i32) {
        let Ok(mask) = u16::try_from(mask) else {
            return;
        };
        if !mask.is_power_of_two() || mask > 0o400 {
            return;
        }
        let Some(mode) = u16::try_from(*self.bits()).ok().and_then(Mode::new) else {
            return;
        };
        let edited = mode.with_rwx(mode.bits() ^ mask);
        self.edit(&QString::from(&edited.octal()));
    }

    pub fn accept_mode(&self) -> bool {
        Mode::parse(&self.octal().to_string())
            .is_some_and(|mode| CHOICE.set(Choice::Permissions(mode)).is_ok())
    }

    #[allow(
        clippy::unused_self,
        reason = "QML invokes this method on a DialogModel instance"
    )]
    pub fn accept_paths(&self, source: &QString, target: &QString) -> bool {
        let (source, target) = (source.to_string(), target.to_string());
        source.is_empty() == target.is_empty()
            && CHOICE.set(Choice::Prefix { source, target }).is_ok()
    }
}
