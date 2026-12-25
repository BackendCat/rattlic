//! How far the clocks on the wall are from UTC. restic keeps only times with such an offset, and counts days by it when it
//! removes old snapshots.

use crate::error::Error;
use crate::list::date;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const LOCAL: &str = "/etc/localtime";
/// Where Go looks for a zone by its name.
const FOLDERS: [&str; 4] = ["/usr/share/zoneinfo", "/usr/share/lib/zoneinfo", "/usr/lib/locale/TZ", "/etc/zoneinfo"];

const DAY: i64 = 86400;
const HOUR: i64 = 3600;

/// Offsets are in seconds, and are more than 0 east of Greenwich.
#[derive(Default)]
pub(crate) struct Zone {
    first: i64,
    /// From each of these moments on, the offset. They are in order.
    changes: Vec<(i64, i64)>,
    /// What holds after the last of them.
    later: Option<Rule>,
}

/// Such as `CET-1CEST,M3.5.0,M10.5.0/3`.
struct Rule {
    standard: i64,
    summer: Option<Summer>,
}

struct Summer {
    offset: i64,
    start: Turn,
    end: Turn,
}

/// When the clocks change in each year, by the time that they show before it.
struct Turn {
    day: Day,
    second: i64,
}

enum Day {
    /// From 1, and the 29th of February is never counted.
    WithoutLeapDay(i64),
    /// From 0.
    OfYear(i64),
    /// The fifth week is the last one. Sunday is 0.
    OfWeek { month: i64, week: i64, weekday: i64 },
}

impl Zone {
    /// The zone that Go takes: that of `TZ`, or of the machine if there is no such variable. If it can't be read, that is UTC.
    pub(crate) fn here() -> (Zone, Option<Error>) {
        let name = env::var_os("TZ").unwrap_or_else(|| LOCAL.into());
        let name = name.as_bytes().strip_prefix(b":").unwrap_or(name.as_bytes());
        if name.is_empty() || name == b"UTC" {
            return (Zone::default(), None);
        }
        let name = Path::new(OsStr::from_bytes(name));
        // Joined to a folder, a path from `/` stays what it is.
        let paths: Vec<PathBuf> = FOLDERS.iter().map(|folder| Path::new(folder).join(name)).collect();
        let text = paths.iter().map(fs::read).find(|read| !matches!(read, Err(error) if error.kind() == io::ErrorKind::NotFound));
        match text {
            // A machine without this file has UTC.
            None if name == Path::new(LOCAL) => (Zone::default(), None),
            Some(Ok(text)) if let Some(zone) = Zone::read(&text) => (zone, None),
            _ => (Zone::default(), Some(Error::NoZone(name.to_path_buf()))),
        }
    }

    /// Reads a file of the zone database, RFC 8536.
    fn read(text: &[u8]) -> Option<Zone> {
        let (header, rest) = Header::read(text)?;
        if header.version == 0 {
            return header.changes(rest, 4).map(|(zone, _)| zone);
        }
        // The same follows once more with longer numbers.
        let (header, rest) = Header::read(rest.get(header.length(4)..)?)?;
        let (mut zone, rest) = header.changes(rest, 8)?;
        let rule = rest.strip_prefix(b"\n")?.split(|byte| *byte == b'\n').next()?;
        if !rule.is_empty() {
            zone.later = Some(Rule::read(rule)?);
        }
        Some(zone)
    }

    pub(crate) fn offset(&self, second: i64) -> i64 {
        let next = self.changes.partition_point(|(start, _)| *start <= second);
        match &self.later {
            Some(rule) if next == self.changes.len() => rule.offset(second),
            _ if next == 0 => self.first,
            _ => self.changes[next - 1].1,
        }
    }
}

/// How many entries each table has.
struct Header {
    version: u8,
    in_utc: usize,
    in_standard_time: usize,
    leap_seconds: usize,
    changes: usize,
    kinds: usize,
    letters: usize,
}

impl Header {
    fn read(text: &[u8]) -> Option<(Header, &[u8])> {
        let (header, rest) = text.split_at_checked(44)?;
        if !header.starts_with(b"TZif") {
            return None;
        }
        let count = |i: usize| number(&header[20 + 4 * i..24 + 4 * i]) as u32 as usize;
        let header = Header {
            version: header[4],
            in_utc: count(0),
            in_standard_time: count(1),
            leap_seconds: count(2),
            changes: count(3),
            kinds: count(4),
            letters: count(5),
        };
        Some((header, rest))
    }

    /// Of all tables, if a moment takes so many bytes.
    fn length(&self, width: usize) -> usize {
        let Header { in_utc, in_standard_time, leap_seconds, changes, kinds, letters, .. } = self;
        changes * (width + 1) + kinds * 6 + letters + leap_seconds * (width + 4) + in_standard_time + in_utc
    }

    /// The zone without its rule, and what follows the tables.
    fn changes<'a>(&self, text: &'a [u8], width: usize) -> Option<(Zone, &'a [u8])> {
        let (tables, rest) = text.split_at_checked(self.length(width))?;
        let (moments, tables) = tables.split_at(self.changes * width);
        let (kinds, tables) = tables.split_at(self.changes);
        let offsets: Vec<i64> = tables[..self.kinds * 6].chunks_exact(6).map(|kind| number(&kind[..4])).collect();
        let changes: Option<Vec<(i64, i64)>> =
            moments.chunks_exact(width).zip(kinds).map(|(moment, kind)| Some((number(moment), *offsets.get(*kind as usize)?))).collect();
        Some((Zone { first: *offsets.first()?, changes: changes?, later: None }, rest))
    }
}

