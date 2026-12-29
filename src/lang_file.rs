//! Reads the translation files in `lang/`. Only the build script and the tests use this: the
//! exe holds the phrases the build script makes of them (see `lang`), never a file or a parser.

/// One `lang/*.toml` file.
#[derive(Debug, Default)]
pub struct File {
    /// The language's own name for itself, as the list in Settings shows it.
    pub name: String,
    /// Not yet checked by someone who speaks it: only used when picked in Settings.
    pub draft: bool,
    /// (line number, English, translation), as listed; an empty translation is one still to do.
    pub phrases: Vec<(usize, String, String)>,
}

/// Reads one file. Err names the line that can't be read.
pub fn parse(text: &str) -> Result<File, String> {
    let mut file = File::default();
    for (n, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let (n, line) = (n + 1, raw.trim());
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with('"') {
            let (key, value) = line.split_once('=').ok_or_else(|| format!("line {n}: expected \"English\" = \"translation\""))?;
            match (key.trim(), value.trim()) {
                ("name", v) => file.name = whole(v).ok_or_else(|| format!("line {n}: name should be in quotes"))?,
                ("draft", "true") => file.draft = true,
                ("draft", "false") => file.draft = false,
                (key, _) => return Err(format!("line {n}: {key} isn't something a language file sets; phrases go in quotes")),
            }
            continue;
        }
        let bad = || format!("line {n}: expected \"English\" = \"translation\", both in quotes (a quote inside is written \\\")");
        let (english, rest) = quoted(line).ok_or_else(bad)?;
        let translation = rest.trim_start().strip_prefix('=').and_then(|v| whole(v.trim())).ok_or_else(bad)?;
        if file.phrases.iter().any(|(_, e, _)| *e == english) {
            return Err(format!("line {n}: {english:?} is listed twice"));
        }
        let (want, got) = (parts(&english), parts(&translation));
        if !translation.is_empty() && want != got {
            return Err(format!("line {n}: the translation must have the same {{parts}} as the English: {want:?}, not {got:?}"));
        }
        file.phrases.push((n, english, translation));
    }
    if file.name.is_empty() {
        return Err("no name = \"...\" line with the language's own name".to_string());
    }
    Ok(file)
}

/// The text of a quoted string that is all of `s` (a comment may follow).
fn whole(s: &str) -> Option<String> {
    let (text, rest) = quoted(s)?;
    let rest = rest.trim();
    (rest.is_empty() || rest.starts_with('#')).then_some(text)
}

/// The quoted string `s` starts with, unescaped, and what follows it.
fn quoted(s: &str) -> Option<(String, &str)> {
    let body = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, body.get(i + 1..)?)),
            '\\' => out.push(match chars.next()?.1 {
                'n' => '\n',
                't' => '\t',
                c @ ('"' | '\\') => c,
                _ => return None,
            }),
            c => out.push(c),
        }
    }
    None
}

/// `s` as a language file writes it.
pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"))
}

/// The `{names}` in a phrase, sorted: what gets filled in.
pub fn parts(phrase: &str) -> Vec<&str> {
    let mut out: Vec<&str> = phrase.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(name, _)| name).collect();
    out.sort_unstable();
    out
}
