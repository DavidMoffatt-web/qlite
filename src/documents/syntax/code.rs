//! Source code colouring: keywords, strings, comments and numbers, for the common languages.
//!
//! One small table-driven lexer, not a grammar per language: each [`Lang`] says which words
//! are keywords, how comments and strings start and end, and a few quirks. Like JSON and XML,
//! it colours only the lines being drawn; block comments and multi-line strings carry over
//! to the next line through [`State`].

use crate::cut::Cut;
use std::ops::Range;

use super::{State, COMMENT, KEY, LITERAL, MARKUP, NUMBER, STRING, TAG};
use crate::documents::Color;

/// Line-oriented files coloured by a rule of their own rather than by words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Code,
    /// `[section]`, `key = value`, `;` or `#` comments: ini, toml, cfg, properties, reg.
    Ini,
    /// `key:` and `#` comments.
    Yaml,
    /// Added, removed and hunk lines.
    Diff,
}

pub struct Lang {
    pub exts: &'static [&'static str],
    /// Sorted is not required: the lists are short and only visible lines are lexed.
    pub keywords: &'static [&'static str],
    /// Keywords match whatever their case (SQL, PowerShell, batch, VBScript).
    pub any_case: bool,
    pub line_comments: &'static [&'static str],
    pub block: Option<(&'static str, &'static str)>,
    /// Characters that open a string ending on the same line.
    pub quotes: &'static [u8],
    /// Characters that open a string that may run over lines (JS template strings, Go raw).
    pub long_quotes: &'static [u8],
    /// `"""` and `'''` strings (Python).
    pub triple: bool,
    /// `'` is a character literal only when it closes within a few bytes (Rust lifetimes).
    pub short_char: bool,
    /// `$name` is a variable, coloured like a key (shell, PowerShell, PHP, Perl).
    pub dollar_vars: bool,
    pub flavor: Flavor,
}