/// With its sign, the first byte being the highest.
fn number(bytes: &[u8]) -> i64 {
    let first = if bytes[0] < 0x80 { 0 } else { -1 };
    bytes.iter().fold(first, |number, byte| number << 8 | *byte as i64)
}

impl Rule {
    fn read(text: &[u8]) -> Option<Rule> {
        let mut text = Text(text);
        text.name()?;
        let standard = -text.duration()?;
        if text.0.is_empty() {
            return Some(Rule { standard, summer: None });
        }
        text.name()?;
        let offset = if text.0.starts_with(b",") { standard + HOUR } else { -text.duration()? };
        let (start, end) = (text.turn()?, text.turn()?);
        text.0.is_empty().then_some(Rule { standard, summer: Some(Summer { offset, start, end }) })
    }

    fn offset(&self, second: i64) -> i64 {
        let Some(summer) = &self.summer else { return self.standard };
        let (year, ..) = date((second + self.standard).div_euclid(DAY));
        let (start, end) = (summer.start.second_in(year) - self.standard, summer.end.second_in(year) - summer.offset);
        // In the south, the summer goes on over the end of the year.
        let is_summer = if start < end { start <= second && second < end } else { second < end || start <= second };
        if is_summer { summer.offset } else { self.standard }
    }
}

impl Turn {
    /// From the start of 1970, by the clocks on the wall.
    fn second_in(&self, year: i64) -> i64 {
        let day = match self.day {
            Day::WithoutLeapDay(day) => first_day(year, 1) + day - 1 + (day > 59 && days_in_february(year) == 29) as i64,
            Day::OfYear(day) => first_day(year, 1) + day,
            Day::OfWeek { month, week, weekday } => {
                let (first, next) = (first_day(year, month), if month == 12 { first_day(year + 1, 1) } else { first_day(year, month + 1) });
                // 1970 began on a Thursday.
                let day = first + (weekday - first - 4).rem_euclid(7) + 7 * (week - 1);
                if day < next { day } else { day - 7 }
            }
        };
        day * DAY + self.second
    }
}

/// How many days the month's first one is after the start of 1970.
fn first_day(year: i64, month: i64) -> i64 {
    let before = year - 1;
    let years = 365 * before + before.div_euclid(4) - before.div_euclid(100) + before.div_euclid(400) - 719162;
    let days = [31, days_in_february(year), 31, 30, 31, 30, 31, 31, 30, 31, 30];
    years + days[..month as usize - 1].iter().sum::<i64>()
}

fn days_in_february(year: i64) -> i64 {
    if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) { 29 } else { 28 }
}

/// What is left of a rule's text.
struct Text<'a>(&'a [u8]);

impl Text<'_> {
    fn skip(&mut self, byte: u8) -> Option<()> {
        self.0 = self.0.strip_prefix(&[byte])?;
        Some(())
    }

    /// Such as `CET` or `<+03>`.
    fn name(&mut self) -> Option<()> {
        if self.skip(b'<').is_some() {
            let end = self.0.iter().position(|byte| *byte == b'>')?;
            self.0 = &self.0[end + 1..];
            return Some(());
        }
        let count = self.0.iter().take_while(|byte| byte.is_ascii_alphabetic()).count();
        self.0 = &self.0[count..];
        (count >= 3).then_some(())
    }

    fn number(&mut self) -> Option<i64> {
        let count = self.0.iter().take(3).take_while(|byte| byte.is_ascii_digit()).count();
        let (digits, rest) = self.0.split_at(count);
        self.0 = rest;
        str::from_utf8(digits).ok()?.parse().ok()
    }

    /// Hours, and perhaps minutes and seconds, such as `-1`, `3` or `5:30`.
    fn duration(&mut self) -> Option<i64> {
        let is_negative = self.skip(b'-').is_some();
        if !is_negative {
            let _ = self.skip(b'+');
        }
        let mut seconds = self.number()? * HOUR;
        for unit in [60, 1] {
            if self.skip(b':').is_none() {
                break;
            }
            seconds += self.number()? * unit;
        }
        Some(if is_negative { -seconds } else { seconds })
    }

    /// Such as `,M3.5.0/3`. Without a time, it is at 2 o'clock.
    fn turn(&mut self) -> Option<Turn> {
        self.skip(b',')?;
        let day = if self.skip(b'M').is_some() {
            let month = self.number().filter(|month| (1..=12).contains(month))?;
            self.skip(b'.')?;
            let week = self.number()?;
            self.skip(b'.')?;
            Day::OfWeek { month, week, weekday: self.number()? }
        } else if self.skip(b'J').is_some() {
            Day::WithoutLeapDay(self.number()?)
        } else {
            Day::OfYear(self.number()?)
        };
        let second = if self.skip(b'/').is_some() { self.duration()? } else { 2 * HOUR };
        Some(Turn { day, second })
    }
}
