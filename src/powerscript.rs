//! PowerScript lexer, syntax highlighter, structure outline, and folder.

use openidea_plugin::Position;
use openidea_plugin::Range;
use openidea_plugin::syntax::{Fold, FoldKind, Highlight, Symbol, SymbolKind, Token};

/// Fast O(N) build / O(log L) lookup UTF-16 position converter.
/// Replaces `openidea_plugin::text::position`, which scans from byte 0 on every call.
pub(crate) struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub(crate) fn new(src: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self { line_starts }
    }

    pub(crate) fn position(&self, src: &str, byte_offset: usize) -> Position {
        let at = byte_offset.min(src.len());
        let line_idx = match self.line_starts.binary_search(&at) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let slice = &src[line_start..at];
        let character = if slice.is_ascii() {
            slice.len() as u32
        } else {
            slice.chars().map(|c| c.len_utf16() as u32).sum()
        };
        Position::new(line_idx as u32, character)
    }

    pub(crate) fn range(&self, src: &str, start: usize, end: usize) -> Range {
        Range::new(self.position(src, start), self.position(src, end))
    }
}

const BINARY_START: &str = "Start of PowerBuilder Binary Data Section : Do NOT Edit";
const BINARY_END: &str = "End of PowerBuilder Binary Data Section : No Source Expected After This Point";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Ident,
    Directive,
    Number,
    Str,
    Comment,
    DocComment,
    ExportHeader,
    ExportComments,
    BinaryData,
    Enum,
    Op,
    Punct,
    Newline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lexeme {
    pub(crate) kind: Kind,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Lexeme {
    pub(crate) fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }

    pub(crate) fn is_trivia(&self) -> bool {
        matches!(self.kind, Kind::Comment | Kind::DocComment | Kind::Newline)
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'#'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'#' | b'%')
}

pub(crate) const KEYWORDS: &[&str] = &[
    "_debug",
    "alias",
    "and",
    "as",
    "autoinstantiate",
    "by",
    "call",
    "case",
    "catch",
    "choose",
    "close",
    "commit",
    "connect",
    "constant",
    "continue",
    "create",
    "current",
    "cursor",
    "declare",
    "defined",
    "delete",
    "describe",
    "descriptor",
    "destroy",
    "disconnect",
    "distinct",
    "do",
    "dynamic",
    "else",
    "elseif",
    "end",
    "enumerated",
    "event",
    "execute",
    "exit",
    "external",
    "fetch",
    "finally",
    "first",
    "for",
    "forward",
    "from",
    "function",
    "global",
    "goto",
    "group",
    "halt",
    "having",
    "if",
    "immediate",
    "indirect",
    "inner",
    "insert",
    "into",
    "intrinsic",
    "is",
    "join",
    "last",
    "left",
    "library",
    "loop",
    "native",
    "next",
    "not",
    "of",
    "on",
    "open",
    "or",
    "order",
    "outer",
    "post",
    "prepare",
    "prior",
    "private",
    "privateread",
    "privatewrite",
    "procedure",
    "protected",
    "protectedread",
    "protectedwrite",
    "prototypes",
    "public",
    "readonly",
    "ref",
    "return",
    "right",
    "rollback",
    "rpcfunc",
    "select",
    "selectblob",
    "set",
    "shared",
    "static",
    "step",
    "subroutine",
    "system",
    "systemread",
    "systemwrite",
    "then",
    "throw",
    "throws",
    "to",
    "trigger",
    "try",
    "type",
    "union",
    "until",
    "update",
    "updateblob",
    "using",
    "values",
    "variables",
    "where",
    "while",
    "with",
    "within",
];

pub(crate) const PRIMITIVE_TYPES: &[&str] = &[
    "any",
    "blob",
    "boolean",
    "byte",
    "char",
    "character",
    "date",
    "datetime",
    "dec",
    "decimal",
    "double",
    "int",
    "integer",
    "long",
    "longlong",
    "longptr",
    "real",
    "string",
    "time",
    "uint",
    "ulong",
    "unsignedint",
    "unsignedinteger",
    "unsignedlong",
];

pub(crate) fn is_keyword(lower: &str) -> bool {
    KEYWORDS.binary_search(&lower).is_ok()
}

