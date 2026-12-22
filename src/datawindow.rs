//! DataWindow (`.srd`) lexer, syntax highlighter, structure outline, and folder.
//!
//! Modeled after `pb-shrugged/tree-sitter-datawindow/grammars/datawindow_syntax/grammar.js`.

use openidea_plugin::syntax::{Fold, FoldKind, Highlight, Symbol, SymbolKind, Token, bracket_folds};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ident,
    Number,
    Str,
    Comment,
    DocComment,
    ExportHeader,
    ExportComments,
    Op,
    Punct,
    Newline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lexeme {
    kind: Kind,
    start: usize,
    end: usize,
}

impl Lexeme {
    fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }

    fn is_trivia(&self) -> bool {
        matches!(self.kind, Kind::Comment | Kind::DocComment | Kind::Newline)
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'$' | b'#' | b'%')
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

fn string_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' || b == b'~' {
            i += 2;
            continue;
        }
        if b == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    // Date literal YYYY-MM-DD
    if bytes.len() >= start + 10
        && bytes[start..start + 4].iter().all(u8::is_ascii_digit)
        && bytes[start + 4] == b'-'
        && bytes[start + 5..start + 7].iter().all(u8::is_ascii_digit)
        && bytes[start + 7] == b'-'
        && bytes[start + 8..start + 10].iter().all(u8::is_ascii_digit)
    {
        return start + 10;
    }
    // Time literal HH:MM:SS(.ffffff)?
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

fn lex(text: &str) -> Vec<Lexeme> {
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

        // Export header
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

        // Strings
        if b == b'"' || b == b'\'' {
            i = string_end(bytes, i);
            out.push(Lexeme { kind: Kind::Str, start, end: i });
            continue;
        }

        // Numbers
        if b.is_ascii_digit() || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            i = number_end(bytes, i);
            out.push(Lexeme { kind: Kind::Number, start, end: i });
            continue;
        }

        // Identifiers
        if is_ident_start(b) {
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            out.push(Lexeme { kind: Kind::Ident, start, end: i });
            continue;
        }

        if b"(),.;".contains(&b) {
            i += 1;
            out.push(Lexeme { kind: Kind::Punct, start, end: i });
            continue;
        }
        if b"=-+*/<>".contains(&b) {
            i += 1;
            out.push(Lexeme { kind: Kind::Op, start, end: i });
            continue;
        }

        let ch = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch;
    }

    out
}

fn next_sig(lexemes: &[Lexeme], mut idx: usize) -> Option<usize> {
    while idx < lexemes.len() {
        if !lexemes[idx].is_trivia() {
            return Some(idx);
        }
        idx += 1;
    }
    None
}

fn prev_on_line(lexemes: &[Lexeme], mut idx: usize) -> Option<usize> {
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

pub fn highlights(text: &str) -> Vec<Token> {
    let lexemes = lex(text);
    let mut out = Vec::with_capacity(lexemes.len());

    for (idx, lx) in lexemes.iter().enumerate() {
        let range = lx.start..lx.end;
        match lx.kind {
            Kind::Newline => {}
            Kind::Comment | Kind::ExportComments => out.push(Token { range, kind: Highlight::Comment }),
            Kind::DocComment => out.push(Token { range, kind: Highlight::DocComment }),
            Kind::ExportHeader => out.push(Token { range, kind: Highlight::Attribute }),
            Kind::Number => out.push(Token { range, kind: Highlight::Number }),
            Kind::Str => out.push(Token { range, kind: Highlight::String }),
            Kind::Op => out.push(Token { range, kind: Highlight::Operator }),
            Kind::Punct => out.push(Token { range, kind: Highlight::Punctuation }),
            Kind::Ident => {
                let lower = lx.text(text).to_ascii_lowercase();
                let next_text = next_sig(&lexemes, idx + 1).map(|n| lexemes[n].text(text));
                let prev_line_text = prev_on_line(&lexemes, idx).map(|p| lexemes[p].text(text));

                if lower == "release" && matches!(prev_line_text, None | Some(";")) {
                    out.push(Token { range, kind: Highlight::Keyword });
                } else if matches!(lower.as_str(), "true" | "false") {
                    out.push(Token { range, kind: Highlight::Atom });
                } else if next_text == Some("(") {
                    out.push(Token { range, kind: Highlight::Function });
                } else if next_text == Some("=") || next_text == Some(".") {
                    out.push(Token { range, kind: Highlight::Property });
                } else {
                    out.push(Token { range, kind: Highlight::Constant });
                }
            }
        }
    }

    out
}

pub fn outline(text: &str) -> Vec<Symbol> {
    let lexemes = lex(text);
    let mut symbols = Vec::new();
    let mut depth = 0usize;

    for (idx, lx) in lexemes.iter().enumerate() {
        match lx.kind {
            Kind::Punct if lx.text(text) == "(" => depth += 1,
            Kind::Punct if lx.text(text) == ")" => depth = depth.saturating_sub(1),
            Kind::Ident if depth == 0 => {
                if let Some(n) = next_sig(&lexemes, idx + 1)
                    && lexemes[n].text(text) == "("
                {
                    let name = lx.text(text).to_string();
                    symbols.push(Symbol {
                        name,
                        detail: None,
                        kind: SymbolKind::Struct,
                        range: lx.start..lexemes[n].end,
                        name_range: lx.start..lx.end,
                        parent: None,
                    });
                }
            }
            _ => {}
        }
    }

    symbols
}

pub fn folding(text: &str) -> Vec<Fold> {
    let lexemes = lex(text);
    let mut skip = Vec::new();
    let mut line_starts = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let line_of = |offset: usize| match line_starts.binary_search(&offset) {
        Ok(i) => i as u32,
        Err(i) => i.saturating_sub(1) as u32,
    };

    let mut folds = Vec::new();
    for lx in &lexemes {
        if matches!(lx.kind, Kind::Str | Kind::Comment | Kind::DocComment) {
            skip.push(lx.start..lx.end);
        }
        if matches!(lx.kind, Kind::Comment | Kind::DocComment) {
            let start_line = line_of(lx.start);
            let end_line = line_of(lx.end.saturating_sub(1));
            if end_line > start_line {
                folds.push(Fold { start_line, end_line, kind: FoldKind::Comment });
            }
        }
    }
    folds.extend(bracket_folds(text, b'(', b')', &skip));
    folds
}
