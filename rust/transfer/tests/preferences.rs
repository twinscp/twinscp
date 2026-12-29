use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use twinscp_transfer::{probe_proxy, valid_editor};

#[test]
fn probe_unsaved_http_proxy() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = json!({
        "host":"https://bad", "port":443, "proxy":"HTTP",
        "proxy_host":"127.0.0.1", "proxy_port":listener.local_addr().unwrap().port(),
        "proxy_user":"user", "proxy_password":"test"
    });
    assert!(
        probe_proxy(settings.clone())
            .unwrap_err()
            .to_string()
            .contains("без схемы")
    );
    settings["host"] = "[::1]".into();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let lines: Vec<_> = BufReader::new(&socket)
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .collect();
        assert_eq!(lines[0], "CONNECT [::1]:443 HTTP/1.1");
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Proxy-Authorization: Basic "))
        );
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
    });
    probe_proxy(settings).unwrap();
    server.join().unwrap();
}

#[test]
fn editor_command_requires_an_executable_or_automatic_mode() {
    assert!(valid_editor(""));
    assert!(valid_editor(r#""C:\My Editor\edit.exe" "{file}""#));
    assert!(!valid_editor(r#""{file}" /edit"#));
    assert!(!valid_editor(r#""""#));
}
