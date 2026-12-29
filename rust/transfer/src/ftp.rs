//! Passive FTP and FTPS. A connection owns its TLS session cache, shared
//! between the control socket and its private data sockets only.
use crate::{
    Session,
    copy::{Progress, pump},
    files::{Entry, parent, temporary},
    listing, route,
};
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;
use tokio::{
    fs::File,
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    },
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

trait Socket: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Socket for T {}
type Stream = Box<dyn Socket>;

pub struct Ftp {
    s: Arc<Session>,
    control: BufReader<Stream>,
    tls: Option<TlsConnector>,
    home: String,
    mlst: bool,
}

#[derive(Debug)]
pub struct Reply {
    pub code: u16,
    text: String,
}
impl std::fmt::Display for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FTP: {}", self.text.trim())
    }
}
impl std::error::Error for Reply {}

impl Reply {
    fn expect(self, expected: &[u16]) -> Result<String> {
        if expected.contains(&self.code) {
            Ok(self.text)
        } else {
            Err(self.into())
        }
    }
    fn unsupported(&self) -> bool {
        matches!(self.code, 500 | 501 | 502 | 504)
    }
}

async fn reply(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Reply> {
    let mut text = String::new();
    let mut end = None;
    loop {
        let start = text.len();
        let limit = 65536 - start;
        (&mut *reader)
            .take(limit as u64)
            .read_line(&mut text)
            .await?;
        let line = &text[start..];
        ensure!(
            text.len() < 65536 && line.ends_with('\n'),
            "Неполный или слишком длинный ответ FTP"
        );
        if let Some(ref prefix) = end {
            if !line.starts_with(prefix as &str) {
                continue;
            }
        } else if line.as_bytes().get(3) == Some(&b'-') {
            end = Some(format!("{} ", line.get(..3).context("Неверный код FTP")?));
            continue;
        }
        let code = text.get(..3).context("Неверный ответ FTP")?.parse()?;
        return Ok(Reply { code, text });
    }
}

async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    cmd: &str,
) -> Result<Reply> {
    ensure!(
        !cmd.contains(['\r', '\n', '\0']),
        "Недопустимый перевод строки в команде FTP"
    );
    reader.write_all(format!("{cmd}\r\n").as_bytes()).await?;
    reader.flush().await?;
    reply(reader).await
}

