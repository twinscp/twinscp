//! QProcess-style editor commands, passed directly to the executable.
//! File names are substituted only after tokenization, never through a shell.
use anyhow::{Context, Result, ensure};
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn split(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quoted = false;
    let mut run_length = 0;
    for ch in command.chars() {
        if ch == '"' {
            run_length += 1;
            if run_length == 3 {
                arg.push('"');
                run_length = 0;
            }
            continue;
        }
        if run_length == 1 {
            quoted = !quoted;
        }
        run_length = 0;
        if !quoted && ch.is_whitespace() {
            if !arg.is_empty() {
                args.push(std::mem::take(&mut arg));
            }
        } else {
            arg.push(ch);
        }
    }
    if !arg.is_empty() {
        args.push(arg);
    }
    args
}

#[must_use]
pub fn valid_editor(command: &str) -> bool {
    command.trim().is_empty()
        || split(command)
            .first()
            .is_some_and(|p| !p.contains("{file}"))
}

fn find(name: &str) -> Option<PathBuf> {
    let name = Path::new(name);
    let resolve = |p: PathBuf| {
        if cfg!(windows) && p.extension().is_none() {
            ["exe", "com", "cmd", "bat"]
                .iter()
                .map(|ext| p.with_extension(ext))
                .find(|x| x.is_file())
        } else if p.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if p.metadata().ok()?.permissions().mode() & 0o111 == 0 {
                    return None;
                }
            }
            Some(p)
        } else {
            None
        }
    };
    if name.components().count() > 1 {
        return resolve(name.to_owned());
    }
    env::split_paths(&env::var_os("PATH")?).find_map(|dir| resolve(dir.join(name)))
}

fn command(command: &str, path: &str) -> Result<(PathBuf, Vec<String>)> {
    let (program, mut args) = if command.is_empty() {
        let mut defaults = vec!["code", "gedit"];
        if cfg!(windows) {
            defaults.push("notepad.exe");
        }
        if let Some(program) = defaults.into_iter().find_map(find) {
            (program, Vec::new())
        } else if cfg!(target_os = "macos") {
            (PathBuf::from("open"), vec!["-e".into()])
        } else {
            anyhow::bail!("Укажите команду редактора в настройках TwinSCP")
        }
    } else {
        let mut tokens = split(command).into_iter();
        let name = tokens.next().context("Пустая команда редактора.")?;
        (
            find(&name).unwrap_or_else(|| PathBuf::from(name)),
            tokens.collect(),
        )
    };
    #[cfg(windows)]
    let program = {
        let name = program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if name == "code.cmd" {
            program
                .parent()
                .and_then(Path::parent)
                .context("Не найден Code.exe")?
                .join("Code.exe")
        } else {
            let name = name.trim_end_matches([' ', '.']);
            ensure!(
                !matches!(name.rsplit_once('.'), Some((_, "cmd" | "bat"))),
                "Укажите исполняемый файл редактора вместо командного сценария."
            );
            program
        }
    };
    if !args.iter().any(|arg| arg.contains("{file}")) {
        args.push("{file}".into());
    }
    for arg in &mut args {
        *arg = arg.replace("{file}", path);
    }
    Ok((program, args))
}

pub fn launch(command_line: &str, local: &Path) -> Result<()> {
    ensure!(
        local.symlink_metadata()?.is_file(),
        "Ожидался обычный файл: {}",
        local.display()
    );
    let (program, args) = command(command_line, local.to_str().context("Недопустимый путь")?)?;
    let mut process = Command::new(&program);
    process
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        process.creation_flags(0x0800_0200);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }
    let child = process
        .spawn()
        .with_context(|| format!("Не удалось запустить редактор {}", program.display()))?;
    #[cfg(unix)]
    std::thread::Builder::new()
        .name("editor-wait".into())
        .spawn(move || {
            let mut child = child;
            let _ = child.wait();
        })?;
    #[cfg(not(unix))]
    drop(child);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn substitution_is_one_literal_argument() {
        let name = "Путь с пробелами & $x;имя.txt";
        for input in [r#""some editor" --new "{file}""#, r#""some editor" --new"#] {
            let (program, args) = command(input, name).unwrap();
            assert_eq!(program, Path::new("some editor"));
            assert_eq!(args, ["--new", name]);
        }
        assert_eq!(split(r#"test --arg="""q""""#), ["test", "--arg=\"q\""]);
        assert!(command("   ", name).is_err());
        #[cfg(windows)]
        assert!(command("my.cmd {file}", name).is_err());
    }
}
