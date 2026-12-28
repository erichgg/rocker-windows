//! Sums and conversions, worked out here with nothing sent anywhere. No currency, because rates need the internet.

/// What it comes to, and what was asked, both ready to show.
#[derive(Debug, PartialEq)]
pub struct Sum {
    pub answer: String,
    pub asked: String,
    pub unit: bool,
}

/// A unit's kind, and how many of the kind's first unit it is. Temperatures are worked out apart.
const UNITS: &[(&str, char, f64)] = &[
    ("mm", 'l', 0.001), ("cm", 'l', 0.01), ("m", 'l', 1.0), ("km", 'l', 1000.0),
    ("in", 'l', 0.0254), ("inch", 'l', 0.0254), ("inches", 'l', 0.0254), ("ft", 'l', 0.3048), ("feet", 'l', 0.3048), ("foot", 'l', 0.3048),
    ("yd", 'l', 0.9144), ("mi", 'l', 1609.344), ("mile", 'l', 1609.344), ("miles", 'l', 1609.344),
    ("mg", 'w', 1e-6), ("g", 'w', 0.001), ("kg", 'w', 1.0), ("oz", 'w', 0.028349523125), ("lb", 'w', 0.45359237), ("lbs", 'w', 0.45359237),
    ("kb", 'b', 1.0 / 1024.0), ("mb", 'b', 1.0), ("gb", 'b', 1024.0), ("tb", 'b', 1048576.0),
    ("ml", 'v', 0.001), ("l", 'v', 1.0), ("cup", 'v', 0.2365882365), ("cups", 'v', 0.2365882365), ("gal", 'v', 3.785411784),
    ("mph", 's', 0.44704), ("kph", 's', 1.0 / 3.6), ("km/h", 's', 1.0 / 3.6),
    ("sec", 't', 1.0), ("min", 't', 60.0), ("hour", 't', 3600.0), ("hours", 't', 3600.0), ("h", 't', 3600.0), ("day", 't', 86400.0), ("days", 't', 86400.0),
    ("c", 'c', 0.0), ("f", 'c', 1.0),
];

fn unit(name: &str) -> Option<&'static (&'static str, char, f64)> {
    UNITS.iter().find(|u| u.0 == name)
}

fn shown(unit: &str) -> String {
    match unit {
        "c" => "°C".into(),
        "f" => "°F".into(),
        "kb" | "mb" | "gb" | "tb" => unit.to_uppercase(),
        _ => unit.into(),
    }
}

