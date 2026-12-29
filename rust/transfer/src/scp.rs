//! Single-file SCP plus GNU filesystem commands on a shared SSH transport.
use crate::{
    copy::{Progress, pump},
    files::{DIR, Entry, FILE, parent, temporary, validate},
    ssh::Handle,
};
use anyhow::{Context, Result, bail, ensure};
use russh::{Channel, ChannelMsg, client::Msg};
use std::time::Duration;
use tokio::{
    fs::File,
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    time::timeout,
};

const STAT: &str = r"--printf=%f %s %Y %n\0";

fn command(args: &[&str]) -> Result<String> {
    let mut line = "LC_ALL=C".to_owned();
    for arg in args {
        ensure!(!arg.contains('\0'), "Недопустимый путь SSH");
        line.push_str(" '");
        line.push_str(&arg.replace('\'', "'\\''"));
        line.push('\'');
    }
    Ok(line)
}

fn check_path(path: &str) -> Result<()> {
    validate(path.rsplit('/').next().unwrap_or_default(), false)?;
    ensure!(
        !path.contains(['\r', '\n']),
        "SCP не поддерживает переносы строк в пути"
    );
    Ok(())
}

fn attrs(record: &str) -> Result<Entry> {
    let mut fields = record.splitn(4, ' ');
    let mode = u32::from_str_radix(fields.next().context("stat: режим")?, 16)?;
    let size = fields.next().context("stat: размер")?.parse()?;
    let time = fields.next().context("stat: время")?.parse::<i64>()?;
    let name = fields
        .next()
        .context("stat: имя")?
        .rsplit('/')
        .next()
        .unwrap_or_default();
    Ok(Entry::new(name, mode, size, time))
}

async fn ack(stream: &mut (impl AsyncRead + Unpin)) -> Result<()> {
    ensure!(
        stream.read_u8().await? == 0,
        "Сервер не подтвердил передачу SCP"
    );
    Ok(())
}

fn size(line: &[u8]) -> Result<u64> {
    let mut fields = line
        .strip_suffix(b"\n")
        .context("Оборван заголовок SCP")?
        .splitn(3, |&c| c == b' ');
    let mode = fields.next().context("Отсутствует режим SCP")?;
    ensure!(
        mode.len() == 5 && mode[0] == b'C' && mode[1..].iter().all(|n| matches!(n, b'0'..=b'7')),
        "Недопустимый режим файла SCP"
    );
    let digits = fields.next().context("Отсутствует размер SCP")?;
    ensure!(
        digits.len() <= 20
            && digits.iter().all(u8::is_ascii_digit)
            && fields.next().is_some_and(|s| !s.is_empty()),
        "Неверный заголовок SCP"
    );
    // Never use the filename sent by the server to choose a local destination.
    Ok(std::str::from_utf8(digits)?.parse()?)
}

pub struct Scp {
    pub ssh: Handle,
    pub wait: Duration,
}

impl Scp {
    async fn exec(&self, args: &[&str]) -> Result<Channel<Msg>> {
        let line = command(args)?;
        let channel = self.ssh.channel_open_session().await?;
        channel.exec(true, line).await?;
        Ok(channel)
    }