const C_WORDS: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else", "enum", "extern", "float",
    "for", "goto", "if", "inline", "int", "long", "register", "return", "short", "signed", "sizeof", "static", "struct",
    "switch", "typedef", "union", "unsigned", "void", "volatile", "while", "bool", "true", "false", "NULL", "nullptr",
    "class", "namespace", "template", "typename", "public", "private", "protected", "virtual", "override", "new",
    "delete", "this", "using", "try", "catch", "throw", "constexpr", "noexcept", "operator", "friend", "explicit",
    "mutable", "static_cast", "dynamic_cast", "reinterpret_cast", "const_cast", "#include", "#define", "#if",
    "#ifdef", "#ifndef", "#else", "#elif", "#endif", "#pragma", "#undef",
];
const CS_WORDS: &[&str] = &[
    "abstract", "as", "async", "await", "base", "bool", "break", "byte", "case", "catch", "char", "class", "const",
    "continue", "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "false", "finally", "float",
    "for", "foreach", "get", "if", "in", "int", "interface", "internal", "is", "long", "namespace", "new", "null",
    "object", "out", "override", "params", "private", "protected", "public", "readonly", "record", "ref", "return",
    "sealed", "set", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "using", "var",
    "virtual", "void", "while", "yield", "init", "required",
];
const JAVA_WORDS: &[&str] = &[
    "abstract", "boolean", "break", "byte", "case", "catch", "char", "class", "continue", "default", "do", "double",
    "else", "enum", "extends", "final", "finally", "float", "for", "if", "implements", "import", "instanceof", "int",
    "interface", "long", "new", "null", "package", "private", "protected", "public", "return", "short", "static",
    "super", "switch", "synchronized", "this", "throw", "throws", "true", "false", "try", "var", "void", "while",
    "record", "fun", "val", "when", "object", "companion", "data", "override", "open", "internal", "is", "in", "as",
    "def", "trait", "lazy", "match", "case",
];
const JS_WORDS: &[&str] = &[
    "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do", "else",
    "export", "extends", "false", "finally", "for", "from", "function", "if", "import", "in", "instanceof", "let", "new",
    "null", "of", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "undefined", "var",
    "void", "while", "yield", "interface", "type", "enum", "implements", "private", "public", "protected", "readonly",
    "as", "any", "number", "string", "boolean", "never", "unknown", "declare", "namespace", "abstract", "keyof",
];
const RUST_WORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static",
    "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "Some", "None", "Ok", "Err",
];
const GO_WORDS: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "for", "func", "go", "goto",
    "if", "import", "interface", "map", "package", "range", "return", "select", "struct", "switch", "type", "var", "nil",
    "true", "false", "string", "int", "bool", "error", "byte",
];
const SWIFT_WORDS: &[&str] = &[
    "class", "struct", "enum", "protocol", "extension", "func", "let", "var", "if", "else", "guard", "return", "for",
    "in", "while", "switch", "case", "default", "import", "true", "false", "nil", "self", "init", "throws", "try",
    "await", "async", "public", "private", "static", "final", "void", "late", "required", "dynamic", "new", "this",
];
const PY_WORDS: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
    "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or",
    "pass", "raise", "return", "True", "try", "while", "with", "yield", "self", "match", "case",
];
const RUBY_WORDS: &[&str] = &[
    "alias", "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "end", "ensure", "false", "for",
    "if", "in", "module", "next", "nil", "not", "or", "redo", "rescue", "retry", "return", "self", "super", "then",
    "true", "undef", "unless", "until", "when", "while", "yield", "require",
];
const PHP_WORDS: &[&str] = &[
    "abstract", "array", "as", "break", "case", "catch", "class", "const", "continue", "default", "do", "echo", "else",
    "elseif", "extends", "false", "final", "for", "foreach", "function", "if", "implements", "include", "interface",
    "namespace", "new", "null", "private", "protected", "public", "require", "return", "static", "switch", "throw",
    "true", "try", "use", "while", "my", "sub", "local", "unless", "elsif", "last", "next",
];
const LUA_WORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not",
    "or", "repeat", "return", "then", "true", "until", "while",
];
const SQL_WORDS: &[&str] = &[
    "select", "from", "where", "and", "or", "not", "insert", "into", "values", "update", "set", "delete", "create",
    "table", "view", "index", "drop", "alter", "add", "primary", "key", "foreign", "references", "join", "left", "right",
    "inner", "outer", "on", "group", "by", "order", "having", "limit", "offset", "as", "distinct", "union", "all",
    "null", "is", "in", "like", "between", "case", "when", "then", "else", "end", "exists", "begin", "commit",
    "rollback", "declare", "int", "integer", "varchar", "nvarchar", "text", "date", "datetime", "default", "unique",
    "with", "go", "procedure", "function", "returns", "return", "if", "asc", "desc", "top", "count", "sum", "max", "min",
];
const SHELL_WORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in", "function",
    "return", "exit", "export", "local", "readonly", "echo", "set", "unset", "source", "true", "false", "shift",
];
const PS_WORDS: &[&str] = &[
    "begin", "break", "catch", "class", "continue", "data", "do", "dynamicparam", "else", "elseif", "end", "enum",
    "exit", "filter", "finally", "for", "foreach", "function", "if", "in", "param", "process", "return", "switch",
    "throw", "trap", "try", "until", "using", "while", "-eq", "-ne", "-gt", "-ge", "-lt", "-le", "-like", "-notlike",
    "-match", "-notmatch", "-and", "-or", "-not", "-contains", "-in", "-replace", "-is", "$true", "$false", "$null",
];
const BAT_WORDS: &[&str] = &[
    "echo", "set", "if", "else", "goto", "call", "exit", "for", "in", "do", "not", "exist", "defined", "errorlevel",
    "setlocal", "endlocal", "shift", "pause", "start", "cd", "pushd", "popd", "equ", "neq", "lss", "leq", "gtr", "geq",
    "off", "on",
];
const VB_WORDS: &[&str] = &[
    "dim", "set", "if", "then", "else", "elseif", "end", "sub", "function", "call", "for", "each", "next", "to", "in",
    "do", "loop", "while", "wend", "until", "select", "case", "with", "new", "nothing", "true", "false", "and", "or",
    "not", "on", "error", "resume", "exit", "option", "explicit", "const", "private", "public", "byval", "byref",
];
const NONE: &[&str] = &[];

const fn lang(exts: &'static [&'static str], keywords: &'static [&'static str]) -> Lang {
    Lang {
        exts,
        keywords,
        any_case: false,
        line_comments: &["//"],
        block: Some(("/*", "*/")),
        quotes: b"\"'",
        long_quotes: b"",
        triple: false,
        short_char: false,
        dollar_vars: false,
        flavor: Flavor::Code,
    }
}

