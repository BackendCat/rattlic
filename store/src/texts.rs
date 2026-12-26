//! The texts of the files that this program adds to a repository: restic's JSON, with its names in its order. So a folder that did
//! not change has the same listing from both programs.

use crate::error::Error;
use crate::life::Life;
use crate::list::in_words_exactly;
use crate::lock::Sharing;
use crate::printable::is_printed;
use crate::zone::Zone;
use encoding::{to_base64, to_hex};
use json::{Member, Value};
use repository::{Blob, Id, Keys, Kind, Pack, Time};

/// What each snapshot says of its maker. The test `versions` compares it with what `--version` prints.
const PROGRAM_VERSION: &str = "rattlic 0.5.1";

/// Go's bits for what Linux says with others.
const GO_KINDS: [(u32, u32); 7] = [
    (S_IFDIR, 1 << 31),
    (S_IFLNK, 1 << 27),
    (S_IFBLK, 1 << 26),
    (S_IFCHR, 1 << 26 | 1 << 21),
    (S_IFIFO, 1 << 25),
    (S_IFSOCK, 1 << 24),
    (S_IFREG, 0),
];
const GO_SPECIAL_BITS: [(u32, u32); 3] = [(0o4000, 1 << 23), (0o2000, 1 << 22), (0o1000, 1 << 20)];

pub(crate) const S_IFMT: u32 = 0o170000;
pub(crate) const S_IFSOCK: u32 = 0o140000;
pub(crate) const S_IFLNK: u32 = 0o120000;
pub(crate) const S_IFREG: u32 = 0o100000;
pub(crate) const S_IFBLK: u32 = 0o060000;
pub(crate) const S_IFDIR: u32 = 0o040000;
pub(crate) const S_IFCHR: u32 = 0o020000;
pub(crate) const S_IFIFO: u32 = 0o010000;

/// The first and the last second of the years 0 to 9999, which are those that Go can write.
pub(crate) const FIRST_SECOND: i64 = -62_167_219_200;
pub(crate) const LAST_SECOND: i64 = 253_402_300_799;

/// An entry of a folder as it goes into the folder's listing.
pub(crate) struct NewNode {
    pub(crate) name: Vec<u8>,
    pub(crate) content: NewContent,
    /// As `stat` gives it.
    pub(crate) mode: u32,
    pub(crate) modified: Time,
    pub(crate) changed: Time,
    pub(crate) user: (u32, Vec<u8>),
    pub(crate) group: (u32, Vec<u8>),
    pub(crate) inode: u64,
    pub(crate) file_system: u64,
    pub(crate) links: u64,
    pub(crate) attributes: Vec<(String, Vec<u8>)>,
}

pub(crate) enum NewContent {
    /// Its pieces, and how many bytes they have together.
    File(Vec<Id>, u64),
    Folder(Id),
    Link(Vec<u8>),
    /// The number of the device.
    Device(u64),
    Pipe,
}

/// Who makes a snapshot or a lock, and where.
pub(crate) struct Maker {
    pub(crate) hostname: Vec<u8>,
    pub(crate) username: Vec<u8>,
    pub(crate) user: u32,
    pub(crate) group: u32,
    pub(crate) process: u32,
    /// Not known if `/proc` is missing.
    pub(crate) life: Option<Life>,
    pub(crate) zone: Zone,
    pub(crate) zone_fault: Option<Error>,
}

/// How scrypt makes keys of a password.
pub(crate) struct Stretching {
    pub(crate) n: u64,
    pub(crate) r: u64,
    pub(crate) p: u64,
    pub(crate) salt: [u8; 64],
}

pub(crate) fn tree(nodes: &[NewNode], zone: &Zone) -> Vec<u8> {
    let mut text = written(object([("nodes", Value::Array(nodes.iter().map(|it| node(it, zone)).collect()))]));
    text.push(b'\n');
    text
}

