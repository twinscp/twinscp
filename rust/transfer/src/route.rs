//! Open the control and passive data sockets through exactly the same route.
use crate::Session;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::net::{IpAddr, Ipv4Addr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

pub async fn connect(s: &Session, port: u16) -> Result<TcpStream> {
    timeout(s.deadline(), tunnel(s, port))
        .await
        .context("Истекло время подключения")?
}

async fn tunnel(s: &Session, port: u16) -> Result<TcpStream> {
    let host = s.host.trim_start_matches('[').trim_end_matches(']');
    ensure!(
        !host.is_empty()
            && !host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "/?#@".contains(c)),
        "Недопустимый адрес сервера"
    );
    let host = if let Ok(ip) = host.parse::<IpAddr>() {
        ip.to_string()
    } else {
        idna::domain_to_ascii_strict(host)
            .map_err(|_| anyhow::anyhow!("Недопустимое имя сервера"))?
    };
    let direct = matches!(s.proxy.as_str(), "" | "direct");
    let mut stream = if direct {
        TcpStream::connect((host.as_str(), port)).await?
    } else {
        ensure!(
            !s.proxy_host.is_empty() && s.proxy_port != 0,
            "Укажите хост и порт прокси"
        );
        TcpStream::connect((s.proxy_host.as_str(), s.proxy_port))
            .await
            .context("Не удалось подключиться к прокси")?
    };
    stream.set_nodelay(true)?;
    match s.proxy.as_str() {
        "" | "direct" => (),
        "HTTP" => http(&mut stream, s, &host, port).await?,
        "SOCKS4" => socks4(&mut stream, s, &host, port).await?,
        "SOCKS5" => socks5(&mut stream, s, &host, port).await?,
        _ => bail!("Неизвестный тип прокси"),
    }
    Ok(stream)
}

async fn http(socket: &mut TcpStream, s: &Session, host: &str, port: u16) -> Result<()> {
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let auth = if s.proxy_user.is_empty() {
        String::new()
    } else {
        let token = STANDARD.encode(format!("{}:{}", s.proxy_user, s.proxy_password));
        format!("Proxy-Authorization: Basic {token}\r\n")
    };
    socket
        .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{auth}\r\n").as_bytes())
        .await?;
    // Do not buffer past the headers: a server banner may follow in the same packet.
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        ensure!(reply.len() < 65_536, "Слишком длинный ответ HTTP-прокси");
        reply.push(socket.read_u8().await?);
    }
    let status = String::from_utf8_lossy(&reply);
    let mut words = status.lines().next().unwrap_or_default().split_whitespace();
    ensure!(
        words.next().is_some_and(|v| v.starts_with("HTTP/")),
        "Некорректный ответ HTTP-прокси"
    );
    let code = words.next().unwrap_or_default().parse::<u16>()?;
    ensure!(code == 200, "Прокси отклонил CONNECT (HTTP {code})");
    Ok(())
}

async fn socks4(socket: &mut TcpStream, s: &Session, host: &str, port: u16) -> Result<()> {
    ensure!(
        !s.proxy_user.contains('\0'),
        "Недопустимое имя пользователя SOCKS4"
    );
    let ip = host.parse::<Ipv4Addr>().ok();
    let mut data = vec![4, 1];
    data.extend(port.to_be_bytes());
    data.extend(ip.map_or([0, 0, 0, 1], |a| a.octets()));
    data.extend(s.proxy_user.as_bytes());
    data.push(0);
    if ip.is_none() {
        data.extend(host.as_bytes());
        data.push(0);
    }
    socket.write_all(&data).await?;
    let mut reply = [0; 8];
    socket.read_exact(&mut reply).await?;
    ensure!(reply[..2] == [0, 90], "Прокси отклонил соединение SOCKS4");
    Ok(())
}

fn field(packet: &mut Vec<u8>, value: &str) -> Result<()> {
    packet.push(u8::try_from(value.len()).context("Слишком длинное поле SOCKS5")?);
    packet.extend(value.as_bytes());
    Ok(())
}

async fn socks5(socket: &mut TcpStream, s: &Session, host: &str, port: u16) -> Result<()> {
    if s.proxy_user.is_empty() {
        socket.write_all(&[5, 1, 0]).await?;
    } else {
        socket.write_all(&[5, 2, 0, 2]).await?;
    }
    match socket.read_u16().await? {
        0x0500 => (),
        0x0502 if !s.proxy_user.is_empty() => {
            let mut auth = vec![1];
            field(&mut auth, &s.proxy_user)?;
            field(&mut auth, &s.proxy_password)?;
            socket.write_all(&auth).await?;
            ensure!(
                socket.read_u16().await? == 0x0100,
                "Прокси отклонил аутентификацию SOCKS5"
            );
        }
        _ => bail!("Прокси отклонил аутентификацию SOCKS5"),
    }
    let mut data = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => {
            data.push(1);
            data.extend(a.octets());
        }
        Ok(IpAddr::V6(a)) => {
            data.push(4);
            data.extend(a.octets());
        }
        Err(_) => {
            data.push(3);
            field(&mut data, host)?;
        }
    }
    data.extend(port.to_be_bytes());
    socket.write_all(&data).await?;
    ensure!(
        socket.read_u16().await? == 0x0500 && socket.read_u8().await? == 0,
        "Прокси отклонил соединение SOCKS5"
    );
    let length = match socket.read_u8().await? {
        1 => 4,
        4 => 16,
        3 => usize::from(socket.read_u8().await?),
        _ => bail!("Некорректный адрес SOCKS5"),
    };
    socket.read_exact(&mut vec![0; length + 2]).await?;
    Ok(())
}
