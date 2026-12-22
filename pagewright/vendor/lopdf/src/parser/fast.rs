//! Pagewright: the same grammar as the parser next door, read by hand because that one takes about
//! twenty microseconds per object. None means "not sure", and leaves the decision to the original.
use super::{is_delimiter, is_direct_literal_string, is_regular, is_whitespace};
use crate::{Dictionary, Object, StringFormat};

pub fn space(s: &[u8], mut i: usize) -> Option<usize> {
    loop {
        match s.get(i) {
            Some(c) if is_whitespace(*c) => i += 1,
            Some(b'%') => {
                // A comment that never ends is not a comment.
                let e = s[i..].iter().position(|c| matches!(c, b'\r' | b'\n'))?;
                i += e;
            }
            _ => return Some(i),
        }
    }
}
fn digits(s: &[u8], i: usize) -> usize {
    i + s[i..].iter().take_while(|c| c.is_ascii_digit()).count()
}
fn text(s: &[u8]) -> Option<&str> {
    std::str::from_utf8(s).ok()
}
pub fn name(s: &[u8], mut i: usize) -> Option<(Vec<u8>, usize)> {
    if s.get(i) != Some(&b'/') {
        return None;
    }
    i += 1;
    let a = i;
    while i < s.len() && s[i] != b'#' && is_regular(s[i]) {
        i += 1;
    }
    let mut v = s[a..i].to_vec();
    while i < s.len() {
        if s[i] == b'#' {
            let h = s.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
            v.push(u8::from_str_radix(text(h)?, 16).ok()?);
            i += 3;
        } else if is_regular(s[i]) {
            v.push(s[i]);
            i += 1;
        } else {
            break;
        }
    }
    Some((v, i))
}
fn literal(s: &[u8], mut i: usize) -> Option<(Vec<u8>, usize)> {
    let (mut v, mut depth) = (vec![], 0);
    i += 1;
    loop {
        let a = i;
        while i < s.len() && is_direct_literal_string(s[i]) {
            i += 1;
        }
        v.extend_from_slice(&s[a..i]);
        match *s.get(i)? {
            b'(' => {
                depth += 1;
                if depth > 20 {
                    return None;
                }
                v.push(b'(');
                i += 1;
            }
            b')' if depth == 0 => return Some((v, i + 1)),
            b')' => {
                depth -= 1;
                v.push(b')');
                i += 1;
            }
            b'\\' => {
                let c = *s.get(i + 1)?;
                i += 2;
                match c {
                    b'0'..=b'7' => {
                        let mut n = (c - b'0') as u16;
                        for _ in 0..2 {
                            match s.get(i) {
                                Some(d @ b'0'..=b'7') => {
                                    n = n * 8 + (d - b'0') as u16;
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        v.push(n as u8);
                    }
                    b'\r' => {
                        if s.get(i) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    b'n' => v.push(b'\n'),
                    b'r' => v.push(b'\r'),
                    b't' => v.push(b'\t'),
                    b'b' => v.push(8),
                    b'f' => v.push(12),
                    c => v.push(c),
                }
            }
            c => {
                v.push(c);
                i += 1;
            }
        }
    }
}
fn hex(s: &[u8], mut i: usize) -> Option<(Vec<u8>, usize)> {
    let (mut v, mut half) = (vec![], false);
    i += 1;
    loop {
        let c = *s.get(i)?;
        i += 1;
        if c == b'>' {
            return Some((v, i));
        }
        if is_whitespace(c) {
            continue;
        }
        let d = (c as char).to_digit(16)? as u8;
        if half {
            *v.last_mut()? |= d;
        } else {
            v.push(d << 4);
        }
        half = !half;
    }
}
fn number(s: &[u8], i: usize) -> Option<(Object, usize)> {
    let sign = matches!(s[i], b'+' | b'-');
    let a = i + sign as usize;
    let e = digits(s, a);
    if s.get(e) == Some(&b'.') {
        let f = digits(s, e + 1);
        if e == a && f == e + 1 {
            return None;
        }
        return Some((Object::Real(text(&s[i..f])?.parse().ok()?), f));
    }
    if e == a {
        return None;
    }
    if !sign {
        // "12 0 R"
        let b = space(s, e)?;
        let c = digits(s, b);
        if c > b {
            let r = space(s, c)?;
            if s.get(r) == Some(&b'R') {
                return Some((Object::Reference((text(&s[a..e])?.parse().ok()?, text(&s[b..c])?.parse().ok()?)), r + 1));
            }
        }
    }
    Some((Object::Integer(text(&s[i..e])?.parse().ok()?), e))
}
pub fn dictionary(s: &[u8], i: usize, depth: usize) -> Option<(Dictionary, usize)> {
    if depth > 60 || !s.get(i..)?.starts_with(b"<<") {
        return None;
    }
    let mut i = space(s, i + 2)?;
    let mut d = Dictionary::new();
    while s.get(i) == Some(&b'/') {
        let (k, e) = name(s, i)?;
        let (v, e) = value(s, space(s, e)?, depth + 1)?;
        d.set(k, v);
        i = space(s, e)?;
    }
    s[i..].starts_with(b">>").then_some((d, i + 2))
}
pub fn value(s: &[u8], i: usize, depth: usize) -> Option<(Object, usize)> {
    debug_assert!(is_delimiter(b'('));
    match *s.get(i)? {
        b'/' => name(s, i).map(|(n, e)| (Object::Name(n), e)),
        b'0'..=b'9' | b'+' | b'-' | b'.' => number(s, i),
        b'(' => literal(s, i).map(|(v, e)| (Object::String(v, StringFormat::Literal), e)),
        b'<' if s.get(i + 1) == Some(&b'<') => dictionary(s, i, depth).map(|(d, e)| (Object::Dictionary(d), e)),
        b'<' => hex(s, i).map(|(v, e)| (Object::String(v, StringFormat::Hexadecimal), e)),
        b'[' if depth < 60 => {
            let mut i = space(s, i + 1)?;
            let mut v = vec![];
            while *s.get(i)? != b']' {
                let (x, e) = value(s, i, depth + 1)?;
                v.push(x);
                i = space(s, e)?;
            }
            Some((Object::Array(v), i + 1))
        }
        b'n' if s[i..].starts_with(b"null") => Some((Object::Null, i + 4)),
        b't' if s[i..].starts_with(b"true") => Some((Object::Boolean(true), i + 4)),
        b'f' if s[i..].starts_with(b"false") => Some((Object::Boolean(false), i + 5)),
        _ => None,
    }
}