fn node(node: &NewNode, zone: &Zone) -> Value {
    let kind = match (&node.content, node.mode & S_IFMT) {
        (NewContent::File(..), _) => "file",
        (NewContent::Folder(_), _) => "dir",
        (NewContent::Link(_), _) => "symlink",
        (NewContent::Pipe, _) => "fifo",
        (NewContent::Device(_), S_IFCHR) => "chardev",
        (NewContent::Device(_), _) => "dev",
    };
    let links = if matches!(node.content, NewContent::Folder(_) | NewContent::Pipe) { 0 } else { node.links };
    let mut members = vec![("name", text(&escaped(&node.name))), ("type", text(kind.as_bytes()))];
    members.extend(unless_zero("mode", go_mode(node.mode) as u64));
    members.extend([
        ("mtime", time(&node.modified, zone)),
        ("atime", time(&node.modified, zone)),
        ("ctime", time(&node.changed, zone)),
        ("uid", number(node.user.0 as u64)),
        ("gid", number(node.group.0 as u64)),
    ]);
    members.extend(unless_empty("user", &node.user.1));
    members.extend(unless_empty("group", &node.group.1));
    members.extend(unless_zero("inode", node.inode));
    members.extend(unless_zero("device_id", node.file_system));
    if let NewContent::File(_, size) = node.content {
        members.extend(unless_zero("size", size));
    }
    members.extend(unless_zero("links", links));
    if let NewContent::Link(leads_to) = &node.content {
        members.extend(unless_empty("linktarget", leads_to));
        if str::from_utf8(leads_to).is_err() {
            members.push(("linktarget_raw", base64(leads_to)));
        }
    }
    if !node.attributes.is_empty() {
        let attributes = node.attributes.iter().map(|(name, value)| object([("name", text(name.as_bytes())), ("value", base64(value))]));
        members.push(("extended_attributes", Value::Array(attributes.collect())));
    }
    if let NewContent::Device(device) = node.content {
        members.extend(unless_zero("device", device));
    }
    members.push(match &node.content {
        NewContent::File(pieces, _) => ("content", Value::Array(pieces.iter().map(id).collect())),
        _ => ("content", Value::Null),
    });
    if let NewContent::Folder(tree) = &node.content {
        members.push(("subtree", id(tree)));
    }
    object(members)
}

fn go_mode(mode: u32) -> u32 {
    let kind = GO_KINDS.iter().find(|(kind, _)| mode & S_IFMT == *kind).map_or(0, |(_, bit)| *bit);
    let special = GO_SPECIAL_BITS.iter().filter(|(bit, _)| mode & bit != 0).map(|(_, bit)| bit).sum::<u32>();
    mode & 0o777 | kind | special
}

/// The control characters that Go writes as a letter.
const LETTERS: [(u8, u8); 7] = [(7, b'a'), (8, b'b'), (9, b't'), (10, b'n'), (11, b'v'), (12, b'f'), (13, b'r')];

/// A name as Go's `strconv.Quote` writes it, without the quotes. Every reader takes a character for the same as its escape, but
/// `restic rewrite` refuses a listing that it would write in another way.
fn escaped(name: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::new();
    let mut push_bytes = |escaped: &mut Vec<u8>, bytes: &[u8]| {
        for byte in bytes {
            escaped.extend_from_slice(format!("\\x{byte:02x}").as_bytes());
        }
    };
    for chunk in name.utf8_chunks() {
        for character in chunk.valid().chars() {
            match (character, LETTERS.iter().find(|(control, _)| character == *control as char)) {
                (_, Some((_, letter))) => escaped.extend_from_slice(&[b'\\', *letter]),
                ('"' | '\\', _) => escaped.extend_from_slice(&[b'\\', character as u8]),
                ('\0'..' ' | '\x7f', _) => push_bytes(&mut escaped, &[character as u8]),
                (' '..'\x7f', _) => escaped.push(character as u8),
                _ if is_printed(character) => escaped.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes()),
                ('\0'..='\u{ffff}', _) => escaped.extend_from_slice(format!("\\u{:04x}", character as u32).as_bytes()),
                _ => escaped.extend_from_slice(format!("\\U{:08x}", character as u32).as_bytes()),
            }
        }
        push_bytes(&mut escaped, chunk.invalid());
    }
    escaped
}

pub(crate) fn snapshot(moment: &Time, top: &Id, paths: &[Vec<u8>], maker: &Maker, parent: Option<&str>, incomplete: bool) -> Vec<u8> {
    let mut members = vec![
        ("time", time(moment, &maker.zone)),
        ("tree", id(top)),
        ("paths", Value::Array(paths.iter().map(|path| text(path)).collect())),
    ];
    members.extend(unless_empty("hostname", &maker.hostname));
    members.extend(unless_empty("username", &maker.username));
    members.extend(unless_zero("uid", maker.user as u64));
    members.extend(unless_zero("gid", maker.group as u64));
    if let Some(parent) = parent {
        members.push(("parent", text(parent.as_bytes())));
    }
    if incomplete {
        members.push(("tags", Value::Array(vec![text(repository::INCOMPLETE.as_bytes())])));
    }
    members.push(("program_version", text(PROGRAM_VERSION.as_bytes())));
    written(object(members))
}

