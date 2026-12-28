//! Text that looks like a key, a token, or a made-up password by its shape. It's the last net, for copies that
//! nothing marked as private. What it catches and what gets past it is in README.md.

/// How these keys begin, and how many letters have to follow. They're looked for anywhere in the text.
const BEGIN: &[(&str, usize)] = &[
    ("sk-", 20), // OpenAI, Anthropic, and others
    ("sk_live_", 16), // Stripe
    ("sk_test_", 16),
    ("rk_live_", 16),
    ("whsec_", 16),
    ("ghp_", 30), // GitHub
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("ghr_", 30),
    ("github_pat_", 30),
    ("glpat-", 16), // GitLab
    ("xoxb-", 16), // Slack
    ("xoxp-", 16),
    ("xoxa-", 16),
    ("xapp-", 16),
    ("AKIA", 16), // Amazon
    ("ASIA", 16),
    ("AIza", 30), // Google
    ("ya29.", 20),
    ("GOCSPX-", 20),
    ("npm_", 30),
    ("pypi-", 30),
    ("hf_", 30), // Hugging Face
    ("SG.", 30), // SendGrid
    ("shpat_", 30), // Shopify
    ("dop_v1_", 30), // DigitalOcean
    ("AGE-SECRET-KEY-1", 30),
];

/// What comes before a password when it's written down with its name.
const NAMES: &[&str] = &["password", "passwd", "passphrase", "pwd", "secret", "token", "api_key", "api-key", "apikey", "access_key", "private_key", "client_secret", "auth_key", "recovery code"];

pub fn is_secret(text: &str) -> bool {
    let whole = text.trim();
    if whole.contains("PRIVATE KEY-----") || whole.contains("PRIVATE KEY BLOCK-----") || whole.contains("otpauth://") {
        return true;
    }
    if one_time(whole) || whole.lines().any(card) {
        return true;
    }
    if !whole.contains(char::is_whitespace) && (looks_random(whole) || by_hand(whole)) {
        return true;
    }
    whole.lines().any(|line| named(line) || line.split(|c: char| c.is_whitespace() || "\"'`,;()<>=".contains(c)).any(known))
}

/// Six digits and nothing else, which is what a sign-in code looks like: "481 516", "481-516", or "481516". A postcode
/// or a count of the same shape goes too, and that's the price.
fn one_time(whole: &str) -> bool {
    let digits = |t: &str| t.len() == 3 && t.bytes().all(|b| b.is_ascii_digit());
    match whole.len() {
        6 => whole.bytes().all(|b| b.is_ascii_digit()),
        7 => whole.split_once([' ', '-']).is_some_and(|(a, b)| digits(a) && digits(b)),
        _ => false,
    }
}

/// How each kind of payment card begins, and how many digits it has. From the makers' own published ranges.
const CARDS: &[(u32, u32, usize, &[usize])] = &[
    (4, 4, 1, &[16, 19]), // Visa
    (51, 55, 2, &[16]), // Mastercard
    (2221, 2720, 4, &[16]),
    (34, 34, 2, &[15]), // American Express
    (37, 37, 2, &[15]),
    (6011, 6011, 4, &[16]), // Discover
    (644, 659, 3, &[16]),
    (3528, 3589, 4, &[16]), // JCB
    (300, 305, 3, &[14]), // Diners Club
    (36, 36, 2, &[14]),
    (38, 38, 2, &[14]),
    (62, 62, 2, &[16, 17, 18, 19]), // UnionPay
];

/// A card number anywhere in a line, with or without spaces or dashes between its groups. It has to begin the way a
/// card does, be as long as that kind is, and have the right last digit, which one number in ten has by chance.
fn card(line: &str) -> bool {
    line.split(|c: char| !(c.is_ascii_digit() || c == ' ' || c == '-')).any(|run| {
        let run = run.trim_matches([' ', '-']);
        // "2026-12-26 4111" is a date and a count. A card's groups have one space or dash between them.
        if run.len() < 14 || run.contains("  ") || run.contains("--") || run.contains("- ") || run.contains(" -") {
            return false;
        }
        let digits: Vec<u32> = run.bytes().filter(u8::is_ascii_digit).map(|b| (b - b'0') as u32).collect();
        let begins = |n: usize| digits[..n].iter().fold(0, |all, d| all * 10 + d);
        let kind = CARDS.iter().any(|(from, to, n, long)| long.contains(&digits.len()) && (*from..=*to).contains(&begins(*n)));
        let sum: u32 = digits.iter().rev().enumerate().map(|(i, d)| if i % 2 == 1 { d * 2 - if *d > 4 { 9 } else { 0 } } else { *d }).sum();
        (14..=19).contains(&digits.len()) && kind && sum % 10 == 0
    })
}

