//! In-process LSP-like features for PowerScript running inside the OpenIDEA
//! WebAssembly component (no external runtime or `process:` capability needed):
//! - Diagnostics while typing (unterminated comments/strings, unmatched blocks)
//! - Hover documentation (declared symbols with signatures & doc comments, types, keywords)
//! - Go to Definition (same-file types, functions, subroutines, events, variables)
//! - Completion (document symbols, PowerScript keywords, primitive types, built-ins, snippets)

use crate::powerscript::{
    self, Kind, Lexeme, LineIndex, KEYWORDS, PRIMITIVE_TYPES, is_keyword, is_multiline_if,
    is_primitive_type, next_sig, outline, prev_on_line, starts_sql_statement,
};
use openidea_plugin::hover::Hover;
use openidea_plugin::providers::{CompletionItem, CompletionKind, Document};
use openidea_plugin::syntax::SymbolKind;
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, text};

fn byte_range_to_lsp(src: &str, start: usize, end: usize) -> Range {
    Range::new(text::position(src, start), text::position(src, end))
}

fn word_at(src: &str, pos: Position) -> Option<(String, Range)> {
    let offset = text::offset(src, pos)?;
    let bytes = src.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'#' | b'%');

    let mut start = offset;
    while start > 0 && is_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < bytes.len() && is_word(bytes[end]) {
        end += 1;
    }
    if start == end {
        return None;
    }
    Some((src[start..end].to_string(), byte_range_to_lsp(src, start, end)))
}

#[derive(Clone, Debug)]
struct VarDecl {
    name: String,
    var_type: String,
    name_start: usize,
    name_end: usize,
    line_text: String,
}

fn line_slice(src: &str, offset: usize) -> &str {
    let start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let end = src[offset..].find('\n').map_or(src.len(), |i| offset + i);
    src[start..end].trim()
}

