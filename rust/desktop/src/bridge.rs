#![allow(
    unsafe_code,
    clippy::unnecessary_box_returns,
    reason = "CXX-Qt generates the QObject ABI and boxed storage for the Rust object"
)]

use std::{pin::Pin, sync::OnceLock};

use cxx_qt_lib::QString;
use twinscp_core::permissions::Mode;

// One process hosts exactly one dialog. Only owned values survive Qt teardown.
pub enum Choice {
    Permissions(Mode),
    Prefix { source: String, target: String },
}

pub static CHOICE: OnceLock<Choice> = OnceLock::new();

#[cxx_qt::bridge]
pub mod ffi {
    // SAFETY: the C++ type and the Rust alias both come from cxx-qt-lib.
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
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
