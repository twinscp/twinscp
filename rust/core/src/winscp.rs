//! Import only the public fields understood by `TwinSCP`. Credentials never
//! enter the session DTO or the response passed to the desktop client.
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1251};
use percent_encoding::percent_decode_str;
use serde::Serialize;

#[derive(Default, Serialize)]
pub struct Import {
    pub sessions: Vec<Profile>,
    pub skipped_ftps: usize,
}

#[derive(Serialize)]
pub struct Profile {
    pub name: String,
    pub folder: String,
    pub host: String,
    pub user: String,
    pub protocol: &'static str,
    pub tls_mode: &'static str,
    pub port: u16,
    pub local: String,
    pub remote: String,
    pub key: String,
}

fn decode(data: &[u8]) -> std::borrow::Cow<'_, str> {
    if data.starts_with(b"\xff\xfe") {
        UTF_16LE.decode(data).0
    } else if data.starts_with(b"\xfe\xff") {
        UTF_16BE.decode(data).0
    } else if let Ok(text) = std::str::from_utf8(data) {
        text.trim_start_matches('\u{feff}').into()
    } else {
        WINDOWS_1251.decode(data).0
    }
}

fn unquote(value: &str) -> String {
    percent_decode_str(value)
        .decode_utf8_lossy()
        .trim_start_matches('\u{feff}')
        .to_owned()
}

fn translate(path: &str, source: &str, target: &str) -> String {
    if source.is_empty() || path.is_empty() {
        return path.to_owned();
    }
    let source = source.replace('\\', "/");
    let clean = path.replace('\\', "/");
    let mut parts = clean.split('/');
    for expected in source.trim_end_matches('/').split('/') {
        if parts
            .next()
            .is_none_or(|part| part.to_lowercase() != expected.to_lowercase())
        {
            return path.to_owned();
        }
    }

    let suffix = parts.collect::<Vec<_>>().join("/");
    let joined = Path::new(target).join(suffix.trim_start_matches('/'));
    let mut result = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir if result.file_name().is_some() => {
                result.pop();
            }
            Component::ParentDir if result.has_root() => {}
            Component::CurDir => {}
            _ => result.push(component),
        }
    }
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result.to_string_lossy().into_owned()
}

type Fields = HashMap<String, String>;

#[derive(Default)]
struct Ini<'a> {
    defaults: Fields,
    sessions: Vec<(&'a str, Fields)>,
}

enum Section {
    Defaults,
    Session(usize),
    Other,
}

// WinSCP uses '=' only. Colons, semicolons and '#' can be part of a path.
// Repeated section headers update the same record in first-seen order.
fn sections(text: &str) -> Result<Ini<'_>, &'static str> {
    let mut ini = Ini::default();
    let mut indices = HashMap::new();
    let mut section = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some((header, _)) = line.strip_prefix('[').and_then(|s| s.rsplit_once(']')) {
            section = Some(match header.split_once('\\') {
                None if header == "DEFAULT" => Section::Defaults,
                Some((group, name)) if group.eq_ignore_ascii_case("Sessions") => {
                    let index = *indices.entry(name).or_insert_with(|| {
                        ini.sessions.push((name, Fields::new()));
                        ini.sessions.len() - 1
                    });
                    Section::Session(index)
                }
                _ => Section::Other,
            });
        } else {
            let fields = match section {
                None => return Err("Не удалось прочитать разделы WinSCP.ini."),
                Some(Section::Defaults) => &mut ini.defaults,
                Some(Section::Session(index)) => &mut ini.sessions[index].1,
                Some(Section::Other) => continue,
            };
            let (field, value) = line.split_once('=').unwrap_or((line, ""));
            let key = field.trim().to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "hostname"
                    | "username"
                    | "portnumber"
                    | "fsprotocol"
                    | "ftps"
                    | "localdirectory"
                    | "remotedirectory"
                    | "publickeyfile"
            ) {
                fields.insert(key, unquote(value.trim()));
            }
        }
    }
    Ok(ini)
}

/// Parse a `WinSCP` export, with an optional directory prefix substitution.
///
/// # Errors
/// Returns a user-facing error for an incomplete rule or missing INI header.
pub fn parse(data: &[u8], source: &str, target: &str) -> Result<Import, &'static str> {
    if source.is_empty() != target.is_empty() {
        return Err("Для замены заполните оба поля.");
    }
    let text = decode(data);
    let mut import = Import::default();
    let ini = sections(&text)?;
    for (header, fields) in ini.sessions {
        let get = |field: &str| {
            fields
                .get(field)
                .or_else(|| ini.defaults.get(field))
                .map_or("", |v| v.trim_matches('"'))
        };
        let full = unquote(header).replace('\\', "/");
        let full = full.trim_matches('/');
        if full.is_empty()
            || full.eq_ignore_ascii_case("Default Settings")
            || get("hostname").is_empty()
        {
            continue;
        }
        let (protocol, tls_mode, default_port) = match get("fsprotocol") {
            "0" => ("SCP", "explicit", 22),
            "5" => match get("ftps") {
                "" | "0" => ("FTP", "explicit", 21),
                "1" => ("FTPS", "implicit", 990),
                "2" | "3" => ("FTPS", "explicit", 21),
                _ => {
                    import.skipped_ftps += 1;
                    continue;
                }
            },
            _ => ("SFTP", "explicit", 22),
        };
        let (folder, name) = full.rsplit_once('/').unwrap_or(("", full));
        let port = get("portnumber");
        let port = port
            .bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| port.parse::<u16>().ok())
            .flatten()
            .filter(|&p| p != 0)
            .unwrap_or(default_port);
        import.sessions.push(Profile {
            name: name.to_owned(),
            folder: folder.to_owned(),
            host: get("hostname").to_owned(),
            user: get("username").to_owned(),
            protocol,
            tls_mode,
            port,
            remote: get("remotedirectory").to_owned(),
            local: translate(get("localdirectory"), source, target),
            key: if matches!(protocol, "SFTP" | "SCP") {
                translate(get("publickeyfile"), source, target)
            } else {
                String::new()
            },
        });
    }
    Ok(import)
}