fn doc_comment_above(src: &str, decl_offset: usize) -> Option<String> {
    let line_start = src[..decl_offset].rfind('\n').map_or(0, |i| i + 1);
    let before = src[..line_start].trim_end_matches(['\r', '\n']);
    if before.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for line in before.lines().rev() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("///") {
            lines.push(rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("//") {
            lines.push(rest.trim().to_string());
        } else if trimmed.ends_with("*/") {
            if let Some(open) = before.rfind("/*") {
                let block = before[open + 2..before.len() - 2]
                    .trim_start_matches('*')
                    .lines()
                    .map(|l| l.trim().trim_start_matches('*').trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                return (!block.is_empty()).then_some(block);
            }
            break;
        } else {
            break;
        }
    }
    if lines.is_empty() {
        None
    } else {
        lines.reverse();
        Some(lines.join("\n"))
    }
}

fn collect_var_decls(src: &str, lexemes: &[Lexeme]) -> Vec<VarDecl> {
    let mut decls = Vec::new();
    let mut i = 0;
    while i < lexemes.len() {
        let lx = lexemes[i];
        if lx.kind != Kind::Ident || prev_on_line(lexemes, i).is_some() {
            i += 1;
            continue;
        }
        let mut type_idx = i;
        let first_lower = lx.text(src).to_ascii_lowercase();
        if matches!(
            first_lower.as_str(),
            "public" | "private" | "protected" | "constant" | "global" | "shared"
        ) {
            let Some(next) = next_sig(lexemes, type_idx + 1) else {
                break;
            };
            type_idx = next;
        }
        let type_lower = lexemes[type_idx].text(src).to_ascii_lowercase();
        if type_lower == "constant" {
            let Some(next) = next_sig(lexemes, type_idx + 1) else {
                break;
            };
            type_idx = next;
        }
        let type_text = lexemes[type_idx].text(src);
        let type_l = type_text.to_ascii_lowercase();
        if is_primitive_type(&type_l)
            || (!is_keyword(&type_l)
                && lexemes[type_idx].kind == Kind::Ident
                && type_text.starts_with(['n', 's', 'u', 'w', 'm', 'f', 'd']))
        {
            if let Some(name_idx) = next_sig(lexemes, type_idx + 1) {
                let name_lx = lexemes[name_idx];
                if name_lx.kind == Kind::Ident
                    && !is_keyword(&name_lx.text(src).to_ascii_lowercase())
                    && !matches!(
                        next_sig(lexemes, name_idx + 1).map(|n| lexemes[n].text(src)),
                        Some("(") | Some(":") | Some(".")
                    )
                {
                    decls.push(VarDecl {
                        name: name_lx.text(src).to_string(),
                        var_type: type_text.to_string(),
                        name_start: name_lx.start,
                        name_end: name_lx.end,
                        line_text: line_slice(src, name_lx.start).to_string(),
                    });
                }
            }
        }
        i += 1;
    }
    decls
}

// --- Diagnostics -------------------------------------------------------------

pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let src = &doc.text;
    let lines = LineIndex::new(src);
    let lexemes = powerscript::lex(src);
    let mut diags = Vec::new();
    let mut stack: Vec<(&'static str, &'static str, usize, usize)> = Vec::new();
    let mut in_prototypes = false;
    let mut in_type_body = false;
    let mut in_sql = false;

    for (idx, lx) in lexemes.iter().enumerate() {
        match lx.kind {
            Kind::Punct if lx.text(src) == ";" => {
                in_sql = false;
            }
            Kind::Comment | Kind::DocComment => {
                let s = lx.text(src);
                if s.starts_with("/*") && !s.ends_with("*/") {
                    diags.push(Diagnostic::new(
                        lines.range(src, lx.start, (lx.start + 2).min(src.len())),
                        Severity::Error,
                        "Unterminated block comment (`/*` without matching `*/`)",
                    ));
                }
            }
            Kind::Str => {
                let s = lx.text(src);
                let quote = s.as_bytes().first().copied().unwrap_or(b'"');
                if s.len() < 2 || s.as_bytes().last().copied() != Some(quote) {
                    diags.push(Diagnostic::new(
                        lines.range(src, lx.start, lx.end),
                        Severity::Error,
                        "Unterminated string literal",
                    ));
                }
            }
            Kind::Directive => {
                let dir = lx.text(src).to_ascii_lowercase();
                if dir.ends_with("if") {
                    stack.push(("directive", "#if", lx.start, lx.end));
                } else if dir.ends_with("end") {
                    match_close(&mut stack, &mut diags, &lines, src, "directive", "#end if", lx.start, lx.end);
                }
            }
            Kind::Ident => {
                if in_sql {
                    continue;
                }
                let lower = lx.text(src).to_ascii_lowercase();
                let prev = prev_on_line(&lexemes, idx).map(|p| lexemes[p].text(src).to_ascii_lowercase());
                let next = next_sig(&lexemes, idx + 1).map(|n| lexemes[n].text(src).to_ascii_lowercase());

                let at_stmt_start = matches!(prev.as_deref(), None | Some(";"));

                if at_stmt_start && starts_sql_statement(&lexemes, src, idx, &lower) {
                    in_sql = true;
                    continue;
                }

                if lower == "end" {
                    let close_end = next_sig(&lexemes, idx + 1).map_or(lx.end, |n| lexemes[n].end);
                    match next.as_deref() {
                        Some("forward") => match_close(&mut stack, &mut diags, &lines, src, "forward", "end forward", lx.start, close_end),
                        Some("type") => {
                            in_type_body = false;
                            match_close(&mut stack, &mut diags, &lines, src, "type", "end type", lx.start, close_end);
                        }
                        Some("variables") => match_close(&mut stack, &mut diags, &lines, src, "variables", "end variables", lx.start, close_end),
                        Some("prototypes") => {
                            in_prototypes = false;
                            match_close(&mut stack, &mut diags, &lines, src, "prototypes", "end prototypes", lx.start, close_end);
                        }
                        Some("function") => match_close(&mut stack, &mut diags, &lines, src, "function", "end function", lx.start, close_end),
                        Some("subroutine") => match_close(&mut stack, &mut diags, &lines, src, "subroutine", "end subroutine", lx.start, close_end),
                        Some("event") => match_close(&mut stack, &mut diags, &lines, src, "event", "end event", lx.start, close_end),
                        Some("on") => match_close(&mut stack, &mut diags, &lines, src, "on", "end on", lx.start, close_end),
                        Some("if") => match_close(&mut stack, &mut diags, &lines, src, "if", "end if", lx.start, close_end),
                        Some("choose") => match_close(&mut stack, &mut diags, &lines, src, "choose", "end choose", lx.start, close_end),
                        Some("for") => match_close(&mut stack, &mut diags, &lines, src, "for", "end for", lx.start, close_end),
                        Some("try") => match_close(&mut stack, &mut diags, &lines, src, "try", "end try", lx.start, close_end),
                        _ => {}
                    }
                    continue;
                }

                if prev.as_deref() == Some("end") {
                    continue;
                }

                match lower.as_str() {
                    "forward" if at_stmt_start => {
                        if next.as_deref() == Some("prototypes") {
                            in_prototypes = true;
                            stack.push(("prototypes", "forward prototypes", lx.start, lx.end));
                        } else {
                            stack.push(("forward", "forward", lx.start, lx.end));
                        }
                    }
                    "type" if matches!(prev.as_deref(), None | Some(";") | Some("global")) => match next.as_deref() {
                        Some("variables") => stack.push(("variables", "type variables", lx.start, lx.end)),
                        Some("prototypes") => {
                            in_prototypes = true;
                            stack.push(("prototypes", "type prototypes", lx.start, lx.end));
                        }
                        _ => {
                            // Only treat `type <Name> from <Ancestor>` as a type block
                            // (avoids getting stuck on SQL/variable assignments like `type = 'A'`).
                            if is_type_from_decl(&lexemes, src, idx) {
                                in_type_body = true;
                                stack.push(("type", "type", lx.start, lx.end));
                            }
                        }
                    },
                    "variables" if matches!(prev.as_deref(), Some("global") | Some("shared")) => {
                        stack.push(("variables", "variables", lx.start, lx.end));
                    }
                    "function"
                        if !in_prototypes
                            && !in_type_body
                            && matches!(
                                prev.as_deref(),
                                None | Some(";") | Some("public") | Some("private") | Some("protected") | Some("global")
                            )
                            && !is_library_prototype(&lexemes, src, idx) =>
                    {
                        stack.push(("function", "function", lx.start, lx.end));
                    }
                    "subroutine"
                        if !in_prototypes
                            && !in_type_body
                            && matches!(
                                prev.as_deref(),
                                None | Some(";") | Some("public") | Some("private") | Some("protected") | Some("global")
                            )
                            && !is_library_prototype(&lexemes, src, idx) =>
                    {
                        stack.push(("subroutine", "subroutine", lx.start, lx.end));
                    }
                    "event"
                        if !in_prototypes
                            && !in_type_body
                            && at_stmt_start
                            && !stack.iter().any(|(k, ..)| matches!(*k, "function" | "subroutine" | "event" | "on")) =>
                    {
                        stack.push(("event", "event", lx.start, lx.end));
                    }
                    "on" if !in_prototypes
                        && !in_type_body
                        && at_stmt_start
                        && !stack.iter().any(|(k, ..)| matches!(*k, "function" | "subroutine" | "event" | "on")) =>
                    {
                        stack.push(("on", "on", lx.start, lx.end));
                    }
                    "choose" if at_stmt_start && next.as_deref() == Some("case") => {
                        stack.push(("choose", "choose case", lx.start, lx.end));
                    }
                    "if" if at_stmt_start && is_multiline_if(&lexemes, src, idx) => {
                        stack.push(("if", "if", lx.start, lx.end));
                    }
                    "do" if at_stmt_start => stack.push(("do", "do", lx.start, lx.end)),
                    "loop" if at_stmt_start => {
                        match_close(&mut stack, &mut diags, &lines, src, "do", "loop", lx.start, lx.end);
                    }
                    "for" if at_stmt_start => stack.push(("for", "for", lx.start, lx.end)),
                    "next" if at_stmt_start => {
                        match_close(&mut stack, &mut diags, &lines, src, "for", "next", lx.start, lx.end);
                    }
                    "try" if at_stmt_start => stack.push(("try", "try", lx.start, lx.end)),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    for (_, label, start, end) in stack {
        let mut d = Diagnostic::new(
            lines.range(src, start, end),
            Severity::Error,
            format!("Unclosed `{label}` block"),
        );
        d.source = Some("powerbuilder".to_string());
        diags.push(d);
    }

    diags
}

fn is_type_from_decl(lexemes: &[Lexeme], src: &str, idx: usize) -> bool {
    if let Some(name_idx) = next_sig(lexemes, idx + 1)
        && let Some(from_idx) = next_sig(lexemes, name_idx + 1)
    {
        lexemes[name_idx].kind == Kind::Ident
            && lexemes[from_idx].text(src).eq_ignore_ascii_case("from")
    } else {
        false
    }
}

fn is_library_prototype(lexemes: &[Lexeme], src: &str, idx: usize) -> bool {
    let mut i = idx;
    while i < lexemes.len() && lexemes[i].kind != Kind::Newline {
        if lexemes[i].kind == Kind::Ident && lexemes[i].text(src).eq_ignore_ascii_case("library") {
            return true;
        }
        i += 1;
    }
    false
}

fn match_close(
    stack: &mut Vec<(&'static str, &'static str, usize, usize)>,
    diags: &mut Vec<Diagnostic>,
    lines: &LineIndex,
    src: &str,
    key: &str,
    label: &str,
    start: usize,
    end: usize,
) {
    if let Some(pos) = stack.iter().rposition(|(k, _, _, _)| *k == key) {
        stack.remove(pos);
    } else {
        let mut d = Diagnostic::new(
            lines.range(src, start, end),
            Severity::Error,
            format!("Unmatched `{label}`"),
        );
        d.source = Some("powerbuilder".to_string());
        diags.push(d);
    }
}

// --- Hover -------------------------------------------------------------------

pub fn hover(doc: &Document, at: Position) -> Option<Hover> {
    let src = &doc.text;
    let (word, range) = word_at(src, at)?;
    let lower = word.to_ascii_lowercase();

    // 1. Document symbols (types, functions, subroutines, events)
    for sym in outline(src) {
        if sym.name.eq_ignore_ascii_case(&word) {
            let sig = line_slice(src, sym.name_range.start);
            let mut md = format!("```powerscript\n{sig}\n```");
            if let Some(doc_text) = doc_comment_above(src, sym.range.start) {
                md.push_str("\n\n");
                md.push_str(&doc_text);
            }
            return Some(Hover::new(md).range(range));
        }
    }

    // 2. Declared variables
    let lexemes = powerscript::lex(src);
    for var in collect_var_decls(src, &lexemes) {
        if var.name.eq_ignore_ascii_case(&word) {
            let md = format!("```powerscript\n{}\n```", var.line_text);
            return Some(Hover::new(md).range(range));
        }
    }

    // 3. Primitive types
    if let Some(desc) = primitive_type_doc(&lower) {
        let md = format!("**{word}** *(PowerScript primitive type)*\n\n{desc}");
        return Some(Hover::new(md).range(range));
    }

    // 4. Keywords
    if let Some(desc) = keyword_doc(&lower) {
        let md = format!("**`{lower}`** *(PowerScript keyword)*\n\n{desc}");
        return Some(Hover::new(md).range(range));
    }

    // 5. Built-in functions
    for &(name, sig, desc) in BUILTIN_FUNCTIONS {
        if name.eq_ignore_ascii_case(&word) {
            let md = format!("```powerscript\n{sig}\n```\n\n{desc}");
            return Some(Hover::new(md).range(range));
        }
    }

    None
}

// --- Go to Definition --------------------------------------------------------

pub fn definition(doc: &Document, at: Position) -> Vec<Location> {
    let src = &doc.text;
    let Some((word, _)) = word_at(src, at) else {
        return Vec::new();
    };

    let mut locations = Vec::new();
    for sym in outline(src) {
        if sym.name.eq_ignore_ascii_case(&word) {
            locations.push(Location {
                path: doc.path.clone(),
                range: byte_range_to_lsp(src, sym.name_range.start, sym.name_range.end),
            });
        }
    }

    if locations.is_empty() {
        let lexemes = powerscript::lex(src);
        for var in collect_var_decls(src, &lexemes) {
            if var.name.eq_ignore_ascii_case(&word) {
                locations.push(Location {
                    path: doc.path.clone(),
                    range: byte_range_to_lsp(src, var.name_start, var.name_end),
                });
            }
        }
    }

    locations
}

// --- Completion --------------------------------------------------------------

pub fn completion(doc: &Document, _at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
    let src = &doc.text;
    let mut items = Vec::new();

    // Document symbols
    for sym in outline(src) {
        let kind = match sym.kind {
            SymbolKind::Class => CompletionKind::Class,
            SymbolKind::Struct => CompletionKind::Struct,
            SymbolKind::Method => CompletionKind::Method,
            SymbolKind::Function => CompletionKind::Function,
            SymbolKind::Event => CompletionKind::Event,
            _ => CompletionKind::Variable,
        };
        let mut item = CompletionItem::new(&sym.name, kind);
        item.detail = sym.detail;
        items.push(item);
    }

    // Document variables
    let lexemes = powerscript::lex(src);
    for var in collect_var_decls(src, &lexemes) {
        let mut item = CompletionItem::new(&var.name, CompletionKind::Variable);
        item.detail = Some(var.var_type);
        items.push(item);
    }

    // Primitive types
    for ty in PRIMITIVE_TYPES {
        let mut item = CompletionItem::new(ty, CompletionKind::TypeParameter);
        item.detail = Some("primitive type".to_string());
        items.push(item);
    }

    // Keywords
    for kw in KEYWORDS {
        items.push(CompletionItem::new(kw, CompletionKind::Keyword));
    }

    // Built-in functions
    for &(name, sig, desc) in BUILTIN_FUNCTIONS {
        let mut item = CompletionItem::new(name, CompletionKind::Function);
        item.detail = Some(sig.to_string());
        item.documentation = Some(desc.to_string());
        items.push(item);
    }

    // Snippets
    for &(label, detail, body) in SNIPPETS {
        let mut item = CompletionItem::new(label, CompletionKind::Snippet);
        item.detail = Some(detail.to_string());
        item.insert_text = body.to_string();
        item.snippet = true;
        items.push(item);
    }

    items
}

fn primitive_type_doc(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "string" => "Variable-length Unicode text string.",
        "integer" | "int" => "16-bit signed integer (-32,768 to 32,767).",
        "long" => "32-bit signed integer.",
        "longlong" => "64-bit signed integer.",
        "longptr" => "Pointer-sized signed integer (32-bit or 64-bit).",
        "uint" | "unsignedint" | "unsignedinteger" => "16-bit unsigned integer (0 to 65,535).",
        "ulong" | "unsignedlong" => "32-bit unsigned integer.",
        "decimal" | "dec" => "Fixed-point signed decimal number (up to 18 digits).",
        "double" => "64-bit IEEE floating-point number.",
        "real" => "32-bit IEEE floating-point number.",
        "boolean" => "Logical value (`true` or `false`).",
        "byte" => "8-bit unsigned integer (0 to 255).",
        "char" | "character" => "Single Unicode character.",
        "blob" => "Binary large object (raw byte array).",
        "date" => "Calendar date (`YYYY-MM-DD`).",
        "time" => "Time of day (`HH:MM:SS.ffffff`).",
        "datetime" => "Combined date and time value.",
        "any" => "Dynamically typed value.",
        _ => return None,
    })
}

fn keyword_doc(lower: &str) -> Option<&'static str> {
    Some(match lower {
        "choose" => "Multi-branch conditional statement (`choose case ... end choose`).",
        "create" => "Instantiates a PowerBuilder object (`obj = create ClassName`).",
        "destroy" => "Frees a dynamically created PowerBuilder object.",
        "call" => "Invokes an ancestor event script (`call super::event_name`).",
        "try" => "Starts an exception handling block (`try ... catch ... finally ... end try`).",
        "throws" => "Declares throwable exception types on a function or event.",
        "autoinstantiate" => "Automatically creates an object instance when declared.",
        "readonly" => "Marks a parameter as read-only (cannot be modified inside the function).",
        "ref" => "Passes a parameter by reference.",
        "forward" => "Forward declaration section for types and prototypes.",
        "event" => "Declares or implements an object event script.",
        "function" => "Declares or implements a function returning a value.",
        "subroutine" => "Declares or implements a routine with no return value.",
        _ => return None,
    })
}

const BUILTIN_FUNCTIONS: &[(&str, &str, &str)] = &[
    ("MessageBox", "MessageBox(title, text {, icon {, button {, default}}})", "Displays a message dialog box."),
    ("IsValid", "IsValid(object)", "Determines whether an object reference is instantiated and valid."),
    ("IsNull", "IsNull(value)", "Returns `true` if the expression evaluates to `NULL`."),
    ("Trim", "Trim(string)", "Removes leading and trailing spaces from a string."),
    ("Len", "Len(string)", "Returns the number of characters in a string."),
    ("Pos", "Pos(string1, string2 {, start})", "Finds the starting position of `string2` within `string1`."),
    ("Mid", "Mid(string, start {, length})", "Extracts a substring starting at `start` (1-based)."),
    ("Left", "Left(string, n)", "Returns the leftmost `n` characters of a string."),
    ("Right", "Right(string, n)", "Returns the rightmost `n` characters of a string."),
    ("Upper", "Upper(string)", "Converts a string to uppercase."),
    ("Lower", "Lower(string)", "Converts a string to lowercase."),
    ("Replace", "Replace(string1, start, n, string2)", "Replaces `n` characters at `start` with `string2`."),
    ("String", "String(data {, format})", "Formats a value as a string."),
    ("Long", "Long(stringorblob)", "Converts a value to `long`."),
    ("Integer", "Integer(stringorblob)", "Converts a value to `integer`."),
    ("Dec", "Dec(stringorblob)", "Converts a value to `decimal`."),
    ("Double", "Double(stringorblob)", "Converts a value to `double`."),
    ("Today", "Today()", "Returns the current system date."),
    ("Now", "Now()", "Returns the current system time."),
    ("RelativeDate", "RelativeDate(date, n)", "Returns the date `n` days before or after `date`."),
    ("DaysAfter", "DaysAfter(date1, date2)", "Returns the number of days between two dates."),
    ("UpperBound", "UpperBound(array {, dimension})", "Returns the upper bound of an array."),
    ("LowerBound", "LowerBound(array {, dimension})", "Returns the lower bound of an array."),
    ("Open", "Open(windowvar {, parent})", "Opens a window."),
    ("OpenWithParm", "OpenWithParm(windowvar, parameter {, parent})", "Opens a window and passes a parameter via `Message`."),
    ("Close", "Close(windowvar)", "Closes a window."),
    ("CloseWithReturn", "CloseWithReturn(windowvar, returnvalue)", "Closes a response window and returns a value."),
    ("Yield", "Yield()", "Yields control to pending Windows events."),
    ("GarbageCollect", "GarbageCollect()", "Forces immediate garbage collection."),
    ("ClassName", "ClassName(object)", "Returns the class name of an object."),
    ("TypeOf", "TypeOf(object)", "Returns the enumerated type of an object."),
    ("PopulateError", "PopulateError(number, text)", "Populates the global `Error` object."),
    ("SignalError", "SignalError({number {, text}})", "Triggers the `SystemError` event on the Application object."),
];

const SNIPPETS: &[(&str, &str, &str)] = &[
    ("if..end if", "If block", "if ${1:condition} then\n\t$0\nend if"),
    ("choose..end choose", "Choose Case block", "choose case ${1:expr}\n\tcase ${2:value}\n\t\t$0\n\tcase else\n\t\t\nend choose"),
    ("for..next", "For loop", "for ${1:li_i} = 1 to ${2:10}\n\t$0\nnext"),
    ("do while..loop", "Do While loop", "do while ${1:condition}\n\t$0\nloop"),
    ("try..end try", "Try/Catch block", "try\n\t$0\ncatch (RuntimeError e)\n\t\nend try"),
    ("function..end function", "Function definition", "public function ${1:integer} ${2:of_name}(${3})\n\t$0\n\treturn 1\nend function"),
];