    async fn finish(&self, mut channel: Channel<Msg>, metadata: bool) -> Result<String> {
        let mut output = Vec::new();
        let mut error = Vec::new();
        let mut code = None;
        while let Some(msg) = timeout(self.wait, channel.wait()).await? {
            match msg {
                ChannelMsg::Data { data } => {
                    ensure!(metadata, "Лишние данные в потоке SCP");
                    output.extend_from_slice(&data);
                }
                ChannelMsg::ExtendedData { data, .. } => {
                    if error.len() < 8192 {
                        error.extend_from_slice(&data);
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Failure | ChannelMsg::ExitSignal { .. } => {
                    bail!("Команда SSH отклонена")
                }
                _ => (),
            }
        }
        if code != Some(0) {
            let error = String::from_utf8_lossy(&error);
            let error = error.trim();
            if error.ends_with(": No such file or directory") {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
            }
            ensure!(!error.is_empty(), "Ошибка выполнения команды SSH");
            bail!("{error}");
        }
        Ok(String::from_utf8(output)?)
    }

    pub async fn run(&self, args: &[&str]) -> Result<String> {
        let channel = timeout(self.wait, self.exec(args)).await??;
        self.finish(channel, true).await
    }

    pub async fn normalize(&self, path: &str) -> Result<String> {
        let output = self.run(&["realpath", "-ze", "--", path]).await?;
        let path = output
            .strip_suffix('\0')
            .context("Неверный ответ realpath")?;
        ensure!(
            path.starts_with('/') && !path.contains('\0'),
            "Ожидался абсолютный путь к каталогу"
        );
        Ok(path.to_owned())
    }

    pub async fn stat(&self, path: &str) -> Result<Option<Entry>> {
        match self.run(&["stat", STAT, "--", path]).await {
            Ok(data) => Ok(Some(attrs(data.trim_end_matches('\0'))?)),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        ensure!(
            path.starts_with('/') && self.stat(path).await?.is_some_and(|e| e.kind() == DIR),
            "Ожидался каталог"
        );
        let text = self
            .run(&[
                "find",
                path,
                "-mindepth",
                "1",
                "-maxdepth",
                "1",
                "-exec",
                "stat",
                STAT,
                "--",
                "{}",
                "+",
            ])
            .await?;
        text.split_terminator('\0').map(attrs).collect()
    }

    pub async fn rename(&self, src: &str, dst: &str, replace: bool) -> Result<()> {
        self.run(&["mv", if replace { "-fT" } else { "-nT" }, "--", src, dst])
            .await?;
        // GNU mv -n may report success when the destination already exists.
        ensure!(self.stat(src).await?.is_none(), "Уже существует: {dst}");
        Ok(())
    }

    pub async fn download(
        &self,
        path: &str,
        out: &mut File,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        check_path(path)?;
        let mut channel = timeout(self.wait, self.exec(&["scp", "-f", "--", path])).await??;
        let mut writer = channel.make_writer();
        writer.write_all(&[0]).await?;
        {
            let mut reader = BufReader::new(channel.make_reader());
            let mut header = Vec::new();
            timeout(
                self.wait,
                (&mut reader).take(8192).read_until(b'\n', &mut header),
            )
            .await??;
            let len = size(&header)?;
            writer.write_all(&[0]).await?;
            let n = pump(&mut (&mut reader).take(len), out, progress, self.wait).await?;
            ensure!(n == len, "Неполная передача SCP");
            timeout(self.wait, ack(&mut reader)).await??;
            ensure!(reader.buffer().is_empty(), "Лишние данные SCP");
            writer.write_all(&[0]).await?;
        }
        self.finish(channel, false).await?;
        Ok(())
    }

    async fn send(
        &self,
        path: &str,
        file: &mut File,
        len: u64,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        let mut channel = timeout(self.wait, self.exec(&["scp", "-t", "--", path])).await??;
        let mut writer = channel.make_writer();
        {
            let mut reader = channel.make_reader();
            timeout(self.wait, ack(&mut reader)).await??;
            writer
                .write_all(format!("C0600 {len} data\n").as_bytes())
                .await?;
            timeout(self.wait, ack(&mut reader)).await??;
            let sent = pump(
                &mut (&mut *file).take(len),
                &mut writer,
                progress,
                self.wait,
            )
            .await?;
            ensure!(
                sent == len && file.read(&mut [0]).await? == 0,
                "Файл изменился во время передачи"
            );
            writer.write_all(&[0]).await?;
            timeout(self.wait, ack(&mut reader)).await??;
        }
        channel.eof().await?;
        self.finish(channel, false).await?;
        Ok(())
    }

    pub async fn upload(
        &self,
        path: &str,
        file: &mut File,
        len: u64,
        old: Option<&Entry>,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        check_path(path)?;
        let mode = old.map_or(0o644, |e| e.mode & 0o777);
        let temp = temporary(parent(path));
        let result = async {
            self.send(&temp, file, len, progress).await?;
            ensure!(
                self.stat(&temp)
                    .await?
                    .is_some_and(|e| e.kind() == FILE && e.size == len),
                "Не совпадает размер файла на SCP-сервере"
            );
            self.run(&["chmod", "--", &format!("{mode:o}"), &temp])
                .await?;
            self.rename(&temp, path, old.is_some()).await
        }
        .await;
        if result.is_err() {
            let _ = self.run(&["unlink", "--", &temp]).await;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_and_shell_arguments() {
        assert_eq!(
            command(&["scp", "--", "a ' $f ;"]).unwrap(),
            "LC_ALL=C 'scp' '--' 'a '\\'' $f ;'"
        );
        assert!(check_path("/a\nb").is_err());
        assert_eq!(size(b"C0600 0 empty\n").unwrap(), 0);
        for bad in [
            b"C0666 0 a".as_slice(),
            b"D0755 0 dir\n",
            b"C0644 -1 bad\n",
            b"C0777 123 \n",
        ] {
            assert!(size(bad).is_err());
        }
    }
}