/// restic passes over the member that says which life its process has.
pub(crate) fn lock(moment: &Time, sharing: Sharing, maker: &Maker) -> Vec<u8> {
    let mut members = vec![
        ("time", time(moment, &maker.zone)),
        ("exclusive", Value::Bool(sharing == Sharing::Alone)),
        ("hostname", text(&maker.hostname)),
        ("username", text(&maker.username)),
        ("pid", number(maker.process as u64)),
    ];
    members.extend(unless_zero("uid", maker.user as u64));
    members.extend(unless_zero("gid", maker.group as u64));
    if let Some(life) = &maker.life {
        let machine = life.machine.as_ref().map(|machine| ("machine", text(machine.as_bytes())));
        let known = [("boot", text(life.boot.as_bytes())), ("namespace", number(life.namespace)), ("start", number(life.start))];
        let life = known.into_iter().chain(machine);
        members.push(("rattlic", object(life)));
    }
    written(object(members))
}

pub(crate) fn index(packs: &[Pack]) -> Vec<u8> {
    let blob = |blob: &Blob| {
        let kind: &[u8] = if blob.kind == Kind::Data { b"data" } else { b"tree" };
        let mut members = vec![
            ("id", id(&blob.id)),
            ("type", text(kind)),
            ("offset", number(blob.offset)),
            ("length", number(blob.length as u64)),
        ];
        members.extend(blob.plain_length.map(|length| ("uncompressed_length", number(length as u64))));
        object(members)
    };
    let pack = |pack: &Pack| object([("id", id(&pack.id)), ("blobs", Value::Array(pack.blobs.iter().map(blob).collect()))]);
    written(object([("packs", Value::Array(packs.iter().map(pack).collect()))]))
}

pub(crate) fn config(repository: &Id, polynomial: u64) -> Vec<u8> {
    let polynomial = format!("{polynomial:x}");
    written(object([("version", number(2)), ("id", id(repository)), ("chunker_polynomial", text(polynomial.as_bytes()))]))
}

/// What a key file seals.
pub(crate) fn keys(keys: &Keys) -> Vec<u8> {
    let signing = object([("k", base64(&keys.nonce)), ("r", base64(&keys.r))]);
    written(object([("mac", signing), ("encrypt", base64(&keys.encryption))]))
}

pub(crate) fn key_file(moment: &Time, maker: &Maker, stretching: &Stretching, sealed: &[u8]) -> Vec<u8> {
    written(object([
        ("created", time(moment, &maker.zone)),
        ("username", text(&maker.username)),
        ("hostname", text(&maker.hostname)),
        ("kdf", text(b"scrypt")),
        ("N", number(stretching.n)),
        ("r", number(stretching.r)),
        ("p", number(stretching.p)),
        ("salt", base64(&stretching.salt)),
        ("data", base64(sealed)),
    ]))
}

fn written(value: Value) -> Vec<u8> {
    json::write(&value).expect("each number was made of an integer")
}

fn object<'a>(members: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    Value::Object(members.into_iter().map(|(name, value)| Member { name: name.as_bytes().to_vec(), value }).collect())
}

/// Bytes that are not UTF-8 are replaced, as Go does it too.
fn text(bytes: &[u8]) -> Value {
    Value::Text(String::from_utf8_lossy(bytes).into_owned().into_bytes())
}

fn number(number: u64) -> Value {
    Value::Number(number.to_string().into_bytes())
}

fn id(id: &Id) -> Value {
    Value::Text(to_hex(id))
}

fn base64(bytes: &[u8]) -> Value {
    Value::Text(to_base64(bytes))
}

/// With the offset that the zone had then. Go cuts off the seconds that an offset had in old times, so that it stands for another
/// moment. Here the clock is moved instead.
fn time(time: &Time, zone: &Zone) -> Value {
    let minutes = zone.offset(time.seconds) / 60;
    let there = Time { seconds: time.seconds + minutes * 60, ..*time };
    let is_writable = (FIRST_SECOND..=LAST_SECOND).contains(&there.seconds);
    if minutes == 0 || !is_writable {
        return Value::Text(in_words_exactly(time).into_bytes());
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let words = in_words_exactly(&there);
    let ahead = minutes.abs();
    Value::Text(format!("{}{sign}{:02}:{:02}", words.trim_end_matches('Z'), ahead / 60, ahead % 60).into_bytes())
}

fn unless_zero(name: &str, value: u64) -> Option<(&str, Value)> {
    (value != 0).then(|| (name, number(value)))
}

fn unless_empty<'a>(name: &'a str, value: &[u8]) -> Option<(&'a str, Value)> {
    (!value.is_empty()).then(|| (name, text(value)))
}