pub(crate) fn is_primitive_type(lower: &str) -> bool {
    PRIMITIVE_TYPES.binary_search(&lower).is_ok()
}

fn is_atom(lower: &str) -> bool {
    matches!(lower, "true" | "false" | "null")
}

fn is_self_var(lower: &str) -> bool {
    matches!(lower, "this" | "parent" | "super")
}

fn is_access_modifier(lower: &str) -> bool {
    matches!(lower, "public" | "private" | "protected")
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'~' {
            // PowerBuilder escape (~", ~', ~n, ~r, ~t, ~~, etc.)
            i += 2;
            continue;
        }
        if b == b'&' {
            // Line continuation inside string literal
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
        }
        if b == quote {
            return i + 1;
        }
        if b == b'\n' || b == b'\r' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    // Check date literal YYYY-MM-DD
    if bytes.len() >= start + 10
        && bytes[start..start + 4].iter().all(u8::is_ascii_digit)
        && bytes[start + 4] == b'-'
        && bytes[start + 5..start + 7].iter().all(u8::is_ascii_digit)
        && bytes[start + 7] == b'-'
        && bytes[start + 8..start + 10].iter().all(u8::is_ascii_digit)
    {
        return start + 10;
    }
    // Check time literal HH:MM:SS(.ffffff)?
    if bytes.len() >= start + 8
        && bytes[start..start + 2].iter().all(u8::is_ascii_digit)
        && bytes[start + 2] == b':'
        && bytes[start + 3..start + 5].iter().all(u8::is_ascii_digit)
        && bytes[start + 5] == b':'
        && bytes[start + 6..start + 8].iter().all(u8::is_ascii_digit)
    {
        i = start + 8;
        if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        return i;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            i = j;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

pub(crate) fn lex(text: &str) -> Vec<Lexeme> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        let start = i;

        if b == b'\n' {
            i += 1;
            out.push(Lexeme { kind: Kind::Newline, start, end: i });
            continue;
        }
        if b == b'\r' {
            i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            out.push(Lexeme { kind: Kind::Newline, start, end: i });
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\x0c' || b == b'\x0b' {
            i += 1;
            continue;
        }

        // Export header lines: $PBExportHeader$, HA$PBExportHeader$, $PBExportComments$
        if (bytes[i..].starts_with(b"$PBExportHeader$")
            || bytes[i..].starts_with(b"HA$PBExportHeader$"))
            && at_line_start(bytes, i)
        {
            let tag_len = if bytes[i] == b'H' { 18 } else { 16 };
            i += tag_len;
            out.push(Lexeme { kind: Kind::ExportHeader, start, end: i });
            continue;
        }
        if bytes[i..].starts_with(b"$PBExportComments$") && at_line_start(bytes, i) {
            let tag_end = i + 18;
            out.push(Lexeme { kind: Kind::ExportHeader, start, end: tag_end });
            let line_end = text[tag_end..].find('\n').map_or(bytes.len(), |n| tag_end + n);
            if line_end > tag_end {
                out.push(Lexeme { kind: Kind::ExportComments, start: tag_end, end: line_end });
            }
            i = line_end;
            continue;
        }

        // Binary data section
        if at_line_start(bytes, i) && bytes[i..].starts_with(BINARY_START.as_bytes()) {
            let end = text[i..]
                .find(BINARY_END)
                .map_or(bytes.len(), |n| i + n + BINARY_END.len());
            out.push(Lexeme { kind: Kind::BinaryData, start, end });
            i = end;
            continue;
        }

        // Comments
        if bytes[i..].starts_with(b"//") {
            let end = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
            let doc = bytes[i..].starts_with(b"///") && !bytes[i..].starts_with(b"////");
            i = end;
            out.push(Lexeme {
                kind: if doc { Kind::DocComment } else { Kind::Comment },
                start,
                end,
            });
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            let end = text[i + 2..].find("*/").map_or(bytes.len(), |n| i + 2 + n + 2);
            let doc = bytes[i..].starts_with(b"/**") && !bytes[i..].starts_with(b"/**/");
            i = end;
            out.push(Lexeme {
                kind: if doc { Kind::DocComment } else { Kind::Comment },
                start,
                end,
            });
            continue;
        }

        // Conditional compilation directive: #if, #elseif, #else, #end
        if b == b'#' && at_line_start(bytes, i) {
            let mut j = i + 1;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            let word_start = j;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j > word_start {
                let word = text[word_start..j].to_ascii_lowercase();
                if matches!(word.as_str(), "if" | "elseif" | "else" | "end") {
                    i = j;
                    out.push(Lexeme { kind: Kind::Directive, start, end: i });
                    continue;
                }
            }
        }

        // Strings
        if b == b'"' || b == b'\'' {
            i = string_end(bytes, i);
            out.push(Lexeme { kind: Kind::Str, start, end: i });
            continue;
        }

        // Numbers (including .5 decimals)
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            i = number_end(bytes, i);
            out.push(Lexeme { kind: Kind::Number, start, end: i });
            continue;
        }

        // Identifiers and enumerations (ident!)
        if is_ident_start(b) {
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            if bytes.get(i) == Some(&b'!') {
                i += 1;
                out.push(Lexeme { kind: Kind::Enum, start, end: i });
            } else {
                out.push(Lexeme { kind: Kind::Ident, start, end: i });
            }
            continue;
        }

        // Punctuation
        if b"(){}[];,.".contains(&b) {
            i += 1;
            out.push(Lexeme { kind: Kind::Punct, start, end: i });
            continue;
        }

        // Multi-char operators
        if bytes[i..].starts_with(b"::")
            || bytes[i..].starts_with(b"<>")
            || bytes[i..].starts_with(b"<=")
            || bytes[i..].starts_with(b">=")
            || bytes[i..].starts_with(b"+=")
            || bytes[i..].starts_with(b"-=")
            || bytes[i..].starts_with(b"*=")
            || bytes[i..].starts_with(b"/=")
            || bytes[i..].starts_with(b"^=")
            || bytes[i..].starts_with(b"++")
            || bytes[i..].starts_with(b"--")
        {
            i += 2;
            out.push(Lexeme { kind: Kind::Op, start, end: i });
            continue;
        }

        // Single-char operators
        if b"+-*/%=!<>&|^~?:`@".contains(&b) {
            i += 1;
            out.push(Lexeme { kind: Kind::Op, start, end: i });
            continue;
        }

        // Skip any other UTF-8 character safely
        let ch = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch;
    }

    out
}

