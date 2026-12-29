mod bridge;
mod commander;
mod preferences;
mod viewer;

use std::{
    env, fs, io,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{QGuiApplication, QMap, QQmlApplicationEngine, QString, QUrl, QVariant};
use serde::{Deserialize, Serialize};
use twinscp_core::{permissions::Mode, winscp};
use twinscp_vault::System as NativeVault;

fn host(request: serde_json::Value) -> anyhow::Result<serde_json::Value> {
    use std::io::Write;
    {
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &request)?;
        // Release the form before waiting for a potentially long network probe.
        drop(request);
        out.write_all(b"\n")?;
        out.flush()?;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let mut reply: serde_json::Value = serde_json::from_str(&line)?;
    if let Some(message) = reply["error"].as_str() {
        anyhow::bail!("{message}");
    }
    Ok(reply["result"].take())
}

#[derive(Deserialize)]
#[serde(tag = "dialog", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Message {
        caption: String,
        text: String,
        question: bool,
    },
    Permissions {
        path: String,
        mode: Option<u16>,
    },
    Import {
        path: PathBuf,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Reply {
    Confirmed(bool),
    Permissions { mode: u16 },
    Imported(winscp::Import),
    Error { error: String },
    Cancelled,
}

fn dialog(request: &Request) -> Result<Reply, String> {
    let mut properties = QMap::default();
    let url = match request {
        Request::Message {
            caption,
            text,
            question,
        } => {
            for (key, value) in [("caption", caption), ("message", text)] {
                properties.insert(QString::from(key), QVariant::from(&QString::from(value)));
            }
            properties.insert(QString::from("question"), QVariant::from(question));
            "qrc:/qt/qml/TwinSCP/qml/Message.qml"
        }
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
    run_qml(url, &properties)?;

    // Do filesystem work in the dialog process only after
    // the dialog's event loop has exited, with no live GUI objects.
    match (request, CHOICE.get()) {
        (Request::Message { question: true, .. }, Some(Choice::Confirmed)) => {
            Ok(Reply::Confirmed(true))
        }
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

fn run_qml(
    url: &str,
    properties: &QMap<cxx_qt_lib::QMapPair_QString_QVariant>,
) -> Result<(), String> {
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let mut engine = engine.as_mut().ok_or("Не удалось запустить QML.")?;
    let failed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&failed);
    let _guard = engine.as_mut().on_object_creation_failed(move |_, _| {
        flag.store(true, Ordering::Relaxed);
    });
    engine.as_mut().set_initial_properties(properties);
    engine.load(&QUrl::from(url));
    if failed.load(Ordering::Relaxed) {
        return Err("Не удалось открыть окно TwinSCP.".into());
    }
    if app.as_mut().ok_or("Не удалось запустить Qt.")?.exec() != 0 {
        return Err("Ошибка выполнения Qt.".into());
    }
    Ok(())
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    if let Some(arg) = args.next() {
        if arg == "--transport" {
            twinscp_transfer::serve()?;
            return Ok(ExitCode::SUCCESS);
        }
        if arg == "--workspace" {
            run_qml("qrc:/qt/qml/TwinSCP/qml/Workspace.qml", &QMap::default())?;
            return Ok(ExitCode::SUCCESS);
        }
        if arg == "--manager" {
            run_qml(
                "qrc:/qt/qml/TwinSCP/qml/SessionManager.qml",
                &QMap::default(),
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        if arg == "--preferences" {
            let init = serde_json::from_reader(io::stdin().lock())?;
            preferences::CONFIG
                .set(init)
                .map_err(|_| "Окно уже открыто.")?;
            run_qml("qrc:/qt/qml/TwinSCP/qml/Preferences.qml", &QMap::default())?;
            serde_json::to_writer(
                io::stdout().lock(),
                &serde_json::json!({"result":preferences::SAVED.get()}),
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        if arg == "--storage" {
            let input: serde_json::Value = serde_json::from_reader(io::stdin().lock())?;
            let result = if input["op"] == "preferences" {
                let path: PathBuf = serde_json::from_value(input["path"].clone())?;
                twinscp_core::preferences::Preferences::load(&path, &NativeVault)
                    .map(|(settings, warning)| serde_json::json!({"settings": settings, "warning": warning}))
            } else {
                twinscp_core::storage::request(input)
            };
            let reply = match result {
                Ok(result) => serde_json::json!({"result":result}),
                Err(error) => serde_json::json!({"error":error.to_string()}),
            };
            serde_json::to_writer(io::stdout().lock(), &reply)?;
            return Ok(ExitCode::SUCCESS);
        }
        if arg != "--dialog" || args.next().is_some() {
            return Err("Запустите TwinSCP без аргументов.".into());
        }
        let request: Request = serde_json::from_reader(io::stdin().lock())?;
        let reply = dialog(&request).unwrap_or_else(|error| Reply::Error { error });
        serde_json::to_writer(io::stdout().lock(), &reply)?;
        return Ok(ExitCode::SUCCESS);
    }

    twinscp_app::run()?;
    Ok(ExitCode::SUCCESS)
}