/// The way people make one up: a word, a number, and a mark on the end. "Summer2026!"
fn by_hand(word: &str) -> bool {
    let letters = word.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = word.bytes().skip(letters).take_while(u8::is_ascii_digit).count();
    let marks = &word[letters + digits..];
    word.len() >= 8 && letters >= 3 && digits >= 1 && (1..=3).contains(&marks.len()) && marks.bytes().all(|b| b"!@#$%^&*?~".contains(&b))
}

/// One word that begins like a known kind of key, is a signed token, or is a link with a password in it.
fn known(word: &str) -> bool {
    let body = |c: char| c.is_ascii_alphanumeric() || "-_.+/".contains(c);
    let began = BEGIN.iter().any(|(begin, more)| {
        word.match_indices(begin).any(|(at, _)| {
            let before = word[..at].chars().next_back();
            let rest = &word[at + begin.len()..];
            let long = rest.chars().take_while(|c| body(*c)).count();
            // Words joined by dashes begin this way too: "task-management-for-small-teams".
            let mixed = rest.chars().any(|c| c.is_ascii_digit()) || rest.chars().any(|c| c.is_ascii_uppercase());
            !before.is_some_and(|c| c.is_ascii_alphanumeric()) && long >= *more && mixed
        })
    });
    began || signed(word) || in_link(word)
}

/// Three parts with dots between them, the first two beginning the way "{" does in base64.
fn signed(word: &str) -> bool {
    let Some(at) = word.find("eyJ") else { return false };
    let mut parts = word[at..].split('.');
    let long = |p: Option<&str>| p.is_some_and(|p| p.len() >= 10);
    long(parts.next()) && parts.next().is_some_and(|p| p.starts_with("eyJ") && p.len() >= 10) && long(parts.next())
}

/// "https://name:password@site"
fn in_link(word: &str) -> bool {
    let Some((_, rest)) = word.split_once("://") else { return false };
    let site = rest.split(['/', '?', '#']).next().unwrap_or("");
    site.rsplit_once('@').and_then(|(who, _)| who.split_once(':')).is_some_and(|(_, pass)| !pass.is_empty() && !pass.starts_with(['$', '{', '<', '%']))
}

/// "password: Tr0ub4dor", but not "password: string" or "token = next_token()".
fn named(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    NAMES.iter().any(|name| {
        low.match_indices(name).any(|(at, _)| {
            let rest = line[at + name.len()..].trim_start_matches(['"', '\'', '`', ' ', '*']);
            let prefix = line[..at].trim_end();
            let json = prefix.strip_suffix('"').is_some_and(|s| s.trim_end().ends_with(['{', ',']))
                && line[at + name.len()..].starts_with('"');
            let field = rest.starts_with([':', '=']) && (json || prefix.trim_matches(['"', '\'', '`', ' ', '*', '\t']).is_empty());
            let Some(rest) = rest.strip_prefix([':', '=']).or_else(|| rest.strip_prefix("is ")) else { return false };
            // Decision: explicit password fields give the extra context that ordinary-looking passwords need.
            if field {
                let value = rest.trim();
                if *name == "recovery code" && one_time(value.trim_matches(['"', '\''])) {
                    return true;
                }
                if matches!(*name, "password" | "passwd" | "passphrase") && password_literal(value) {
                    return true;
                }
            }
            let value = rest.trim().trim_matches(['"', '\'', '`', ',', ';', '*']);
            let value = value.split_whitespace().next().unwrap_or("").trim_end_matches(['"', '\'', '`', ',', ';', '.']);
            let (letter, digit) = (value.chars().any(char::is_alphabetic), value.chars().any(|c| c.is_ascii_digit()));
            let odd = value.chars().any(|c| "!@#%^&*?~".contains(c));
            value.chars().count() >= 6 && !value.contains(['(', '[', '{', '<', '$', '/', '\\']) && ((letter && digit) || (odd && (letter || digit)))
        })
    })
}

