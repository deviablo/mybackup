//! File names that Linux allows but FAT, exFAT, NTFS or a network share does not.
//!
//! `Note 12:30?.txt` is stored there as `Note 12：30？.txt`: still readable for people, and turned back when restoring.

use std::borrow::Cow;

/// Put in front of a character that only looks like a replacement but was there before.
const QUOTE: char = '\u{201B}';
const PAIRS: [(char, char); 8] = [
    ('\\', '\u{FF3C}'), (':', '\u{FF1A}'), ('*', '\u{FF0A}'), ('?', '\u{FF1F}'),
    ('"', '\u{FF02}'), ('<', '\u{FF1C}'), ('>', '\u{FF1E}'), ('|', '\u{FF5C}'),
];
const DOT: char = '\u{FF0E}';
const SPACE: char = '\u{2420}';
const CONTROL: u32 = 0x2400;

/// True if a drive with the rules of Windows cannot store this name.
pub fn is_foreign(name: &str) -> bool {
    name.ends_with(['.', ' ']) || name.chars().any(|c| (c as u32) < 0x20 || PAIRS.iter().any(|p| p.0 == c))
}

fn replaced(c: char, last: bool) -> bool {
    c == QUOTE || PAIRS.iter().any(|p| p.1 == c) || (CONTROL..CONTROL + 0x20).contains(&(c as u32)) || last && (c == DOT || c == SPACE)
}

fn encode_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    let mut rest = name.chars().peekable();
    while let Some(c) = rest.next() {
        let last = rest.peek().is_none();
        if let Some(p) = PAIRS.iter().find(|p| p.0 == c) {
            out.push(p.1);
        } else if (c as u32) < 0x20 {
            out.push(char::from_u32(CONTROL + c as u32).unwrap());
        } else if last && c == '.' {
            out.push(DOT);
        } else if last && c == ' ' {
            out.push(SPACE);
        } else {
            if replaced(c, last) {
                out.push(QUOTE);
            }
            out.push(c);
        }
    }
    out
}

fn decode_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name.chars().peekable();
    while let Some(c) = rest.next() {
        if c == QUOTE {
            out.push(rest.next().unwrap_or(QUOTE));
        } else if let Some(p) = PAIRS.iter().find(|p| p.1 == c) {
            out.push(p.0);
        } else if (CONTROL..CONTROL + 0x20).contains(&(c as u32)) {
            out.push(char::from_u32(c as u32 - CONTROL).unwrap());
        } else if rest.peek().is_none() && c == DOT {
            out.push('.');
        } else if rest.peek().is_none() && c == SPACE {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// A relative path as it is written to the drive.
pub fn encode(rel: &str) -> Cow<'_, str> {
    if rel.split('/').any(|n| is_foreign(n) || n.chars().any(|c| replaced(c, true))) {
        Cow::Owned(rel.split('/').map(encode_name).collect::<Vec<_>>().join("/"))
    } else {
        Cow::Borrowed(rel)
    }
}

/// The original path of what was found on the drive.
pub fn decode(rel: &str) -> Cow<'_, str> {
    if rel.chars().any(|c| replaced(c, true)) {
        Cow::Owned(rel.split('/').map(decode_name).collect::<Vec<_>>().join("/"))
    } else {
        Cow::Borrowed(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_comes_back() {
        for n in [
            "a.txt", "Note 12:30?.txt", "sub: a/b*c", "end.", "end ", "C:\\x|\"<>", "already ： there", "\u{201B}", "\u{201B}：", "a．", "a．b", "..x", "line\ntwo",
            "\u{2420}", "x\u{2400}", "x\u{201B}.", ".hidden", "ä ö ü.txt", "\u{241F}",
        ] {
            let e = encode(n);
            assert!(e.split('/').all(|p| !is_foreign(p)), "{n} -> {e}");
            assert_eq!(decode(&e), n, "{e}");
        }
        assert_eq!(encode("Note 12:30.txt"), "Note 12：30.txt");
        assert!(matches!(encode("quite normal/a.txt"), Cow::Borrowed(_)));
    }
}
