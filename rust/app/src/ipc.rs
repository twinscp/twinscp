//! The only child command line argument is a role. Data travels over
//! inherited anonymous pipes. Dropping the input is a graceful shutdown.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
};

pub(crate) struct Process {
    pub child: Child,
}

impl Process {
    pub fn spawn(role: &str) -> Result<Self> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.arg(role).stdin(Stdio::piped()).stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, Qt windows remain visible.
        }
        Ok(Self {
            child: cmd
                .spawn()
                .with_context(|| format!("Не удалось запустить TwinSCP {role}"))?,
        })
    }

    pub fn input(&mut self) -> Result<ChildStdin> {
        self.child.stdin.take().context("Нет входного канала")
    }

    pub fn output(&mut self) -> Result<BufReader<ChildStdout>> {
        Ok(BufReader::new(
            self.child.stdout.take().context("Нет выходного канала")?,
        ))
    }

    pub fn send(&mut self, data: &Value) -> Result<()> {
        frame(
            self.child.stdin.as_mut().context("Канал закрыт")?,
            data,
            None,
        )
    }

    pub fn finish(&mut self) -> Result<()> {
        self.child.stdin.take();
        ensure!(
            self.child.wait()?.success(),
            "Процесс TwinSCP завершился с ошибкой."
        );
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.child.stdin.take();
        self.child.stdout.take();
        let _ = self.child.wait();
    }
}

pub fn frame(pipe: &mut ChildStdin, data: &Value, rows: Option<&Value>) -> Result<()> {
    let mut pipe = std::io::BufWriter::new(pipe);
    serde_json::to_writer(&mut pipe, data)?;
    if let Some(rows) = rows {
        pipe.write_all(b"\t")?;
        serde_json::to_writer(&mut pipe, rows)?;
    }
    pipe.write_all(b"\n")?;
    pipe.flush()?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Window(Arc<Mutex<ChildStdin>>);

impl Window {
    pub fn new(pipe: ChildStdin) -> Self {
        Self(Arc::new(Mutex::new(pipe)))
    }

    pub fn emit(&self, data: &Value, rows: Option<&Value>) {
        // The supervisor also sees EOF if the window closes unexpectedly.
        let mut out = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = frame(&mut out, data, rows);
    }

    pub fn send(&self, data: &Value) {
        self.emit(data, None);
    }

    pub fn notice(&self, title: &str, message: &str) {
        self.send(&json!({"op":"notice","title":title,"message":message}));
    }
}

pub fn read_line(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|_| anyhow::anyhow!("Недопустимый ответ процесса TwinSCP."))
}

pub fn dialog(role: &str, request: &Value) -> Result<Value> {
    let mut proc = Process::spawn(role)?;
    proc.send(request)?;
    proc.child.stdin.take();
    let mut out = proc.output()?;
    let result = read_line(&mut out)?.context("Нет ответа диалога TwinSCP.")?;
    proc.finish()?;
    if let Some(error) = result["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(result)
}

pub fn message(caption: &str, text: &str, question: bool) -> Result<bool> {
    Ok(dialog(
        "--dialog",
        &json!({"dialog":"message","caption":caption,"text":text,"question":question}),
    )? == true)
}
