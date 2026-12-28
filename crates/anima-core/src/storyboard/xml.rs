//! A small reader for XML: elements and their attributes. Text between them is
//! left out, as a storyboard has none.

use std::borrow::Cow;

/// Elements inside of each other, at most.
const MAX_DEPTH: usize = 200;

pub(super) struct Doc<'a> {
    nodes: Vec<Node<'a>>,
    attrs: Vec<(&'a str, &'a str)>,
}

struct Node<'a> {
    name: &'a str,
    /// Into `attrs`.
    attrs: (usize, usize),
    first: Option<usize>,
    next: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Elem<'d> {
    doc: &'d Doc<'d>,
    at: usize,
}

impl<'a> Doc<'a> {
    /// None if it is no XML.
    pub(super) fn read(text: &'a str) -> Option<Doc<'a>> {
        let mut doc = Doc { nodes: Vec::new(), attrs: Vec::new() };
        // Every open element with its last child.
        let mut open: Vec<(usize, Option<usize>)> = Vec::new();
        let mut rest = text;
        loop {
            rest = &rest[rest.find('<')? + 1..];
            if rest.starts_with(['?', '!']) {
                let end = [("!--", "-->"), ("![CDATA[", "]]>")].iter().find(|(s, _)| rest.starts_with(s));
                let end = end.map_or(">", |(_, end)| *end);
                rest = &rest[rest.find(end)? + end.len()..];
                continue;
            }
            if let Some(closed) = rest.strip_prefix('/') {
                let (name, after) = closed.split_once('>')?;
                let (node, _) = open.pop()?;
                if doc.nodes[node].name != name.trim_end() {
                    return None;
                }
                if open.is_empty() {
                    return Some(doc);
                }
                rest = after;
                continue;
            }
            let end = rest.find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
            let (name, mut inside) = rest.split_at(end);
            let start = doc.attrs.len();
            let leaf = loop {
                inside = inside.trim_start();
                if let Some(after) = inside.strip_prefix('>') {
                    rest = after;
                    break false;
                }
                if let Some(after) = inside.strip_prefix("/>") {
                    rest = after;
                    break true;
                }
                let (key, after) = inside.split_once('=')?;
                let after = after.trim_start();
                let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                let (value, after) = after[1..].split_once(quote)?;
                doc.attrs.push((key.trim_end(), value));
                inside = after;
            };
            let new = doc.nodes.len();
            doc.nodes.push(Node { name, attrs: (start, doc.attrs.len()), first: None, next: None });
            if let Some((parent, last)) = open.last_mut() {
                match last {
                    Some(last) => doc.nodes[*last].next = Some(new),
                    None => doc.nodes[*parent].first = Some(new),
                }
                *last = Some(new);
            }
            if !leaf {
                if open.len() >= MAX_DEPTH {
                    return None;
                }
                open.push((new, None));
            } else if open.is_empty() {
                return Some(doc);
            }
        }
    }

    pub(super) fn root(&'a self) -> Elem<'a> {
        Elem { doc: self, at: 0 }
    }
}

impl<'d> Elem<'d> {
    fn node(&self) -> &'d Node<'d> {
        &self.doc.nodes[self.at]
    }

    pub(super) fn name(&self) -> &'d str {
        self.node().name
    }

    /// An attribute as it is written, without a look at what it stands for.
    pub(super) fn raw(&self, key: &str) -> Option<&'d str> {
        let (from, to) = self.node().attrs;
        self.doc.attrs[from..to].iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    pub(super) fn attr(&self, key: &str) -> Option<Cow<'d, str>> {
        self.raw(key).map(unescape)
    }

    pub(super) fn attrs(&self) -> impl Iterator<Item = (&'d str, &'d str)> {
        let (from, to) = self.node().attrs;
        self.doc.attrs[from..to].iter().copied()
    }

    pub(super) fn number(&self, key: &str) -> Option<f64> {
        self.raw(key)?.trim().parse().ok().filter(|v: &f64| v.is_finite())
    }

    pub(super) fn children(&self) -> impl Iterator<Item = Elem<'d>> {
        let doc = self.doc;
        std::iter::successors(self.node().first, move |at| doc.nodes[*at].next).map(move |at| Elem { doc, at })
    }

    /// The first element down a path like `options/framerate`.
    pub(super) fn find(&self, path: &str) -> Option<Elem<'d>> {
        path.split('/').try_fold(*self, |at, name| at.children().find(|c| c.name() == name))
    }

    /// The children of the first element down a path; none if it is not there.
    pub(super) fn all(&self, path: &str) -> impl Iterator<Item = Elem<'d>> {
        self.find(path).into_iter().flat_map(|e| e.children())
    }
}

/// Puts the characters in that stand for others.
pub(super) fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = rest.find(';').map(|end| &rest[1..end]);
        let char = code.and_then(|code| match code {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let n = code.strip_prefix('#')?;
                let n = match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(n)
            }
        });
        match (char, code) {
            (Some(c), Some(code)) => {
                out.push(c);
                rest = &rest[code.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.into()
}
