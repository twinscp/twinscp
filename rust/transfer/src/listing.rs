//! RFC 3659 facts and the older Unix and DOS LIST dialects.
use crate::files::{DIR, Entry, FILE, LINK, validate};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};

fn number(s: &str) -> Option<i64> {
    let time = NaiveDateTime::parse_from_str(s.get(..14)?, "%Y%m%d%H%M%S").ok()?;
    Some(time.and_utc().timestamp())
}

pub fn facts(line: &str, override_name: Option<&str>) -> Result<Option<Entry>> {
    let (fields, name) = line.split_once(' ').context("Неверная запись MLSD")?;
    let name = override_name.unwrap_or(name);
    if matches!(name, "." | "..") {
        return Ok(None);
    }
    let mut entry = Entry::new(name, LINK, 0, 0);
    entry.permissions_known = false;
    for field in fields.to_ascii_lowercase().split(';') {
        match field.split_once('=') {
            Some(("type", "pdir" | "cdir")) => return Ok(None),
            Some(("type", kind)) => {
                let mode = match kind {
                    "dir" => DIR,
                    "file" => FILE,
                    _ => LINK,
                };
                entry.mode = mode | (entry.mode & 0o7777);
            }
            Some(("size", size)) => entry.size = size.parse()?,
            Some(("modify", date)) => entry.modified = number(date).unwrap_or_default(),
            Some(("unix.mode", mode)) => {
                if let Ok(bits) = u32::from_str_radix(mode, 8) {
                    entry.mode |= bits & 0o7777;
                    entry.permissions_known = true;
                }
            }
            _ => (),
        }
    }
    validate(name, false)?;
    Ok(Some(entry))
}

fn unix_time(month: &str, day: &str, year: &str) -> Option<i64> {
    let now = Local::now();
    let mut t = if year.contains(':') {
        NaiveDateTime::parse_from_str(
            &format!("{} {month} {day} {year}", now.year()),
            "%Y %b %d %H:%M",
        )
        .ok()?
    } else {
        NaiveDate::parse_from_str(&format!("{year} {month} {day}"), "%Y %b %d")
            .ok()?
            .and_hms_opt(0, 0, 0)?
    };
    if year.contains(':') && (t - now.naive_local()).num_days() > 1 {
        t = t.with_year(now.year() - 1)?;
    }
    Some(Local.from_local_datetime(&t).earliest()?.timestamp())
}

fn token<'a>(line: &mut &'a str) -> Result<&'a str> {
    let (word, rest) = line
        .split_once(char::is_whitespace)
        .context("Неизвестный формат FTP LIST")?;
    *line = rest.trim_start();
    Ok(word)
}

pub fn list(mut line: &str) -> Result<Option<Entry>> {
    if line.trim().is_empty()
        || line
            .strip_prefix("total ")
            .is_some_and(|n| n.parse::<u64>().is_ok())
    {
        return Ok(None);
    }
    let first = token(&mut line)?;
    let entry = if first.as_bytes().get(2) == Some(&b'-')
        && first.starts_with(|c: char| c.is_ascii_digit())
    {
        let clock = token(&mut line)?;
        let size = token(&mut line)?;
        let time = NaiveDateTime::parse_from_str(
            &format!("{first} {clock}"),
            if first.len() == 10 {
                "%m-%d-%Y %I:%M%p"
            } else {
                "%m-%d-%y %I:%M%p"
            },
        )
        .ok()
        .and_then(|t| Local.from_local_datetime(&t).earliest())
        .map_or(0, |t| t.timestamp());
        let (mode, len) = if size.eq_ignore_ascii_case("<dir>") {
            (DIR, 0)
        } else {
            (FILE, size.parse()?)
        };
        let mut row = Entry::new(line, mode, len, time);
        row.permissions_known = false;
        row
    } else {
        let flags = first.as_bytes();
        ensure!(
            flags.len() >= 10 && b"-dl".contains(&flags[0]),
            "Неизвестный формат FTP LIST"
        );
        let mut mode = match flags[0] {
            b'd' => DIR,
            b'l' => LINK,
            _ => FILE,
        };
        if mode == LINK {
            line = line.split_once(" -> ").map_or(line, |(a, _)| a);
        }
        for (i, c) in flags[1..10].iter().enumerate() {
            if b"rwxts".contains(c) {
                mode |= 1 << (8 - i);
            }
        }
        if b"sS".contains(&flags[3]) {
            mode |= 0o4000;
        }
        if b"sS".contains(&flags[6]) {
            mode |= 0o2000;
        }
        if b"tT".contains(&flags[9]) {
            mode |= 0o1000;
        }
        for _ in 0..3 {
            token(&mut line)?;
        }
        let size = token(&mut line)?.parse()?;
        let modified =
            unix_time(token(&mut line)?, token(&mut line)?, token(&mut line)?).unwrap_or_default();
        Entry::new(line, mode, size, modified)
    };
    if matches!(entry.name.as_str(), "." | "..") {
        return Ok(None);
    }
    validate(&entry.name, false)?;
    Ok(Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_modern_lists() {
        let row = list("-rwsr-Sr-t 1 dev staff 312 Feb 10 2025 a b")
            .unwrap()
            .unwrap();
        assert_eq!((row.mode, row.name.as_str()), (FILE | 0o7745, "a b"));
        let row = list("03-04-2026  01:45PM  <DIR>  Два слова")
            .unwrap()
            .unwrap();
        assert!(row.kind() == DIR && row.modified > 0 && !row.permissions_known);
        let row = facts(
            "type=file;size=0;modify=20250302112233;UNIX.mode=0640; empty",
            None,
        )
        .unwrap()
        .unwrap();
        assert!(row.mode == FILE | 0o640 && row.modified > 0 && row.permissions_known);
        assert!(facts("type=cdir; .", None).unwrap().is_none());
        assert!(facts("type=file; ../a", None).is_err());
    }
}