/// With commas in the thousands, and no more decimals than are any use.
pub fn number(n: f64) -> String {
    if n.abs() >= 1e15 {
        return format!("{n:e}").replace('e', " × 10^");
    }
    let places = if n.abs() < 1.0 { 6 } else { 4 };
    let text = format!("{:.places$}", n.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let part = part.trim_end_matches('0');
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if !part.is_empty() {
        out = format!("{out}.{part}");
    }
    if n < 0.0 && out != "0" { format!("-{out}") } else { out }
}

pub fn work_out(typed: &str) -> Option<Sum> {
    let typed = typed.trim();
    conversion(&typed.to_lowercase()).or_else(|| {
        let asked = typed.strip_prefix('=').unwrap_or(typed).trim();
        Some(Sum { answer: number(maths(asked)?), asked: asked.into(), unit: false })
    })
}

/// "180 lb in kg", "72 f to c"
fn conversion(typed: &str) -> Option<Sum> {
    let end = typed.char_indices().find(|(i, c)| !(c.is_ascii_digit() || matches!(c, '.' | ',') || (*i == 0 && *c == '-'))).map(|(i, _)| i)?;
    let v: f64 = typed[..end].replace(',', "").parse().ok()?;
    let mut words = typed[end..].split_whitespace();
    let clean = |w: &str| w.trim_start_matches('°').to_owned();
    let mut from = clean(words.next()?);
    if from.is_empty() {
        from = clean(words.next()?); // "72 ° f"
    }
    if !matches!(words.next()?, "in" | "to" | "as") {
        return None;
    }
    let to = clean(words.next()?);
    let (a, b) = (unit(&from)?, unit(&to)?);
    if words.next().is_some() || a.1 != b.1 {
        return None;
    }
    let answer = match (a.0, b.0) {
        _ if a.0 == b.0 => v,
        ("c", _) => v * 9.0 / 5.0 + 32.0,
        ("f", _) => (v - 32.0) * 5.0 / 9.0,
        _ => v * a.2 / b.2,
    };
    Some(Sum { answer: format!("{} {}", number(answer), shown(b.0)), asked: format!("{} {}", number(v), shown(a.0)), unit: true })
}

/// + - * / ^ ( ) and percent. A lone number isn't a sum.
fn maths(typed: &str) -> Option<f64> {
    let tokens = tokens(typed)?;
    if tokens.len() < 3 {
        return None;
    }
    let mut p = Parser { tokens, at: 0, depth: 0 };
    let v = p.add()?;
    (p.at == p.tokens.len() && v.is_finite()).then_some(v)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    Number(f64),
    Mark(char),
}

fn tokens(typed: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = typed.to_lowercase().chars().filter(|c| *c != ',').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            c if c.is_ascii_digit() || c == '.' => {
                let from = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                out.push(Token::Number(chars[from..i].iter().collect::<String>().parse().ok()?));
            }
            c @ ('+' | '-' | '*' | '/' | '^' | '(' | ')' | '%') => {
                out.push(Token::Mark(c));
                i += 1;
            }
            '×' => {
                out.push(Token::Mark('*'));
                i += 1;
            }
            '÷' => {
                out.push(Token::Mark('/'));
                i += 1;
            }
            // 3 x 4, and 12% of 840
            'x' if matches!(out.last(), Some(Token::Number(_) | Token::Mark(')'))) => {
                out.push(Token::Mark('*'));
                i += 1;
            }
            'o' if chars.get(i + 1) == Some(&'f') && out.last() == Some(&Token::Mark('%')) => {
                out.push(Token::Mark('*'));
                i += 2;
            }
            _ => return None,
        }
    }
    Some(out)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn next_is(&mut self, marks: &[char]) -> Option<char> {
        match self.tokens.get(self.at) {
            Some(Token::Mark(c)) if marks.contains(c) => {
                self.at += 1;
                Some(*c)
            }
            _ => None,
        }
    }

    fn add(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 60 {
            return None; // a wall of brackets
        }
        let mut v = self.times()?;
        while let Some(c) = self.next_is(&['+', '-']) {
            let next = self.times()?;
            v = if c == '+' { v + next } else { v - next };
        }
        self.depth -= 1;
        Some(v)
    }

    fn times(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c) = self.next_is(&['*', '/']) {
            let next = self.power()?;
            v = if c == '*' { v * next } else { v / next };
        }
        Some(v)
    }

    fn power(&mut self) -> Option<f64> {
        let mut minus = false;
        while self.next_is(&['-']).is_some() {
            minus = !minus;
        }
        let mut v = self.single()?;
        while self.next_is(&['%']).is_some() {
            v /= 100.0;
        }
        if self.next_is(&['^']).is_some() {
            self.depth += 1;
            if self.depth > 60 {
                return None;
            }
            v = v.powf(self.power()?);
            self.depth -= 1;
        }
        Some(if minus { -v } else { v })
    }

    fn single(&mut self) -> Option<f64> {
        if self.next_is(&['(']).is_some() {
            let v = self.add()?;
            return self.next_is(&[')']).map(|_| v);
        }
        match self.tokens.get(self.at) {
            Some(Token::Number(n)) => {
                self.at += 1;
                Some(*n)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn gives(typed: &str, answer: &str) {
        assert_eq!(work_out(typed).map(|s| s.answer).as_deref(), Some(answer), "{typed}");
    }

    #[test]
    fn sums() {
        for (q, a) in [("2+2*3", "8"), ("(1240*640)/2", "396,800"), ("12.5% of 840", "105"), ("-3^2", "-9"), ("2^3^2", "512"), ("5 x 4", "20"), ("1,200/7", "171.4286"), ("=10-4", "6"), ("2*-3", "-6"), ("0.1+0.2", "0.3"), ("1/3", "0.333333"), ("200+10%", "200.1"), ("10^20", "1 × 10^20"), ("2-2", "0")] {
            gives(q, a);
        }
    }

    #[test]
    fn units() {
        for (q, a) in [("10 ft to m", "3.048 m"), ("72 f in c", "22.2222 °C"), ("1.5 tb in gb", "1,536 GB"), ("180 lb in kg", "81.6466 kg"), ("-40 °c to °f", "-40 °F"), ("100km in miles", "62.1371 miles"), ("90 min in h", "1.5 h"), ("5 in in cm", "12.7 cm")] {
            gives(q, a);
        }
        assert_eq!(work_out("180 lb in kg").unwrap().asked, "180 lb");
    }

    #[test]
    fn not_sums() {
        for q in ["5/0", "2+", "((", "5 kg in m", "42", "", "  ", "compare", "x", "3 blind mice", "1.2.3+1", ")", "%", "7zip", "2 x", "-5", "5 kg in"] {
            assert_eq!(work_out(q), None, "{q}");
        }
        assert_eq!(work_out(&"(".repeat(5000)), None);
        assert_eq!(work_out(&format!("1{}", "^2".repeat(5000))), None);
        assert_eq!(work_out(&format!("{}1+1", "-".repeat(5000))).map(|s| s.answer).as_deref(), Some("2"));
    }
}