const HASH: &[&str] = &["#"];

pub static LANGS: &[Lang] = &[
    lang(&["c", "h", "cpp", "hpp", "cc", "cxx", "hh", "hxx", "ino"], C_WORDS),
    lang(&["cs"], CS_WORDS),
    lang(&["java", "kt", "kts", "scala", "groovy", "gradle"], JAVA_WORDS),
    Lang { long_quotes: b"`", ..lang(&["js", "mjs", "cjs", "jsx", "ts", "tsx", "mts", "cts"], JS_WORDS) },
    Lang { quotes: b"\"", short_char: true, ..lang(&["rs"], RUST_WORDS) },
    Lang { long_quotes: b"`", ..lang(&["go"], GO_WORDS) },
    lang(&["swift", "dart"], SWIFT_WORDS),
    Lang { line_comments: HASH, block: None, triple: true, ..lang(&["py", "pyw", "pyi"], PY_WORDS) },
    Lang { line_comments: HASH, block: Some(("=begin", "=end")), ..lang(&["rb"], RUBY_WORDS) },
    Lang { line_comments: &["//", "#"], dollar_vars: true, ..lang(&["php", "pl", "pm"], PHP_WORDS) },
    Lang { line_comments: &["--"], block: Some(("--[[", "]]")), ..lang(&["lua"], LUA_WORDS) },
    Lang { line_comments: &["--"], any_case: true, quotes: b"'\"", ..lang(&["sql"], SQL_WORDS) },
    Lang { line_comments: HASH, block: None, dollar_vars: true, ..lang(&["sh", "bash", "zsh"], SHELL_WORDS) },
    Lang { line_comments: HASH, block: Some(("<#", "#>")), any_case: true, dollar_vars: true, ..lang(&["ps1", "psm1", "psd1"], PS_WORDS) },
    Lang { line_comments: &["rem ", "::", "@rem "], block: None, any_case: true, quotes: b"\"", ..lang(&["bat", "cmd"], BAT_WORDS) },
    Lang { line_comments: &["'", "rem "], block: None, any_case: true, quotes: b"\"", ..lang(&["vbs", "vba", "bas"], VB_WORDS) },
    Lang { line_comments: &["//"], ..lang(&["css", "scss", "less"], NONE) },
    Lang { flavor: Flavor::Ini, ..lang(&["ini", "cfg", "conf", "toml", "properties", "env", "reg", "inf", "editorconfig", "gitconfig"], NONE) },
    Lang { flavor: Flavor::Yaml, ..lang(&["yaml", "yml"], NONE) },
    Lang { flavor: Flavor::Diff, ..lang(&["diff", "patch"], NONE) },
];

/// Index into [`LANGS`] of the language files with extension `ext` are in.
pub fn for_extension(ext: &str) -> Option<u8> {
    LANGS.iter().position(|l| l.exts.contains(&ext)).map(|i| i as u8)
}

/// True if a language can leave something open at a line's end.
pub fn carries_state(lang: &Lang) -> bool {
    lang.flavor == Flavor::Code && (lang.block.is_some() || !lang.long_quotes.is_empty() || lang.triple)
}

fn ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

fn starts_with_at(b: &[u8], i: usize, pat: &str, any_case: bool) -> bool {
    let p = pat.as_bytes();
    b.len() >= i + p.len() && if any_case { b[i..i + p.len()].eq_ignore_ascii_case(p) } else { &b[i..i + p.len()] == p }
}

/// Coloured byte ranges of `line`; `state` is the state at its start and is left at its end.
pub fn spans(lang: &Lang, line: &str, state: &mut State) -> Vec<(Range<usize>, Color)> {
    match lang.flavor {
        Flavor::Code => code_spans(lang, line, state),
        Flavor::Ini => ini_spans(line),
        Flavor::Yaml => yaml_spans(line),
        Flavor::Diff => diff_spans(line),
    }
}