fn at_line_start(bytes: &[u8], pos: usize) -> bool {
    let mut i = pos;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'\n' | b'\r' => return true,
            b' ' | b'\t' => continue,
            _ => return false,
        }
    }
    true
}

pub(crate) fn next_sig(lexemes: &[Lexeme], mut idx: usize) -> Option<usize> {
    while idx < lexemes.len() {
        if !lexemes[idx].is_trivia() {
            return Some(idx);
        }
        idx += 1;
    }
    None
}

pub(crate) fn prev_sig(lexemes: &[Lexeme], mut idx: usize) -> Option<usize> {
    while idx > 0 {
        idx -= 1;
        if !lexemes[idx].is_trivia() {
            return Some(idx);
        }
    }
    None
}

pub(crate) fn prev_on_line(lexemes: &[Lexeme], mut idx: usize) -> Option<usize> {
    while idx > 0 {
        idx -= 1;
        match lexemes[idx].kind {
            Kind::Newline => return None,
            Kind::Comment | Kind::DocComment => continue,
            _ => return Some(idx),
        }
    }
    None
}

fn push_string_tokens(out: &mut Vec<Token>, text: &str, start: usize, end: usize) {
    let bytes = text.as_bytes();
    let mut seg_start = start;
    let mut i = start + 1;
    let limit = if end > start && (bytes[end - 1] == bytes[start]) && end - start >= 2 {
        end - 1
    } else {
        end
    };

    while i < limit {
        if bytes[i] == b'~' && i + 1 < limit {
            if i > seg_start {
                out.push(Token { range: seg_start..i, kind: Highlight::String });
            }
            out.push(Token { range: i..i + 2, kind: Highlight::Escape });
            i += 2;
            seg_start = i;
            continue;
        }
        i += 1;
    }
    if end > seg_start {
        out.push(Token { range: seg_start..end, kind: Highlight::String });
    }
}