fn password_literal(value: &str) -> bool {
    let literal = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
        let Some((literal, tail)) = value[1..].split_once(quote) else { return false };
        if !matches!(tail.trim(), "" | "," | ";") && !tail.trim_start().starts_with(['}', ',']) { return false; }
        literal.trim()
    } else {
        // Code references and prose can follow the same label. A phrase must be a quoted literal.
        if !value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') { return false; }
        value
    };
    if (4..=16).contains(&literal.len()) && literal.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    const PLACEHOLDERS: &[&str] = &[
        "string", "boolean", "number", "null", "none", "unknown", "undefined", "required", "optional",
        "enabled", "disabled", "missing", "redacted", "not set", "leave blank", "password", "passphrase",
    ];
    literal.chars().count() >= 6 && literal.contains(char::is_alphabetic) && !ordinary(literal)
        && !literal.starts_with(['$', '%']) && !literal.chars().any(char::is_control)
        && !PLACEHOLDERS.iter().any(|p| literal.eq_ignore_ascii_case(p))
}

/// A single word nobody would write by hand, or a few of them joined by dashes.
fn looks_random(word: &str) -> bool {
    if !(8..=4096).contains(&word.len()) || !word.is_ascii() || ordinary(word) {
        return false;
    }
    recovery(word) || word.split(['-', '_', '.', '/', ':']).any(random)
}

/// "a1b2c-3d4e5": groups of the same length, with letters and digits mixed in most of them.
fn recovery(word: &str) -> bool {
    let groups: Vec<&str> = word.split('-').collect();
    let mixed = |g: &&&str| g.bytes().any(|b| b.is_ascii_digit()) && g.bytes().any(|b| b.is_ascii_alphabetic());
    let len = groups[0].len();
    groups.len() >= 2 && (4..=6).contains(&len) && groups.iter().all(|g| g.len() == len && g.bytes().all(|b| b.is_ascii_alphanumeric())) && groups.iter().filter(mixed).count() * 2 > groups.len()
}

/// The numbers here were chosen by trying them on 120,000 names and words from real source code, and on made-up
/// passwords. Of those words 0.25% were taken for a key, and most of them were one. README.md has the rest.
fn random(word: &str) -> bool {
    let n = word.len();
    let is = |f: fn(&u8) -> bool| word.as_bytes().iter().any(f);
    if n < 8 {
        return false;
    }
    if word.bytes().all(|b| b.is_ascii_hexdigit()) {
        // 40 is a commit, and short ones are too. 32 and up is how keys are written, and checksums as well.
        return n >= 32 && n != 40;
    }
    let (lower, upper, digit, odd) = (is(u8::is_ascii_lowercase), is(u8::is_ascii_uppercase), is(u8::is_ascii_digit), is(u8::is_ascii_punctuation));
    // The seed of a sign-in code: capitals and the digits 2 to 7.
    if n >= 16 && digit && word.bytes().all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)) {
        return true;
    }
    let pieces = pieces(word);
    // How long each piece is, and how much of it could be words.
    let each = n as f32 / pieces.len() as f32;
    let words: usize = pieces.iter().filter(|p| p.len() >= 3 && p.bytes().any(|b| b"aeiouyAEIOUY".contains(&b))).map(|p| p.len()).sum();
    let words = words as f32 / n as f32;
    match [lower, upper, digit, odd].iter().filter(|k| **k).count() {
        4 => each < 2.6 || (each < 3.4 && words < 0.6),
        3 => each < 2.2 || (n >= 10 && lower && upper && each < 3.4 && words < 0.6),
        // "k3v9x2m4q7", but not "RTX4090" or "KB5034441".
        2 => (n >= 10 && each < 1.6) || (n >= 14 && each < 3.2 && words < 0.45),
        _ => false,
    }
}

/// Words, runs of digits, and marks. "getElementById2" is five: get, Element, By, Id, and 2.
fn pieces(word: &str) -> Vec<&str> {
    let kind = |b: u8| match b {
        b'a'..=b'z' => 0,
        b'A'..=b'Z' => 1,
        b'0'..=b'9' => 2,
        _ => 3,
    };
    let (mut out, mut from, mut last) = (Vec::new(), 0, kind(word.as_bytes()[0]));
    for (i, b) in word.bytes().enumerate().skip(1) {
        let now = kind(b);
        // One capital and what follows it are a word. Several capitals and then small letters are two.
        if now != last && !(last == 1 && now == 0 && i - from == 1) {
            out.push(&word[from..i]);
            from = i;
        }
        last = now;
    }
    out.push(&word[from..]);
    out
}

