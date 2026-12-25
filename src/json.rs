//! Just enough JSON to read the answer of a web service.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Truth(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let mut reader = Reader { rest: text.trim_start(), depth: 0 };
        let value = reader.value()?;
        reader.rest.trim_start().is_empty().then_some(value)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Json::Number(number) => Some(*number),
            _ => None,
        }
    }

    #[cfg(not(windows))]
    pub fn truth(&self) -> Option<bool> {
        match self {
            Json::Truth(truth) => Some(*truth),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(list) => list,
            _ => &[],
        }
    }
}

/// A JSON string literal with its quotes.
pub fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Text value of a key in a JSON answer ("description" of a Telegram error, "error" of ntfy).
pub fn json_field(body: &str, key: &str) -> Option<String> {
    let at = body.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = body[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.extend(chars.next().map(|c| if c == 'n' { ' ' } else { c })),
            c => out.push(c),
        }
    }
    None
}

struct Reader<'a> {
    rest: &'a str,
    depth: u32,
}

impl Reader<'_> {
    /// Takes a mark and the space behind it.
    fn take(&mut self, mark: &str) -> Option<()> {
        self.rest = self.rest.strip_prefix(mark)?.trim_start();
        Some(())
    }

    fn value(&mut self) -> Option<Json> {
        const DEEPEST: u32 = 64;
        match self.rest.as_bytes().first()? {
            b'"' => self.words().map(Json::Text),
            b'{' | b'[' if self.depth >= DEEPEST => None,
            b'{' => {
                let mut fields = Vec::new();
                self.each("{", "}", |reader| {
                    let name = reader.words()?;
                    reader.take(":")?;
                    fields.push((name, reader.value()?));
                    Some(())
                })?;
                Some(Json::Object(fields))
            }
            b'[' => {
                let mut list = Vec::new();
                self.each("[", "]", |reader| {
                    list.push(reader.value()?);
                    Some(())
                })?;
                Some(Json::List(list))
            }
            b't' => self.take("true").map(|()| Json::Truth(true)),
            b'f' => self.take("false").map(|()| Json::Truth(false)),
            b'n' => self.take("null").map(|()| Json::Null),
            _ => {
                let end = self.rest.find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E')).unwrap_or(self.rest.len());
                let number = self.rest[..end].parse().ok()?;
                self.rest = self.rest[end..].trim_start();
                Some(Json::Number(number))
            }
        }
    }

    fn each(&mut self, open: &str, close: &str, mut one: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.depth += 1;
        self.take(open)?;
        if self.take(close).is_none() {
            loop {
                one(self)?;
                if self.take(",").is_none() {
                    self.take(close)?;
                    break;
                }
            }
        }
        self.depth -= 1;
        Some(())
    }

    fn words(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut chars = self.rest.strip_prefix('"')?.char_indices();
        let body = &self.rest[1..];
        loop {
            match chars.next()? {
                (at, '"') => {
                    self.rest = body[at + 1..].trim_start();
                    return Some(out);
                }
                (_, '\\') => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => {}
                    'b' | 'f' => out.push(' '),
                    'u' => {
                        let mut half = || (0..4).try_fold(0u32, |sum, _| Some(sum * 16 + chars.next()?.1.to_digit(16)?));
                        let mut code = half()?;
                        if (0xD800..0xDC00).contains(&code) {
                            // the first half of a pair, "\ud83d\ude00"
                            chars.next().filter(|(_, c)| *c == '\\')?;
                            chars.next().filter(|(_, c)| *c == 'u')?;
                            let mut half = || (0..4).try_fold(0u32, |sum, _| Some(sum * 16 + chars.next()?.1.to_digit(16)?));
                            code = 0x1_0000 + ((code - 0xD800) << 10) + half()?.checked_sub(0xDC00)?;
                        }
                        out.push(char::from_u32(code)?);
                    }
                    c => out.push(c),
                },
                (_, c) => out.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_json_can_hold() {
        let text = r#" { "tag": "v1.2", "ok": true, "none": null, "size": -1.5e3, "list": [1, "a\"b\\c\n\u00fc\ud83d\ude00", {}, []], "deep": {"a": {"b": false}} } "#;
        let json = Json::parse(text).unwrap();
        assert_eq!(json.get("tag").and_then(Json::text), Some("v1.2"));
        assert_eq!((json.get("ok"), json.get("none")), (Some(&Json::Truth(true)), Some(&Json::Null)));
        assert_eq!(json.get("size").and_then(Json::number), Some(-1500.0));
        assert_eq!(json.get("list").unwrap().list()[1].text(), Some("a\"b\\c\n\u{fc}\u{1f600}"));
        assert_eq!(json.get("deep").and_then(|d| d.get("a")).and_then(|a| a.get("b")), Some(&Json::Truth(false)));
        assert_eq!(json.get("missing"), None);
    }

    #[test]
    fn nonsense_is_refused() {
        for text in ["", "{", "[1,", "{\"a\" 1}", "tru", "\"open", "[1] 2", "\"\\u12", "\"\\ud83d\"", "--"] {
            assert_eq!(Json::parse(text), None, "{text}");
        }
        assert_eq!(Json::parse(&"[".repeat(10_000)), None);
    }
}