pub fn highlights(text: &str) -> Vec<Token> {
    let lexemes = lex(text);
    let mut out = Vec::with_capacity(lexemes.len());

    for (idx, lx) in lexemes.iter().enumerate() {
        let range = lx.start..lx.end;
        match lx.kind {
            Kind::Newline => {}
            Kind::Comment | Kind::ExportComments | Kind::BinaryData => {
                out.push(Token { range, kind: Highlight::Comment });
            }
            Kind::DocComment => out.push(Token { range, kind: Highlight::DocComment }),
            Kind::ExportHeader => out.push(Token { range, kind: Highlight::Attribute }),
            Kind::Directive => out.push(Token { range, kind: Highlight::Macro }),
            Kind::Number => out.push(Token { range, kind: Highlight::Number }),
            Kind::Enum => out.push(Token { range, kind: Highlight::Constant }),
            Kind::Str => push_string_tokens(&mut out, text, lx.start, lx.end),
            Kind::Punct => out.push(Token { range, kind: Highlight::Punctuation }),
            Kind::Op => out.push(Token { range, kind: Highlight::Operator }),
            Kind::Ident => {
                let raw = lx.text(text);
                let lower = raw.to_ascii_lowercase();
                let prev = prev_sig(&lexemes, idx);
                let next = next_sig(&lexemes, idx + 1);
                let prev_text = prev.map(|p| lexemes[p].text(text).to_ascii_lowercase());
                let next_text = next.map(|n| lexemes[n].text(text));

                // Host/bind variable after `:` or `@` (not `::`)
                if matches!(prev_text.as_deref(), Some(":") | Some("@"))
                    && prev.is_some_and(|p| lexemes[p].end == lx.start)
                {
                    out.push(Token { range, kind: Highlight::Variable });
                    continue;
                }

                // Event id like pbm_clicked
                if lower.starts_with("pbm_") {
                    out.push(Token { range, kind: Highlight::Constant });
                    continue;
                }

                // Label at line start: `label:` (unless access modifier like `public:`)
                if prev_on_line(&lexemes, idx).is_none()
                    && next_text == Some(":")
                    && !is_access_modifier(&lower)
                    && !is_keyword(&lower)
                {
                    out.push(Token { range, kind: Highlight::Label });
                    continue;
                }

                // Method / function / event declaration name
                if matches!(
                    prev_text.as_deref(),
                    Some("subroutine") | Some("event") | Some("on")
                ) && !is_keyword(&lower)
                {
                    out.push(Token { range, kind: Highlight::Function });
                    continue;
                }

                // Type declaration: `type Name from Ancestor`
                if matches!(prev_text.as_deref(), Some("type") | Some("from"))
                    && !is_keyword(&lower)
                    && lower != "variables"
                    && lower != "prototypes"
                {
                    out.push(Token { range, kind: Highlight::Type });
                    continue;
                }

                // Keyword / type / atom / self
                if is_atom(&lower) {
                    out.push(Token { range, kind: Highlight::Atom });
                } else if is_self_var(&lower) {
                    out.push(Token { range, kind: Highlight::SelfVariable });
                } else if is_primitive_type(&lower) {
                    out.push(Token { range, kind: Highlight::Type });
                } else if is_keyword(&lower) {
                    out.push(Token { range, kind: Highlight::Keyword });
                } else if next_text == Some("(") {
                    // Check if previous token on line is a type (i.e. `function string foo(`)
                    let is_func_decl = prev.is_some_and(|p| {
                        prev_sig(&lexemes, p).is_some_and(|pp| {
                            lexemes[pp].text(text).eq_ignore_ascii_case("function")
                        })
                    });
                    out.push(Token {
                        range,
                        kind: if is_func_decl {
                            Highlight::Function
                        } else {
                            Highlight::FunctionCall
                        },
                    });
                } else if prev_text.as_deref() == Some(".") {
                    out.push(Token { range, kind: Highlight::Property });
                } else {
                    out.push(Token { range, kind: Highlight::Variable });
                }
            }
        }
    }

    out
}