/// Single words that look odd and are what people copy all day.
fn ordinary(word: &str) -> bool {
    let bytes = word.as_bytes();
    let link = word.contains("://") || ["www.", "mailto:", "tel:"].iter().any(|s| word.starts_with(s));
    let path = (bytes.get(1) == Some(&b':') && word.contains(['\\', '/'])) || word.starts_with(['/', '\\', '=']) || word.starts_with("~/") || word.matches(['/', '\\']).count() >= 2 && word.contains('.');
    let mail = word.split_once('@').is_some_and(|(who, site)| !who.is_empty() && site.contains('.') && site.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)) && site.rsplit('.').next().is_some_and(|end| end.len() >= 2 && end.bytes().all(|b| b.is_ascii_lowercase())));
    let guid = word.trim_matches(['{', '}']).split('-').map(str::len).eq([8, 4, 4, 4, 12]) && word.bytes().all(|b| b.is_ascii_hexdigit() || b"-{}".contains(&b));
    // Numbers, dates, sums, and phone numbers. Windows' errors are numbers too: "0x80070005"
    let number = word.bytes().all(|b| b.is_ascii_digit() || b"+-*/.,:()%$ TZ".contains(&b));
    let error = word.strip_prefix("0x").is_some_and(|h| h.len() <= 16 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    // Something with an opening and a closing mark around it is code, and neither of his managers makes a password with one.
    let code = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')].iter().any(|(a, b)| word.find(*a).zip(word.rfind(*b)).is_some_and(|(a, b)| a < b));
    // "report-2026-v2.docx"
    let file = word.rsplit_once('.').is_some_and(|(name, end)| !name.is_empty() && (2..=5).contains(&end.len()) && end.bytes().all(|b| b.is_ascii_lowercase()) && !name.contains(['!', '#', '$', '%', '^', '&', '*']));
    // "Ctrl+Alt+V"
    let keys = ["ctrl+", "alt+", "shift+", "win+", "cmd+"].iter().any(|k| word.len() > k.len() && word.get(..k.len()).is_some_and(|w| w.eq_ignore_ascii_case(k)));
    link || path || mail || guid || number || error || code || file || keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_words_pass_and_made_up_secrets_do_not() {
        for keep in [
            "getElementById", "iPhone15ProMax", "RTX4090", "KB5034441", "0x80070005", "0xA7A8A608", "#FF9A2E", "2026-12-26", "2026-12-26T05:33:00Z", "%LOCALAPPDATA%", "~/Projects/clips2", "v1.19.1", "report-Q3-2026-v2.docx",
            "28d5049", "8ca03c1f2b", "28d50498ca03c186e17d05f88bdd6fe837d08ab2", "3f2504e0-4f89-11d3-9a0c-0305e82c3301", "C:\\Users\\Public\\Pictures",
            "https://example.com/watch?v=dQw4w9WgXcQ&t=42", "someone@example.com", "arr[i]=b[j]+1;", "=SUM(A1:B22)", "+44(0)20-7946-0958",
            "1Z999AA10123456784", "DESKTOP-4F7QK2L", "foo_bar_baz2", "wght@400;600", "npm-run-all", "correct-horse-battery-staple", "Barlow-SemiBold.ttf",
            "state-of-the-art", "x86_64-pc-windows-msvc", "INV-2026-00412", "SW1A2AA", "Win32_System_DataExchange", "$env:LOCALAPPDATA", "Ctrl+Alt+V", "Alt+Space", "ctrl+shift+esc",
        ] {
            assert!(!is_secret(keep), "{keep} is ordinary");
        }
        for keep in [
            "Kitchen shelf: 82 cm wide, 24 cm deep, 3 brackets", "cargo build --release", "The password field is too narrow on the sign-in page.",
            "password: string;", "let token = next_token();", "token: ${{ secrets.TOKEN }}", "Reset your password: https://example.com/reset",
            "a task-management-for-small-teams-and-families board", "The secret is patience.", "const pwd = process.cwd()",
        ] {
            assert!(!is_secret(keep), "{keep} is ordinary");
        }
        // All of these are invented.
        for drop in [
            "hT7vQz2mWk9RbN", "xK9#mP2$vL5n", "Tr0ub4dor&3", "P@ssw0rd!", "k3v9x2m4q7", "JBSWY3DPEHPK3PXP", "9f86d081884c7d659a2feaa0c55ad015",
            "#9vTqLz3xWd8", "%k3V9x2m4Q7", "a1b2c-3d4e5", "7Kq2Z-bV9mT-n4RwL",
            "password: Fluffy2019", "PWD=hunter22!", "the api_key is \"a8Kd03kfmQ\"", "postgres://desk:n0tReal@localhost/db",
        ] {
            assert!(is_secret(drop), "{drop} is a secret");
        }
    }

    #[test]
    fn literal_passwords_need_an_explicit_field() {
        for (copy, credential) in [
            ("copperfinch", "Password: copperfinch"),
            ("midnight-linen", "PASSWD=midnight-linen"),
            ("violet7", "Password: violet7"),
            ("peach candle meadow", "Passphrase: 'peach candle meadow'"),
            ("slate tile orchard", "Wi-Fi\n**Password**: \"slate tile orchard\""),
        ] {
            assert!(!is_secret(copy), "ordinary standalone copy was filtered");
            assert!(is_secret(credential), "explicit password literal was kept");
        }
        for copy in [
            "Password: optional", "Passphrase: leave blank", "Password: enter your current password",
            "Password: https://example.com/reset", "Password: draft-report.txt", "Reset your password: visit support",
            "password: string;", "password: read_value()", "password = password_from_env", "password: '${PASSWORD}'",
            "password: \"not set\"", "password: \"read me\".trim()", "token: alphabetSoup", "secret: patience",
        ] {
            assert!(!is_secret(copy), "ordinary copy was filtered: {copy}");
        }
    }

    /// A made-up card: how it begins, then digits counted up, then the last digit a card would have.
    pub fn made_card(begins: &str, long: usize, n: u64) -> String {
        let fill = format!("{:019}", n.wrapping_mul(7_919_000_003) % 10_000_000_000_000_000_000);
        let mut all: Vec<u32> = begins.bytes().chain(fill.bytes()).take(long - 1).map(|b| (b - b'0') as u32).collect();
        let sum: u32 = all.iter().rev().enumerate().map(|(i, d)| if i % 2 == 0 { d * 2 - if *d > 4 { 9 } else { 0 } } else { *d }).sum();
        all.push((10 - sum % 10) % 10);
        all.iter().map(|d| char::from_digit(*d, 10).unwrap()).collect()
    }

    #[test]
    fn cards_and_sign_in_codes_are_dropped_and_other_numbers_are_not() {
        let kinds = [("4", 16), ("52", 16), ("2345", 16), ("34", 15), ("37", 15), ("6011", 16), ("3530", 16), ("36", 14), ("62", 17)];
        for (begins, long) in kinds {
            for n in 0..200 {
                let plain = made_card(begins, long, n);
                let groups: Vec<&str> = plain.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect();
                for said in [plain.clone(), groups.join(" "), groups.join("-"), format!("card {} exp 12/29", groups.join(" "))] {
                    assert!(is_secret(&said), "a made-up card beginning {begins}, {long} long, number {n}");
                }
                // The same with its last digit wrong isn't a card.
                let last = (plain.as_bytes()[long - 1] - b'0' + 1) % 10;
                assert!(!is_secret(&format!("{}{last}", &plain[..long - 1])), "a wrong last digit, beginning {begins}, number {n}");
            }
        }
        for code in ["481516", "481 516", "481-516", "000000", " 904127\r\n"] {
            assert!(is_secret(code), "{code} is a sign-in code");
        }
        for keep in [
            "48151", "4815162", "481.516", "48 15 16", "481516 is the code", "1,234,567", "2026-12-26 10:27:30", "20261226103005123", "+1 (555) 010-0199",
            "1766744850123", "9780306406157", "4006381333931", "354807110123456", "1234 5678 9012", "100 200 300 400 500", "0000000000000000",
            "Summer 2026!", "Chapter12", "RTX4090", "Windows11", "MyDog2019", "v2!", "wow!!", "x1!", "TODO!", "C#12", "wght@400;600", "100%", "50$",
        ] {
            assert!(!is_secret(keep), "{keep} is ordinary");
        }
        for drop in ["Summer2026!", "Welcome123!", "winter25?", "Fluffy7#!"] {
            assert!(is_secret(drop), "{drop} is made the way people make a password");
        }
    }
}