/// End of a string opened by `q` from `i` (after the quote): the index past its closing
/// quote, or `None` if it runs to the end of the line.
fn string_end(b: &[u8], mut i: usize, q: u8) -> Option<usize> {
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
        } else if b[i] == q {
            return Some(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

fn code_spans(lang: &Lang, line: &str, state: &mut State) -> Vec<(Range<usize>, Color)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // Something left open by the line before.
    match *state {
        State::Comment => {
            let end = lang.block.map(|(_, e)| e).unwrap_or("*/");
            match memchr::memmem::find(b, end.as_bytes()) {
                Some(p) => {
                    i = p + end.len();
                    *state = State::Text;
                }
                None => i = b.len(),
            }
            out.push((0..i, COMMENT));
        }
        State::Value(q) => {
            match string_end(b, 0, q) {
                Some(e) => {
                    i = e;
                    *state = State::Text;
                }
                None => i = b.len(),
            }
            out.push((0..i, STRING));
        }
        State::Triple(q) => {
            let q = [q, q, q];
            match memchr::memmem::find(b, &q) {
                Some(p) => {
                    i = p + 3;
                    *state = State::Text;
                }
                None => i = b.len(),
            }
            out.push((0..i, STRING));
        }
        _ => *state = State::Text,
    }
    // Batch and VBScript comments start a line (after spaces).
    let lead = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    while i < b.len() {
        let c = b[i];
        if let Some(cm) = lang.line_comments.iter().find(|cm| starts_with_at(b, i, cm, lang.any_case)) {
            // "rem" only counts as a whole word at the start of a line.
            let word_like = cm.as_bytes()[0].is_ascii_alphabetic() || cm.starts_with('@');
            if !word_like || i == lead {
                out.push((i..b.len(), COMMENT));
                break;
            }
        }
        if let Some((open, close)) = lang.block {
            if starts_with_at(b, i, open, false) && (open != "=begin" || i == 0) {
                match memchr::memmem::find(&b[i + open.len()..], close.as_bytes()) {
                    Some(p) => {
                        let e = i + open.len() + p + close.len();
                        out.push((i..e, COMMENT));
                        i = e;
                        continue;
                    }
                    None => {
                        out.push((i..b.len(), COMMENT));
                        *state = State::Comment;
                        break;
                    }
                }
            }
        }
        if lang.triple && (c == b'"' || c == b'\'') && b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c) {
            let q = [c, c, c];
            match memchr::memmem::find(&b[i + 3..], &q) {
                Some(p) => {
                    let e = i + 3 + p + 3;
                    out.push((i..e, STRING));
                    i = e;
                }
                None => {
                    out.push((i..b.len(), STRING));
                    *state = State::Triple(c);
                    break;
                }
            }
            continue;
        }
        if lang.long_quotes.contains(&c) {
            match string_end(b, i + 1, c) {
                Some(e) => {
                    out.push((i..e, STRING));
                    i = e;
                    continue;
                }
                None => {
                    out.push((i..b.len(), STRING));
                    *state = State::Value(c);
                    break;
                }
            }
        }
        if lang.quotes.contains(&c) || (lang.short_char && c == b'\'') {
            let e = string_end(b, i + 1, c);
            if lang.short_char && c == b'\'' {
                // 'a', '\n', '\u{1F600}' are characters; 'a alone is a lifetime.
                let one_char = line.cut(i + 1..).chars().next().map_or(0, char::len_utf8);
                let e = if b.get(i + 1) == Some(&b'\\') {
                    e.filter(|&e| e - i <= 12)
                } else {
                    (one_char > 0 && b.get(i + 1 + one_char) == Some(&b'\'')).then_some(i + 2 + one_char)
                };
                match e {
                    Some(e) => {
                        out.push((i..e, STRING));
                        i = e;
                    }
                    None => i += 1,
                }
                continue;
            }
            let e = e.unwrap_or(b.len());
            out.push((i..e, STRING));
            i = e;
            continue;
        }
        if c.is_ascii_digit() && (i == 0 || !ident(b[i - 1])) {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
            out.push((s..i, NUMBER));
            continue;
        }
        if lang.dollar_vars && c == b'$' && b.get(i + 1).is_some_and(|&n| ident(n) || n == b'{') {
            let s = i;
            i += 1;
            while i < b.len() && (ident(b[i]) || matches!(b[i], b'{' | b'}' | b':')) {
                i += 1;
            }
            let word = line.cut(s..i);
            let color = if lang.keywords.iter().any(|k| k.eq_ignore_ascii_case(word)) { LITERAL } else { KEY };
            out.push((s..i, color));
            continue;
        }
        if ident(c) || ((c == b'#' || c == b'-') && b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic())) {
            let s = i;
            i += 1;
            while i < b.len() && ident(b[i]) {
                i += 1;
            }
            if s > 0 && ident(b[s - 1]) {
                continue;
            }
            let word = line.cut(s..i);
            let hit = if lang.any_case {
                lang.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
            } else {
                lang.keywords.contains(&word)
            };
            if hit {
                out.push((s..i, LITERAL));
            }
            continue;
        }
        i += 1;
    }
    out
}

