//! Reads the small part of TOML that our own files use: `key = value` lines
//! with strings, numbers and booleans, comments, and `[[name]]` before each
//! entry of a list. A full TOML library would be a quarter of the program.

pub type Error = String;

/// The values of one section, in file order.
#[derive(Default, Debug)]
pub struct Section(Vec<(String, String, bool)>);

impl Section {
    pub fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    fn find(&self, key: &str) -> Option<&(String, String, bool)> {
        self.0.iter().find(|v| v.0 == key)
    }

    /// Replaces `out` if the key is there; wrong types are errors.
    pub fn string(&self, key: &str, out: &mut String) -> Result<(), Error> {
        match self.find(key) {
            Some((_, v, true)) => *out = v.clone(),
            Some((_, v, _)) => return Err(format!("{key} = {v}")),
            None => {}
        }
        Ok(())
    }

    /// Like `string`, for numbers and booleans.
    pub fn plain<T: std::str::FromStr>(&self, key: &str, out: &mut T) -> Result<(), Error> {
        if let Some((_, v, quoted)) = self.find(key) {
            *out = v.parse().ok().filter(|_| !quoted).ok_or_else(|| format!("{key} = {v}"))?;
        }
        Ok(())
    }

    /// Like `string`, for one of several names.
    pub fn choice<T: Copy>(&self, key: &str, all: &[(T, &str)], out: &mut T) -> Result<(), Error> {
        let mut name = String::new();
        self.string(key, &mut name)?;
        if self.find(key).is_some() {
            *out = all.iter().find(|c| c.1 == name).ok_or_else(|| format!("{key} = {name}"))?.0;
        }
        Ok(())
    }
}

/// The values before the first `[[...]]`, then one section for each of those.
pub fn parse(text: &str) -> Result<Vec<Section>, Error> {
    let mut all = vec![Section::default()];
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") {
            all.push(Section::default());
            continue;
        }
        let bad = || line.to_string();
        let (key, rest) = line.split_once('=').ok_or_else(bad)?;
        let rest = rest.trim();
        let (value, quoted, after) = if rest.starts_with(['"', '\'']) {
            let (v, after) = unquote(rest).ok_or_else(bad)?;
            (v, true, after)
        } else {
            let end = rest.find('#').unwrap_or(rest.len());
            (rest[..end].trim().to_string(), false, &rest[end..])
        };
        let after = after.trim();
        if key.trim().is_empty() || !after.is_empty() && !after.starts_with('#') {
            return Err(bad());
        }
        if let Some(s) = all.last_mut() {
            s.0.push((key.trim().to_string(), value, quoted));
        }
    }
    Ok(all)
}

/// The string at the start of `s`, and what follows it. 'Text' is literal,
/// "text" has escapes, and either may be in triple quotes.
fn unquote(s: &str) -> Option<(String, &str)> {
    let quote = &s[..1];
    let triple = quote.repeat(3);
    let (end, body) = match s.strip_prefix(&triple) {
        Some(b) => (triple.as_str(), b),
        None => (quote, &s[1..]),
    };
    if quote == "'" {
        let (v, after) = body.split_once(end)?;
        return Some((v.to_string(), after));
    }
    let mut out = String::new();
    let mut rest = body;
    loop {
        if let Some(after) = rest.strip_prefix(end) {
            return Some((out, after));
        }
        let mut c = rest.chars();
        let mut next = c.next()?;
        if next == '\\' {
            let code = c.next()?;
            next = match code {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                '"' | '\\' => code,
                'u' | 'U' => {
                    let hex = c.as_str().get(..if code == 'u' { 4 } else { 8 })?;
                    c = c.as_str()[hex.len()..].chars();
                    char::from_u32(u32::from_str_radix(hex, 16).ok()?)?
                }
                _ => return None,
            };
        }
        out.push(next);
        rest = c.as_str();
    }
}

/// `s` as a value to write.
pub fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04X}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARD: [&str; 12] = [
        "",
        "Ctrl+Alt+A",
        r"D:\截图",
        r"D:\it's\new",
        r#"a "quoted" # word"#,
        r#"both ' and " and \"#,
        "tab\tline\nend\r\u{1}\u{7f}",
        "'''",
        "\"\"\"",
        "trailing\\",
        r"\\server\share",
        "😀 = [[x]]",
    ];

    fn one(text: &str) -> Result<String, Error> {
        let mut s = "unset".to_string();
        parse(text)?[0].string("k", &mut s)?;
        Ok(s)
    }

    /// Files written by earlier versions came from the toml crate.
    #[test]
    fn agrees_with_the_toml_crate() {
        for s in HARD {
            let ours = format!("k = {} # note", quoted(s));
            assert_eq!(one(&ours).unwrap(), s);
            assert_eq!(toml::from_str::<toml::Table>(&ours).unwrap()["k"].as_str(), Some(s));
            let theirs = toml::Value::String(s.into()).to_string();
            if !theirs.contains('\n') {
                assert_eq!(one(&format!("k = {theirs}")).unwrap(), s, "{theirs}");
            }
        }
    }

    #[test]
    fn sections_types_and_mistakes() {
        let v = parse("\u{feff}# c\na = 1 # x\nb=true\n\n[[pin]]\na = -5\nc = 0.25\n[[pin]]\n").unwrap();
        assert_eq!(v.len(), 3);
        let (mut n, mut b, mut f) = (0, false, 0.0);
        v[0].plain("a", &mut n).unwrap();
        v[0].plain("b", &mut b).unwrap();
        v[1].plain("c", &mut f).unwrap();
        assert_eq!((n, b, f), (1, true, 0.25));
        v[1].plain("a", &mut n).unwrap();
        v[2].plain("a", &mut n).unwrap(); // missing: unchanged
        assert_eq!(n, -5);
        assert!(v[1].plain("a", &mut b).is_err() && v[0].string("a", &mut String::new()).is_err());
        for bad in ["k", "= 1", "k = \"x", "k = 'x' y", r#"k = "\q""#, r#"k = "\u12""#, r#"k = "\uD800""#] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
