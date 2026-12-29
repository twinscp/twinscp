//! One page request in flight per window. Workers own the decoder while
//! reading. Closing a window only invalidates the receiver of the queued result.
#![allow(
    unsafe_code,
    clippy::unnecessary_box_returns,
    reason = "Generated QObject ABI"
)]
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QFont, QString, QUrl};
use std::{io, path::Path, pin::Pin, thread};
use twinscp_core::{
    commander::format_size,
    viewer::{self, Document, Page},
};

#[cxx_qt::bridge]
mod ffi {
    // SAFETY: viewer.h takes a borrowed string only for the duration of the
    // call and returns values. CXX translates C++ exceptions into Result.
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
        include!("cxx-qt-lib/qfont.h");
        type QFont = cxx_qt_lib::QFont;
        include!("twinscp/src/viewer.h");
        #[rust_name = "readable_image"]
        fn readableImage(path: &QString) -> Result<bool>;
        #[rust_name = "fixed_font"]
        fn fixedFont() -> Result<QFont>;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type ViewerModel = super::ViewerModelRust;
        #[qinvokable]
        fn font(&self) -> QFont;
        #[qinvokable]
        fn load(self: Pin<&mut Self>, local: &QString, original: &QString) -> bool;
        #[qinvokable]
        fn turn(self: Pin<&mut Self>, forward: bool) -> bool;
        #[qsignal]
        fn page(self: Pin<&mut Self>, text: QString, info: QString, previous: bool, more: bool);
        #[qsignal]
        fn picture(self: Pin<&mut Self>, url: QUrl, size: QString);
        #[qsignal]
        fn failed(self: Pin<&mut Self>, message: QString);
    }
    impl cxx_qt::Threading for ViewerModel {}
}

#[derive(Default)]
pub struct ViewerModelRust {
    doc: Option<Document>,
    size: String,
}

enum Content {
    Picture(String),
    Text(Document, Page),
}

#[forbid(unsafe_code)]
impl ffi::ViewerModel {
    #[allow(clippy::unused_self, reason = "Invoked by QML on this instance")]
    pub fn font(&self) -> QFont {
        ffi::fixed_font().unwrap_or_default()
    }

    pub fn load(self: Pin<&mut Self>, local: &QString, original: &QString) -> bool {
        let local = local.to_string();
        let image = viewer::image_extension(Path::new(&original.to_string()));
        self.read(move || {
            let path = Path::new(&local);
            let meta = path.symlink_metadata()?;
            if !meta.is_file() {
                return Err(io::Error::other("Выберите обычный файл"));
            }
            let content = if image || ffi::readable_image(&QString::from(&local)).unwrap_or(false) {
                Content::Picture(local)
            } else {
                let (doc, page) = viewer::open(path)?;
                Content::Text(doc, page)
            };
            Ok((content, format_size(meta.len(), false)))
        })
    }

    pub fn turn(mut self: Pin<&mut Self>, forward: bool) -> bool {
        let Some(mut doc) = self.as_mut().rust_mut().doc.take() else {
            return false;
        };
        let size = self.size.clone();
        self.read(move || {
            let page = doc.turn(forward)?;
            Ok((Content::Text(doc, page), size))
        })
    }

    fn read(
        self: Pin<&mut Self>,
        job: impl FnOnce() -> io::Result<(Content, String)> + Send + 'static,
    ) -> bool {
        let receiver = self.qt_thread();
        thread::Builder::new()
            .name("viewer".into())
            .spawn(move || {
                let result = job();
                let _ = receiver.queue(move |mut obj| match result {
                    Err(err) => obj.failed(QString::from(&err.to_string())),
                    Ok((Content::Picture(local), size)) => {
                        obj.picture(
                            QUrl::from_local_file(&QString::from(&local)),
                            QString::from(&size),
                        );
                    }
                    Ok((Content::Text(doc, page), size)) => {
                        let mut info =
                            format!("{}    ·    {size}    ·    Только чтение", page.label);
                        let previous = page.number > 1;
                        if previous || page.more {
                            use std::fmt::Write;
                            let _ = write!(info, "    ·    Страница {}", page.number);
                        }
                        obj.as_mut().rust_mut().size = size;
                        obj.as_mut().rust_mut().doc = Some(doc);
                        obj.page(
                            QString::from(&page.text),
                            QString::from(&info),
                            previous,
                            page.more,
                        );
                    }
                });
            })
            .is_ok()
    }
}