pub(crate) fn starts_sql_statement(lexemes: &[Lexeme], text: &str, idx: usize, lower: &str) -> bool {
    let is_sql_kw = matches!(
        lower,
        "select"
            | "selectblob"
            | "insert"
            | "update"
            | "updateblob"
            | "delete"
            | "declare"
            | "describe"
            | "execute"
            | "fetch"
            | "prepare"
            | "commit"
            | "rollback"
            | "connect"
            | "disconnect"
    );
    if !is_sql_kw {
        return false;
    }
    // Exclude method calls or property accesses (e.g. `update()`, `delete.x`).
    !matches!(
        next_sig(lexemes, idx + 1).map(|n| lexemes[n].text(text)),
        Some("(") | Some(".") | Some("=")
    )
}

pub fn outline(text: &str) -> Vec<Symbol> {
    let lexemes = lex(text);
    let mut symbols = Vec::new();
    let mut current_type: Option<usize> = None;
    let mut in_forward = false;
    let mut in_prototypes = false;
    let mut in_type_body = false;
    let mut in_sql = false;

    for (idx, lx) in lexemes.iter().enumerate() {
        if lx.kind == Kind::Punct && lx.text(text) == ";" {
            in_sql = false;
            continue;
        }
        if lx.kind != Kind::Ident {
            continue;
        }
        let lower = lx.text(text).to_ascii_lowercase();
        let prev_line = prev_on_line(&lexemes, idx).map(|p| lexemes[p].text(text).to_ascii_lowercase());
        let next_lower = next_sig(&lexemes, idx + 1).map(|n| lexemes[n].text(text).to_ascii_lowercase());

        if in_sql {
            continue;
        }
        if prev_line.is_none() && starts_sql_statement(&lexemes, text, idx, &lower) {
            in_sql = true;
            continue;
        }

        // Track block sections to skip forward declarations and prototypes
        if lower == "end" {
            match next_lower.as_deref() {
                Some("forward") => in_forward = false,
                Some("prototypes") => in_prototypes = false,
                Some("type") => in_type_body = false,
                _ => {}
            }
            continue;
        }
        if prev_line.as_deref() == Some("end") {
            continue;
        }
        if lower == "forward" && prev_line.is_none() {
            if next_lower.as_deref() == Some("prototypes") {
                in_prototypes = true;
            } else {
                in_forward = true;
            }
            continue;
        }
        if lower == "type" && next_lower.as_deref() == Some("prototypes") {
            in_prototypes = true;
            continue;
        }

        // `type <Name> from <Ancestor>` (skip `forward` declarations, `type variables`, `type prototypes`)
        if lower == "type" {
            if let Some(name_idx) = next_sig(&lexemes, idx + 1)
                && let Some(from_idx) = next_sig(&lexemes, name_idx + 1)
                && lexemes[name_idx].kind == Kind::Ident
                && lexemes[from_idx].text(text).eq_ignore_ascii_case("from")
            {
                in_type_body = true;
                if in_forward {
                    continue;
                }
                let name_lx = lexemes[name_idx];
                let anc_idx = next_sig(&lexemes, from_idx + 1);
                let ancestor = anc_idx.map(|a| lexemes[a].text(text).to_string());
                let kind = if ancestor
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case("structure"))
                {
                    SymbolKind::Struct
                } else {
                    SymbolKind::Class
                };
                let sym_idx = symbols.len();
                let end = anc_idx.map_or(name_lx.end, |a| lexemes[a].end);
                symbols.push(Symbol {
                    name: name_lx.text(text).to_string(),
                    detail: ancestor.map(|a| format!("from {a}")),
                    kind,
                    range: lx.start..end,
                    name_range: name_lx.start..name_lx.end,
                    parent: None,
                });
                current_type = Some(sym_idx);
            }
            continue;
        }

        // Skip function/subroutine/event declarations inside forward, prototype, or type-header bodies
        if in_forward || in_prototypes || in_type_body {
            continue;
        }

        // Only match declaration keywords at start of line or after modifiers (public/private/protected/global)
        let at_decl_pos = matches!(
            prev_line.as_deref(),
            None | Some("public") | Some("private") | Some("protected") | Some("global")
        );
        if !at_decl_pos {
            continue;
        }

        if lower == "function" {
            // `function <ret_type> <name>(`
            if let Some(ret_idx) = next_sig(&lexemes, idx + 1)
                && let Some(name_idx) = next_sig(&lexemes, ret_idx + 1)
                && let Some(paren_idx) = next_sig(&lexemes, name_idx + 1)
                && lexemes[name_idx].kind == Kind::Ident
                && lexemes[paren_idx].text(text) == "("
                && !is_forward_prototype(&lexemes, text, idx)
            {
                let name_lx = lexemes[name_idx];
                symbols.push(Symbol {
                    name: name_lx.text(text).to_string(),
                    detail: Some(lexemes[ret_idx].text(text).to_string()),
                    kind: if current_type.is_some() {
                        SymbolKind::Method
                    } else {
                        SymbolKind::Function
                    },
                    range: lx.start..lexemes[paren_idx].end,
                    name_range: name_lx.start..name_lx.end,
                    parent: current_type,
                });
            }
        } else if lower == "subroutine" {
            // `subroutine <name>(`
            if let Some(name_idx) = next_sig(&lexemes, idx + 1)
                && let Some(paren_idx) = next_sig(&lexemes, name_idx + 1)
                && lexemes[name_idx].kind == Kind::Ident
                && lexemes[paren_idx].text(text) == "("
            {
                let name_lx = lexemes[name_idx];
                symbols.push(Symbol {
                    name: name_lx.text(text).to_string(),
                    detail: None,
                    kind: if current_type.is_some() {
                        SymbolKind::Method
                    } else {
                        SymbolKind::Function
                    },
                    range: lx.start..lexemes[paren_idx].end,
                    name_range: name_lx.start..name_lx.end,
                    parent: current_type,
                });
            }
        } else if lower == "event" {
            // `event [type <ret>] [<control>::]<name>`
            let Some(mut cur) = next_sig(&lexemes, idx + 1) else {
                continue;
            };
            let mut detail = None;
            if lexemes[cur].text(text).eq_ignore_ascii_case("type") {
                let Some(ret_idx) = next_sig(&lexemes, cur + 1) else {
                    continue;
                };
                detail = Some(lexemes[ret_idx].text(text).to_string());
                let Some(name_idx) = next_sig(&lexemes, ret_idx + 1) else {
                    continue;
                };
                cur = name_idx;
            }
            if let Some(sep_idx) = next_sig(&lexemes, cur + 1)
                && lexemes[sep_idx].text(text) == "::"
                && let Some(ev_idx) = next_sig(&lexemes, sep_idx + 1)
                && lexemes[ev_idx].kind == Kind::Ident
            {
                let ctrl = lexemes[cur].text(text);
                detail = Some(match detail {
                    Some(ret) => format!("{ctrl} ({ret})"),
                    None => ctrl.to_string(),
                });
                cur = ev_idx;
            }
            if lexemes[cur].kind == Kind::Ident && !is_keyword(&lexemes[cur].text(text).to_ascii_lowercase()) {
                let name_lx = lexemes[cur];
                symbols.push(Symbol {
                    name: name_lx.text(text).to_string(),
                    detail,
                    kind: SymbolKind::Event,
                    range: lx.start..name_lx.end,
                    name_range: name_lx.start..name_lx.end,
                    parent: current_type,
                });
            }
        } else if lower == "on" && prev_line.is_none() {
            // `on [class.]<event>`
            let Some(first) = next_sig(&lexemes, idx + 1) else {
                continue;
            };
            let mut name_lx = lexemes[first];
            if let Some(dot) = next_sig(&lexemes, first + 1)
                && lexemes[dot].text(text) == "."
                && let Some(second) = next_sig(&lexemes, dot + 1)
            {
                name_lx = lexemes[second];
            }
            if name_lx.kind == Kind::Ident {
                symbols.push(Symbol {
                    name: name_lx.text(text).to_string(),
                    detail: Some("on".to_string()),
                    kind: SymbolKind::Event,
                    range: lx.start..name_lx.end,
                    name_range: name_lx.start..name_lx.end,
                    parent: current_type,
                });
            }
        }
    }

    symbols
}