fn comment_at(b: &[u8], i: usize) -> bool {
    matches!(b.get(i), Some(b'#' | b';'))
}

fn ini_spans(line: &str) -> Vec<(Range<usize>, Color)> {
    let b = line.as_bytes();
    let lead = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    if comment_at(b, lead) {
        return vec![(lead..b.len(), COMMENT)];
    }
    if b.get(lead) == Some(&b'[') {
        let end = memchr::memchr(b']', b).map_or(b.len(), |p| p + 1);
        return vec![(lead..end, TAG)];
    }
    let mut out = Vec::new();
    if let Some(eq) = memchr::memchr2(b'=', b':', b) {
        out.push((lead..eq, KEY));
        let v = eq + 1 + b[eq + 1..].iter().take_while(|c| c.is_ascii_whitespace()).count();
        match b.get(v) {
            Some(b'"' | b'\'') => out.push((v..b.len(), STRING)),
            Some(c) if c.is_ascii_digit() || *c == b'-' => out.push((v..b.len(), NUMBER)),
            _ => {
                let rest = line.cut(v..).trim_end();
                if matches!(rest, "true" | "false" | "yes" | "no" | "on" | "off") {
                    out.push((v..v + rest.len(), LITERAL));
                }
            }
        }
    }
    out
}

fn yaml_spans(line: &str) -> Vec<(Range<usize>, Color)> {
    let b = line.as_bytes();
    let lead = b.iter().take_while(|c| c.is_ascii_whitespace() || **c == b'-').count();
    if b.get(lead) == Some(&b'#') {
        return vec![(lead..b.len(), COMMENT)];
    }
    if line.starts_with("---") || line.starts_with("...") {
        return vec![(0..b.len(), MARKUP)];
    }
    let mut out = Vec::new();
    let mut i = lead;
    if let Some(colon) = memchr::memmem::find(&b[lead..], b": ").map(|p| p + lead).or_else(|| line.trim_end().ends_with(':').then(|| line.trim_end().len() - 1)) {
        if !matches!(b.get(lead), Some(b'"' | b'\'')) || b[colon - 1] == b[lead] {
            out.push((lead..colon, KEY));
            i = colon + 1;
        }
    }
    let v = i + b[i.min(b.len())..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    if v < b.len() {
        let rest = line.cut(v..).trim_end();
        let end = match memchr::memmem::find(&b[v..], b" #") {
            Some(p) if !matches!(b[v], b'"' | b'\'') => {
                out.push((v + p + 1..b.len(), COMMENT));
                v + p
            }
            _ => v + rest.len(),
        };
        match b[v] {
            b'"' | b'\'' => out.insert(out.len(), (v..end, STRING)),
            c if c.is_ascii_digit() => out.insert(out.len().saturating_sub(usize::from(end < v + rest.len())), (v..end, NUMBER)),
            _ if matches!(line.cut(v..end).trim(), "true" | "false" | "null" | "~" | "yes" | "no") => {
                out.insert(out.len().saturating_sub(usize::from(end < v + rest.len())), (v..end, LITERAL))
            }
            _ => {}
        }
    }
    out.sort_by_key(|r| r.0.start);
    out
}

/// Diff colours: added lines green, removed red, hunk headers blue.
pub const ADDED: Color = Color::hex(0x22863A);
pub const REMOVED: Color = Color::hex(0xCB2431);

fn diff_spans(line: &str) -> Vec<(Range<usize>, Color)> {
    let n = line.len();
    let color = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") {
        MARKUP
    } else if line.starts_with("@@") {
        LITERAL
    } else if line.starts_with('+') {
        ADDED
    } else if line.starts_with('-') {
        REMOVED
    } else {
        return Vec::new();
    };
    vec![(0..n, color)]
}
