//! One application preferences window per child process. The host supplies
//! the active settings (including an optional password held only in memory).
#![allow(
    unsafe_code,
    clippy::unnecessary_box_returns,
    reason = "Generated QObject ABI"
)]
use cxx_qt::Threading;
use cxx_qt_lib::{QString, QUrl};
use serde::Deserialize;
use std::{path::PathBuf, pin::Pin, sync::OnceLock, thread};
use twinscp_core::preferences::Preferences;

#[derive(Deserialize)]
pub struct Init {
    pub path: PathBuf,
    pub settings: Preferences,
    pub proxy: bool,
}
pub static CONFIG: OnceLock<Init> = OnceLock::new();
pub static SAVED: OnceLock<Preferences> = OnceLock::new();

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
    }
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type PreferencesModel = super::PreferencesModelRust;
        #[qinvokable]
        fn initial(&self, reset: bool) -> QString;
        #[qinvokable]
        #[cxx_name = "proxyPage"]
        fn proxy_page(&self) -> bool;
        #[qinvokable]
        #[cxx_name = "localPath"]
        fn local_path(&self, url: &QUrl) -> QString;
        #[qinvokable]
        #[cxx_name = "validEditor"]
        fn valid_editor(&self, command: &QString) -> bool;
        #[qinvokable]
        fn save(self: Pin<&mut Self>, data: &QString) -> bool;
        #[qinvokable]
        fn probe(self: Pin<&mut Self>, data: &QString) -> bool;
        #[qsignal]
        fn finished(self: Pin<&mut Self>, success: bool, message: QString);
        #[qsignal]
        fn tested(self: Pin<&mut Self>, message: QString);
    }
    impl cxx_qt::Threading for PreferencesModel {}
}

#[derive(Default)]
pub struct PreferencesModelRust;

fn save(data: &str) -> anyhow::Result<String> {
    let Some(config) = CONFIG.get() else {
        anyhow::bail!("Не задан путь к настройкам.");
    };
    let mut prefs: Preferences = serde_json::from_str(data)?;
    anyhow::ensure!(
        twinscp_transfer::valid_editor(&prefs.settings.editor),
        "Сначала укажите исполняемый файл редактора."
    );
    let warning = prefs.save(&config.settings, &config.path, &crate::NativeVault)?;
    let _ = SAVED.set(prefs);
    Ok(warning)
}

#[forbid(unsafe_code)]
#[allow(clippy::unused_self, reason = "Invoked by QML on this instance")]
impl ffi::PreferencesModel {
    pub fn initial(&self, reset: bool) -> QString {
        let defaults = Preferences::default();
        let data = CONFIG
            .get()
            .filter(|_| !reset)
            .map_or(&defaults, |c| &c.settings);
        QString::from(&serde_json::to_string(data).unwrap_or_default())
    }
    pub fn proxy_page(&self) -> bool {
        CONFIG.get().is_some_and(|c| c.proxy)
    }
    pub fn local_path(&self, url: &QUrl) -> QString {
        url.to_local_file().unwrap_or_default()
    }

    pub fn valid_editor(&self, command: &QString) -> bool {
        twinscp_transfer::valid_editor(&command.to_string())
    }
    pub fn save(self: Pin<&mut Self>, data: &QString) -> bool {
        let data = data.to_string();
        let gui = self.qt_thread();
        thread::Builder::new()
            .name("preferences".into())
            .spawn(move || {
                let result = save(&data);
                let success = result.is_ok();
                let message = result.unwrap_or_else(|e| format!("{e:#}"));
                let _ = gui.queue(move |obj| obj.finished(success, QString::from(&message)));
            })
            .is_ok()
    }
    pub fn probe(self: Pin<&mut Self>, data: &QString) -> bool {
        let data = data.to_string();
        let gui = self.qt_thread();
        thread::Builder::new()
            .name("proxy-probe".into())
            .spawn(move || {
                let result = serde_json::from_str(&data)
                    .map_err(anyhow::Error::from)
                    .and_then(twinscp_transfer::probe_proxy);
                let message = match result {
                    Ok(ms) => format!("Туннель открыт за {ms} мс."),
                    Err(e) => format!("Ошибка подключения. {e:#}"),
                };
                let _ = gui.queue(move |obj| obj.tested(QString::from(&message)));
            })
            .is_ok()
    }
}