fn is_forward_prototype(lexemes: &[Lexeme], text: &str, idx: usize) -> bool {
    let mut i = idx;
    while i < lexemes.len() && lexemes[i].kind != Kind::Newline {
        if lexemes[i].kind == Kind::Ident && lexemes[i].text(text).eq_ignore_ascii_case("library") {
            return true;
        }
        i += 1;
    }
    false
}

fn line_of(line_starts: &[usize], offset: usize) -> u32 {
    match line_starts.binary_search(&offset) {
        Ok(i) => i as u32,
        Err(i) => i.saturating_sub(1) as u32,
    }
}

pub fn folding(text: &str) -> Vec<Fold> {
    let lexemes = lex(text);
    let mut line_starts = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }

    let mut folds = Vec::new();
    let mut stack: Vec<(&'static str, u32)> = Vec::new();
    let mut in_prototypes = false;
    let mut in_type_body = false;
    let mut in_sql = false;

    for (idx, lx) in lexemes.iter().enumerate() {
        let start_line = line_of(&line_starts, lx.start);
        match lx.kind {
            Kind::Punct if lx.text(text) == ";" => {
                in_sql = false;
            }
            Kind::Comment | Kind::DocComment | Kind::BinaryData => {
                let end_line = line_of(&line_starts, lx.end.saturating_sub(1));
                if end_line > start_line {
                    folds.push(Fold {
                        start_line,
                        end_line,
                        kind: if lx.kind == Kind::BinaryData {
                            FoldKind::Region
                        } else {
                            FoldKind::Comment
                        },
                    });
                }
            }
            Kind::Directive => {
                let dir = lx.text(text).to_ascii_lowercase();
                if dir.ends_with("if") {
                    stack.push(("directive", start_line));
                } else if dir.ends_with("end") {
                    pop_fold(&mut stack, &mut folds, "directive", start_line);
                }
            }
            Kind::Ident => {
                if in_sql {
                    continue;
                }
                let lower = lx.text(text).to_ascii_lowercase();
                let prev = prev_on_line(&lexemes, idx).map(|p| lexemes[p].text(text).to_ascii_lowercase());
                let next = next_sig(&lexemes, idx + 1).map(|n| lexemes[n].text(text).to_ascii_lowercase());

                let at_stmt_start = matches!(prev.as_deref(), None | Some(";"));

                if at_stmt_start && starts_sql_statement(&lexemes, text, idx, &lower) {
                    in_sql = true;
                    continue;
                }

                // Close blocks on `end <kind>`
                if lower == "end" {
                    match next.as_deref() {
                        Some("forward") => pop_fold(&mut stack, &mut folds, "forward", start_line),
                        Some("type") => {
                            in_type_body = false;
                            pop_fold(&mut stack, &mut folds, "type", start_line);
                        }
                        Some("variables") => pop_fold(&mut stack, &mut folds, "variables", start_line),
                        Some("prototypes") => {
                            in_prototypes = false;
                            pop_fold(&mut stack, &mut folds, "prototypes", start_line);
                        }
                        Some("function") => pop_fold(&mut stack, &mut folds, "function", start_line),
                        Some("subroutine") => pop_fold(&mut stack, &mut folds, "subroutine", start_line),
                        Some("event") => pop_fold(&mut stack, &mut folds, "event", start_line),
                        Some("on") => pop_fold(&mut stack, &mut folds, "on", start_line),
                        Some("if") => pop_fold(&mut stack, &mut folds, "if", start_line),
                        Some("choose") => pop_fold(&mut stack, &mut folds, "choose", start_line),
                        Some("for") => pop_fold(&mut stack, &mut folds, "for", start_line),
                        Some("try") => pop_fold(&mut stack, &mut folds, "try", start_line),
                        _ => {}
                    }
                    continue;
                }

                if prev.as_deref() == Some("end") {
                    continue;
                }

                match lower.as_str() {
                    "forward" if at_stmt_start => {
                        let key = if next.as_deref() == Some("prototypes") {
                            in_prototypes = true;
                            "prototypes"
                        } else {
                            "forward"
                        };
                        stack.push((key, start_line));
                    }
                    "type" if matches!(prev.as_deref(), None | Some(";") | Some("global")) => {
                        let key = match next.as_deref() {
                            Some("variables") => "variables",
                            Some("prototypes") => {
                                in_prototypes = true;
                                "prototypes"
                            }
                            _ => {
                                if next_sig(&lexemes, idx + 1)
                                    .and_then(|n| next_sig(&lexemes, n + 1))
                                    .is_some_and(|f| lexemes[f].text(text).eq_ignore_ascii_case("from"))
                                {
                                    in_type_body = true;
                                    "type"
                                } else {
                                    continue;
                                }
                            }
                        };
                        stack.push((key, start_line));
                    }
                    "variables" if matches!(prev.as_deref(), Some("global") | Some("shared")) => {
                        stack.push(("variables", start_line));
                    }
                    "function"
                        if !in_prototypes
                            && !in_type_body
                            && matches!(
                                prev.as_deref(),
                                None | Some(";") | Some("public") | Some("private") | Some("protected") | Some("global")
                            ) =>
                    {
                        stack.push(("function", start_line));
                    }
                    "subroutine"
                        if !in_prototypes
                            && !in_type_body
                            && matches!(
                                prev.as_deref(),
                                None | Some(";") | Some("public") | Some("private") | Some("protected") | Some("global")
                            ) =>
                    {
                        stack.push(("subroutine", start_line));
                    }
                    "event"
                        if !in_prototypes
                            && !in_type_body
                            && at_stmt_start
                            && !stack.iter().any(|(k, _)| matches!(*k, "function" | "subroutine" | "event" | "on")) =>
                    {
                        stack.push(("event", start_line));
                    }
                    "on" if !in_prototypes
                        && !in_type_body
                        && at_stmt_start
                        && !stack.iter().any(|(k, _)| matches!(*k, "function" | "subroutine" | "event" | "on")) =>
                    {
                        stack.push(("on", start_line));
                    }
                    "choose" if at_stmt_start && next.as_deref() == Some("case") => {
                        stack.push(("choose", start_line));
                    }
                    "if" if at_stmt_start => {
                        // Only fold multi-line `if ... then` (where nothing follows `then` on the same line)
                        if is_multiline_if(&lexemes, text, idx) {
                            stack.push(("if", start_line));
                        }
                    }
                    "do" if at_stmt_start => stack.push(("do", start_line)),
                    "loop" if at_stmt_start => pop_fold(&mut stack, &mut folds, "do", start_line),
                    "for" if at_stmt_start => stack.push(("for", start_line)),
                    "next" if at_stmt_start => pop_fold(&mut stack, &mut folds, "for", start_line),
                    "try" if at_stmt_start => stack.push(("try", start_line)),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    folds
}

pub(crate) fn is_multiline_if(lexemes: &[Lexeme], text: &str, if_idx: usize) -> bool {
    let mut i = if_idx + 1;
    let mut saw_continuation = false;
    while i < lexemes.len() {
        let lx = lexemes[i];
        match lx.kind {
            Kind::Comment | Kind::DocComment => {
                i += 1;
                continue;
            }
            Kind::Newline => {
                if saw_continuation {
                    saw_continuation = false;
                    i += 1;
                    continue;
                }
                return true;
            }
            Kind::Op if lx.text(text) == "&" => {
                saw_continuation = true;
                i += 1;
                continue;
            }
            Kind::Ident if lx.text(text).eq_ignore_ascii_case("then") => {
                let mut j = i + 1;
                while j < lexemes.len() && matches!(lexemes[j].kind, Kind::Comment | Kind::DocComment) {
                    j += 1;
                }
                return j >= lexemes.len() || lexemes[j].kind == Kind::Newline;
            }
            _ => {
                saw_continuation = false;
                i += 1;
            }
        }
    }
    true
}

fn pop_fold(stack: &mut Vec<(&'static str, u32)>, folds: &mut Vec<Fold>, key: &str, end_line: u32) {
    if let Some(pos) = stack.iter().rposition(|(k, _)| *k == key) {
        let (_, start_line) = stack.remove(pos);
        if end_line > start_line {
            folds.push(Fold { start_line, end_line, kind: FoldKind::Region });
        }
    }
}
