//! Chat previews use the same glyphs and zoom as the rest of the map.
use crate::text::{Line, Words, MONO};
use std::sync::Arc;

pub struct Excerpt {
    pub source: Arc<str>,
    pub width: f32,
    pub size: f32,
    pub rows: Vec<Row>,
}

pub struct Row {
    pub number: Option<Line>,
    pub spans: Vec<(Line, Tone)>,
}

#[derive(Clone, Copy)]
pub enum Tone { Body, Code, Keyword, Comment, Number }

pub fn kind(name: &str) -> &str {
    match name.rsplit_once('.').map(|p| p.1) {
        Some(s) if ["md", "markdown", "txt", "html", "htm", "pdf", "docx"].iter().any(|v| s.eq_ignore_ascii_case(v)) => "Report",
        Some(s) if !s.is_empty() => s,
        _ => "Report",
    }
}

pub(crate) fn body(text: &str) -> &str {
    let text = text.trim_start();
    if let Some((first, rest)) = text.split_once('\n') {
        let first = first.trim_end();
        if !rest.trim().is_empty() && (first.starts_with('#') ||
            first.chars().count() <= 52 && !first.ends_with(['.', '!', '?', ':', ',', ';'])) {
            return rest.trim_start()
        }
    }
    text
}

pub(crate) fn tokens<'a>(mut s: &'a str, mut emit: impl FnMut(&'a str, Tone)) {
    while !s.is_empty() {
        if s.starts_with("//") || s.starts_with('#') {
            emit(s, Tone::Comment);
            break
        }
        let ident = |c: char| c.is_alphanumeric() || c == '_';
        let token = s.starts_with(ident);
        let len = s.char_indices().skip(1).find(|&(i, c)| ident(c) != token || s[i..].starts_with("//"))
            .map_or(s.len(), |(i, _)| i);
        let part = &s[..len];
        let tone = match part {
            "export" | "function" | "fn" | "let" | "const" | "var" | "if" | "else" | "return" |
            "for" | "while" | "import" | "from" | "async" | "await" | "def" | "class" | "pub" => Tone::Keyword,
            _ if part.starts_with(|c: char| c.is_ascii_digit()) => Tone::Number,
            _ => Tone::Code,
        };
        emit(part, tone);
        s = &s[len..];
    }
}

fn syntax(words: &mut Words, s: &str) -> Vec<(Line, Tone)> {
    let mut spans = Vec::new();
    tokens(s, |part,tone| spans.push((words.line(part, MONO),tone)));
    spans
}

pub fn prepare(words: &mut Words, source: Arc<str>, width: f32, code: bool) -> Excerpt {
    let (size, limit, pad) = if code { (14., 6, 42.) } else { (15., 5, 28.) };
    let weight = if code { MONO } else { 0 };
    let room = (width - pad) / size;
    let mut rows = Vec::new();
    let text = if code { source.as_ref() } else { body(&source) };
    let mut lines = text.lines().enumerate().filter(|(_, s)| !s.trim().is_empty()).peekable();
    while let Some((n, line)) = lines.next() {
        let text = if code { line.replace('\t', "    ") } else {
            line.trim().trim_start_matches('#').trim_start().replace("**", "").replace('`', "")
        };
        let mut rest = text.as_str();
        let mut number = code.then(|| words.line(&(n + 1).to_string(), MONO));
        while !rest.is_empty() {
            let (part, tail) = words.preview_row(rest, room, weight);
            let last = rows.len() + 1 == limit;
            let omitted = last && (!tail.is_empty() || lines.peek().is_some());
            let short;
            let part = if omitted {
                let (end, _) = words.preview_row(rest, room - words.dots[weight].width, weight);
                short = if code { format!("{end}…") } else { format!("{}…", end.trim_end_matches('.')) };
                short.as_str()
            } else { part };
            let spans = if code { syntax(words, part) } else { vec![(words.line(part, 0), Tone::Body)] };
            rows.push(Row { number: number.take(), spans });
            rest = tail;
            if last { break }
        }
        if rows.len() == limit { break }
    }
    Excerpt { source, width, size, rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_and_wrapped_numbered_code() {
        let mut words = Words::new(Arc::new(|| {}));
        assert_eq!(body("Checking delivery\nThe inbox opens here."), "The inbox opens here.");
        assert_eq!(body("One sentence.\nAnother."), "One sentence.\nAnother.");
        assert_eq!(words.line("iiii", MONO).width, words.line("WWWW", MONO).width);
        for width in [212., 235., 334.] {
            let code = prepare(&mut words, "export function unread(threads) {\n    return threads.filter(t => t.unread)\n}".into(), width, true);
            assert!(code.rows.iter().flat_map(|r| &r.spans).all(|(line,_)| line.weight as usize == MONO));
            assert_eq!(code.rows.iter().filter(|r| r.number.is_some()).count(), 3);
            assert!(code.rows.iter().all(|r| r.spans.iter().map(|(l, _)| l.width).sum::<f32>() * code.size <= width - 37.));
            assert!(code.rows.iter().flat_map(|r| &r.spans).any(|(_, tone)| matches!(tone, Tone::Keyword)));
        }
    }
}
