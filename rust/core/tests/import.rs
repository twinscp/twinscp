use std::path::Path;
use twinscp_core::winscp::parse;

#[test]
fn nested_sessions_and_prefix_replacement() {
    let source = br#"[Sessions\Default%20Settings]
HostName=ignored
[Sessions\Work%2FWeb\My%20Site]
HostName="example.org"
PortNumber=2222
UserName=dev
LocalDirectory=C:\Projects\site
RemoteDirectory=/var/www
PublicKeyFile=C:\Projects\keys\id
Password=MustNotBeImported
[Sessions\Missing]
UserName=skipped
[Sessions\Other]
hostNAME=host
LocalDirectory=C:\Projects-old\site
FSProtocol=0
"#;
    let data = parse(source, "c:\\projects\\", "/home/dev/").unwrap();
    assert_eq!(data.sessions.len(), 2);
    let s = &data.sessions[0];
    assert_eq!(s.name, "My Site");
    assert_eq!(s.host, "example.org");
    assert_eq!(s.folder, "Work/Web");
    assert_eq!(s.protocol, "SFTP");
    assert_eq!(s.port, 2222);
    assert_eq!(s.remote, "/var/www");
    assert_eq!(Path::new(&s.local), Path::new("/home/dev/site"));
    assert_eq!(Path::new(&s.key), Path::new("/home/dev/keys/id"));
    assert_eq!(data.sessions[1].protocol, "SCP");
    assert_eq!(data.sessions[1].local, r"C:\Projects-old\site");
    let response = serde_json::to_string(&data).unwrap();
    assert!(!response.contains("MustNotBeImported"));
    assert!(!response.contains("password"));
}

#[test]
fn session_overrides_defaults_without_losing_inherited_tls() {
    let ini = br"[Sessions\%22site%22]
HostName=example.org
[Sessions\explicit]
HostName=second.example.org
Ftps=2
[DEFAULT]
FSProtocol=5
Ftps=1
";
    let data = parse(ini, "", "").unwrap();
    assert_eq!(data.sessions.len(), 2);
    assert_eq!(data.sessions[0].name, "\"site\"");
    assert_eq!(data.sessions[0].protocol, "FTPS");
    assert_eq!(data.sessions[0].port, 990);
    assert_eq!(data.sessions[1].tls_mode, "explicit");
    assert_eq!(data.sessions[1].port, 21);
}

#[test]
fn ftp_does_not_inherit_ssh_keys_or_downgrade_unknown_tls() {
    let mut ini = String::new();
    for (mode, port) in [
        ("0", "0"),
        ("1", ""),
        ("2", "2221"),
        ("3", "65536"),
        ("99", ""),
    ] {
        use std::fmt::Write;
        writeln!(ini, "[Sessions\\{mode}]\nHostName=server\nFSProtocol=5\nFtps={mode}\nPortNumber={port}\nPublicKeyFile=key").unwrap();
    }
    let data = parse(ini.as_bytes(), "", "").unwrap();
    assert_eq!(data.skipped_ftps, 1);
    let actual: Vec<_> = data
        .sessions
        .iter()
        .map(|s| (s.protocol, s.tls_mode, s.port, s.key.as_str()))
        .collect();
    assert_eq!(
        actual,
        [
            ("FTP", "explicit", 21, ""),
            ("FTPS", "implicit", 990, ""),
            ("FTPS", "explicit", 2221, ""),
            ("FTPS", "explicit", 21, ""),
        ]
    );
}

#[test]
fn cyrillic_utf8_utf16_and_cp1251() {
    let ini = "[Sessions\\Сайт]\r\nHostName=сайт.рф\r\nUserName=%D0%AF\r\n";
    let mut le = vec![0xff, 0xfe];
    le.extend(ini.encode_utf16().flat_map(u16::to_le_bytes));
    let mut be = vec![0xfe, 0xff];
    be.extend(ini.encode_utf16().flat_map(u16::to_be_bytes));
    for bytes in [
        le,
        be,
        format!("\u{feff}{ini}").into_bytes(),
        encoding_rs::WINDOWS_1251.encode(ini).0.into_owned(),
    ] {
        let data = parse(&bytes, "", "").unwrap();
        assert_eq!(data.sessions[0].name, "Сайт");
        assert_eq!(data.sessions[0].host, "сайт.рф");
        assert_eq!(data.sessions[0].user, "Я");
    }
}

#[test]
fn malformed_ini_or_incomplete_replacement() {
    assert!(parse(b"HostName=bad", "", "").is_err());
    assert!(parse(b"", "only", "").is_err());
    assert!(parse(b"", "", "only").is_err());
    assert!(parse(b"; comment", "", "").unwrap().sessions.is_empty());
}
