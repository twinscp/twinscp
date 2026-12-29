mod bridge;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{QGuiApplication, QMap, QQmlApplicationEngine, QString, QUrl, QVariant};
use serde::{Deserialize, Serialize};
use twinscp_core::{permissions::Mode, winscp};

#[derive(Deserialize)]
#[serde(tag = "dialog", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Permissions { path: String, mode: Option<u16> },
    Import { path: PathBuf },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Reply {
    Permissions { mode: u16 },
    Imported(winscp::Import),
    Error { error: String },
    Cancelled,
}

fn dialog(request: &Request) -> Result<Reply, String> {
    let mut properties = QMap::default();
    let url = match request {
        Request::Permissions { path, mode } => {
            let digits = match mode {
                Some(n) => Mode::new(*n).ok_or("Недопустимый режим доступа.")?.octal(),
                None => String::new(),
            };
            properties.insert(
                QString::from("filePath"),
                QVariant::from(&QString::from(path)),
            );
            properties.insert(
                QString::from("initialMode"),
                QVariant::from(&QString::from(&digits)),
            );
            "qrc:/qt/qml/TwinSCP/qml/Permissions.qml"
        }
        Request::Import { .. } => "qrc:/qt/qml/TwinSCP/qml/ImportPaths.qml",
    };
    {
        let mut app = QGuiApplication::new();
        let mut engine = QQmlApplicationEngine::new();
        let mut engine = engine.as_mut().ok_or("Не удалось запустить QML.")?;
        let failed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&failed);
        let _guard = engine.as_mut().on_object_creation_failed(move |_, _| {
            flag.store(true, Ordering::Relaxed);
        });
        engine.as_mut().set_initial_properties(&properties);
        engine.load(&QUrl::from(url));
        if failed.load(Ordering::Relaxed) {
            return Err("Не удалось открыть окно TwinSCP.".into());
        }
        if app.as_mut().ok_or("Не удалось запустить Qt.")?.exec() != 0 {
            return Err("Ошибка выполнения Qt.".into());
        }
    }

    // The parent uses QProcess asynchronously. Do filesystem work only after
    // the dialog's event loop has exited, with no live GUI objects.
    match (request, CHOICE.get()) {
        (_, None) => Ok(Reply::Cancelled),
        (Request::Permissions { .. }, Some(Choice::Permissions(mode))) => {
            Ok(Reply::Permissions { mode: mode.bits() })
        }
        (Request::Import { path }, Some(Choice::Prefix { source, target })) => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            Ok(Reply::Imported(winscp::parse(&bytes, source, target)?))
        }
        _ => Err("Неожиданный ответ диалога.".into()),
    }
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    if let Some(arg) = args.next() {
        if arg != "--dialog" || args.next().is_some() {
            return Err("Запустите TwinSCP без аргументов.".into());
        }
        let request: Request = serde_json::from_reader(io::stdin().lock())?;
        let reply = dialog(&request).unwrap_or_else(|error| Reply::Error { error });
        serde_json::to_writer(io::stdout().lock(), &reply)?;
        return Ok(ExitCode::SUCCESS);
    }

    // During the migration the existing application still owns the session
    // store, keyring, network connections and all tab lifetimes.
    let python = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    if !Path::new("main.py").is_file() || !Path::new(python).is_file() {
        return Err("Запустите из корня TwinSCP после установки зависимостей в .venv.".into());
    }
    let status = Command::new(python)
        .arg("main.py")
        .arg("--native-dialogs")
        .arg(env::current_exe()?)
        .status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