fn tls_config(s: &Session) -> Result<TlsConnector> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if !s.ca_file.is_empty() {
        let mut added = false;
        for cert in CertificateDer::pem_file_iter(&s.ca_file).context("Файл CA")? {
            roots.add(cert?)?;
            added = true;
        }
        ensure!(added, "В файле CA нет сертификатов");
    }
    #[allow(
        deprecated,
        reason = "The MinGW build uses rustls with the ring provider"
    )]
    let config = ClientConfig::builder_with_provider(
        tokio_rustls::rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn protect(tls: Option<&TlsConnector>, s: &Session, socket: TcpStream) -> Result<Stream> {
    if let Some(connector) = tls {
        let host = ServerName::try_from(s.host.clone())?;
        let stream = timeout(s.deadline(), connector.connect(host, socket))
            .await?
            .context("Не удалось установить защищённое соединение FTPS")?;
        Ok(Box::new(stream))
    } else {
        Ok(Box::new(socket))
    }
}

fn pasv(reply: &str) -> Result<u16> {
    let parts = reply
        .split_once('(')
        .and_then(|(_, v)| v.split_once(')'))
        .context("Ошибка PASV")?
        .0;
    let numbers: Vec<u8> = parts
        .split(',')
        .map(|s| s.trim().parse())
        .collect::<Result<_, _>>()?;
    ensure!(numbers.len() == 6, "Ошибка PASV");
    Ok(u16::from_be_bytes([numbers[4], numbers[5]]))
}

async fn protect_data(control: &mut BufReader<impl AsyncRead + AsyncWrite + Unpin>) -> Result<()> {
    command(control, "PBSZ 0").await?.expect(&[200])?;
    command(control, "PROT P").await?.expect(&[200])?;
    Ok(())
}

impl Ftp {
    pub async fn connect(s: Arc<Session>) -> Result<Self> {
        let tls = if s.protocol == "FTPS" {
            Some(tls_config(&s)?)
        } else {
            None
        };
        let raw = route::connect(&s, s.port).await?;
        let implicit = tls.is_some() && s.tls_mode == "implicit";
        let mut control = if implicit {
            let mut reader = BufReader::new(protect(tls.as_ref(), &s, raw).await?);
            reply(&mut reader).await?.expect(&[220])?;
            reader
        } else {
            let mut reader = BufReader::new(raw);
            reply(&mut reader).await?.expect(&[220])?;
            if tls.is_some() {
                command(&mut reader, "AUTH TLS")
                    .await?
                    .expect(&[234, 334])?;
            }
            ensure!(
                reader.buffer().is_empty(),
                "Лишние данные в приветствии FTP"
            );
            BufReader::new(protect(tls.as_ref(), &s, reader.into_inner()).await?)
        };
        let user = if s.user.is_empty() {
            "anonymous"
        } else {
            &s.user
        };
        let response = command(&mut control, &format!("USER {user}")).await?;
        if response.code == 331 {
            let password = if user == "anonymous" && s.password.is_empty() {
                "anonymous@"
            } else {
                &s.password
            };
            command(&mut control, &format!("PASS {password}"))
                .await?
                .expect(&[230, 202])?;
        } else {
            response.expect(&[230])?;
        }
        if tls.is_some() {
            protect_data(&mut control).await?;
        }
        let mut ftp = Self {
            s,
            control,
            tls,
            home: String::new(),
            mlst: true,
        };
        ftp.home = ftp.pwd().await?;
        Ok(ftp)
    }

    async fn cmd(&mut self, cmd: &str) -> Result<Reply> {
        timeout(self.s.deadline(), command(&mut self.control, cmd)).await?
    }
    pub async fn ok(&mut self, cmd: &str) -> Result<()> {
        let answer = self.cmd(cmd).await?;
        if cmd.starts_with("SITE CHMOD ") && answer.unsupported() {
            return Err(anyhow::Error::new(answer).context("Сервер не поддерживает SITE CHMOD"));
        }
        if answer.code / 100 != 2 {
            return Err(answer.into());
        }
        Ok(())
    }
    async fn pwd(&mut self) -> Result<String> {
        let response = self.cmd("PWD").await?.expect(&[257])?;
        let mut chars = response
            .strip_prefix("257 \"")
            .context("Неверный ответ PWD")?
            .chars()
            .peekable();
        let mut path = String::new();
        while let Some(c) = chars.next() {
            if c == '"' && chars.next_if_eq(&'"').is_none() {
                ensure!(path.starts_with('/'), "Ожидался абсолютный путь FTP");
                return Ok(path);
            }
            path.push(c);
        }
        bail!("Неверный ответ PWD")
    }
    pub async fn normalize(&mut self, path: &str) -> Result<String> {
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("{}/{path}", self.home.trim_end_matches('/'))
        };
        self.ok(&format!("CWD {path}")).await?;
        self.pwd().await
    }

    async fn data(&mut self, cmd: &str) -> Result<Stream> {
        self.ok("TYPE I").await?;
        let port = if self.s.host.contains(':') {
            let response = self.cmd("EPSV").await?.expect(&[229])?;
            response.split('|').nth(3).context("Ошибка EPSV")?.parse()?
        } else {
            pasv(&self.cmd("PASV").await?.expect(&[227])?)?
        };
        ensure!(port > 0, "Некорректный пассивный порт");
        // Do not connect to an address from a PASV response or the proxy peer.
        let raw = route::connect(&self.s, port).await?;
        self.cmd(cmd).await?.expect(&[125, 150])?;
        protect(self.tls.as_ref(), &self.s, raw).await
    }
    async fn finish(&mut self, mut stream: Stream) -> Result<()> {
        timeout(self.s.deadline(), stream.shutdown()).await??;
        drop(stream);
        timeout(self.s.deadline(), reply(&mut self.control))
            .await??
            .expect(&[226, 250])?;
        Ok(())
    }

    async fn lines(&mut self, cmd: &str) -> Result<String> {
        let mut stream = self.data(cmd).await?;
        let mut text = String::new();
        timeout(self.s.deadline(), stream.read_to_string(&mut text)).await??;
        self.finish(stream).await?;
        Ok(text)
    }
    pub async fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let text = self.lines(&format!("MLSD {path}")).await;
        let (text, legacy) = match text {
            Ok(raw) => (raw, false),
            Err(e) if e.downcast_ref::<Reply>().is_some_and(Reply::unsupported) => {
                (self.lines(&format!("LIST {path}")).await?, true)
            }
            Err(e) => return Err(e),
        };
        text.lines()
            .filter_map(|line| {
                if legacy {
                    listing::list(line)
                } else {
                    listing::facts(line, None)
                }
                .transpose()
            })
            .collect()
    }
    pub async fn stat(&mut self, path: &str) -> Result<Option<Entry>> {
        let name = path.rsplit('/').next().unwrap_or_default();
        if self.mlst {
            let answer = self.cmd(&format!("MLST {path}")).await?;
            if answer.unsupported() {
                self.mlst = false;
            } else if answer.code != 550 {
                let text = answer.expect(&[250])?;
                for raw in text.lines() {
                    let line = raw.trim_start();
                    if line
                        .split_whitespace()
                        .next()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("type="))
                    {
                        return listing::facts(line, Some(name));
                    }
                }
            }
        }
        // 550 can also mean access denied. Confirm absence in the parent list.
        Ok(self
            .list(parent(path))
            .await?
            .into_iter()
            .find(|e| e.name == name))
    }
    pub async fn permissions(&mut self, path: &str) -> Result<Option<u32>> {
        let name = path.rsplit('/').next().unwrap_or_default();
        let lines = match self.lines(&format!("LIST {}", parent(path))).await {
            Err(e) if e.downcast_ref::<Reply>().is_some_and(|r| r.code / 100 == 5) => {
                return Ok(None);
            }
            result => result?,
        };
        Ok(lines
            .lines()
            .filter_map(|s| listing::list(s).ok().flatten())
            .find(|e| e.name == name && e.permissions_known)
            .map(|e| e.mode & 0o7777))
    }
    pub async fn rename(&mut self, src: &str, dst: &str) -> Result<()> {
        self.cmd(&format!("RNFR {src}")).await?.expect(&[350])?;
        self.ok(&format!("RNTO {dst}")).await
    }
    pub async fn download(
        &mut self,
        path: &str,
        out: &mut File,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        let mut stream = self.data(&format!("RETR {path}")).await?;
        pump(&mut stream, out, progress, self.s.deadline()).await?;
        self.finish(stream).await
    }
    pub async fn upload(
        &mut self,
        path: &str,
        file: &mut File,
        len: u64,
        replace: bool,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        let target = if replace {
            path.to_owned()
        } else {
            temporary(parent(path))
        };
        let result = async {
            let mut stream = self.data(&format!("STOR {target}")).await?;
            let n = pump(file, &mut stream, progress, self.s.deadline()).await?;
            self.finish(stream).await?;
            ensure!(
                n == len && self.stat(&target).await?.is_some_and(|e| e.size == len),
                "Не совпадает размер файла на FTP-сервере"
            );
            if !replace {
                ensure!(self.stat(path).await?.is_none(), "Уже существует: {path}");
                self.rename(&target, path).await?;
            }
            Ok(())
        }
        .await;
        if !replace && result.is_err() {
            let _ = self.ok(&format!("DELE {target}")).await;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn private_data_is_required_on_every_tls_connection() {
        for failure in [None, Some("PBSZ 0"), Some("PROT P")] {
            let (client, server) = tokio::io::duplex(128);
            let mut client = BufReader::new(client);
            let mut server = BufReader::new(server);
            let script = async {
                for cmd in ["PBSZ 0", "PROT P"] {
                    let mut line = String::new();
                    server.read_line(&mut line).await.unwrap();
                    assert_eq!(line, format!("{cmd}\r\n"));
                    if Some(cmd) == failure {
                        server.write_all(b"534 Refused\r\n").await.unwrap();
                        break;
                    }
                    server.write_all(b"200 OK\r\n").await.unwrap();
                }
            };
            let (result, ()) = timeout(std::time::Duration::from_secs(2), async {
                tokio::join!(protect_data(&mut client), script)
            })
            .await
            .unwrap();
            assert_eq!(result.is_err(), failure.is_some());
        }
    }

    #[tokio::test]
    async fn multiline_and_truncated_replies() {
        let mut lines =
            BufReader::new(b"220-Test\r\nOther text\r\n220 OK\r\n331 Password".as_slice());
        assert_eq!(reply(&mut lines).await.unwrap().code, 220);
        assert!(reply(&mut lines).await.is_err());
    }
}
