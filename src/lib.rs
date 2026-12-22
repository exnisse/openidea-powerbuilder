//! PowerBuilder for OpenIDEA: syntax highlighting, structure view, and code
//! folding for PowerScript (`.sra`, `.sru`, `.srw`, `.srm`, `.srs`, `.srf`,
//! `.srj`, `.srq`) and DataWindow (`.srd`) files.
//!
//! Lexing rules are modeled after the grammars in `pb-shrugged`:
//! - <https://github.com/pb-shrugged/tree-sitter-powerscript>
//! - <https://github.com/pb-shrugged/tree-sitter-datawindow>

use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::indexing::{Document as IndexDocument, DocumentIndexer, Edges};
use openidea_plugin::providers::{CompletionItem, Document, Providers};
use openidea_plugin::syntax::{Fold, Symbol, SyntaxProvider, Token};
use openidea_plugin::{Diagnostic, Error, Invocation, Location, Plugin, Position, register_plugin};

pub mod datawindow;
pub mod indexer;
pub mod lsp;
pub mod powerscript;

#[derive(Default)]
pub struct PowerBuilder;

impl Plugin for PowerBuilder {
    fn run_command(&mut self, id: &str, _ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::NotFound(format!("command {id}")))
    }
}

impl SyntaxProvider for PowerBuilder {
    fn highlights(&mut self, language: &str, text: &str) -> Vec<Token> {
        if language == "datawindow" {
            datawindow::highlights(text)
        } else {
            powerscript::highlights(text)
        }
    }

    fn outline(&mut self, language: &str, text: &str) -> Vec<Symbol> {
        if language == "datawindow" {
            datawindow::outline(text)
        } else {
            powerscript::outline(text)
        }
    }

    fn folding(&mut self, language: &str, text: &str) -> Vec<Fold> {
        if language == "datawindow" {
            datawindow::folding(text)
        } else {
            powerscript::folding(text)
        }
    }
}

impl Providers for PowerBuilder {
    fn completion(&mut self, doc: &Document, at: Position, trigger: Option<&str>) -> Vec<CompletionItem> {
        if doc.language == "powerscript" {
            lsp::completion(doc, at, trigger)
        } else {
            Vec::new()
        }
    }

    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        if doc.language == "powerscript" {
            lsp::definition(doc, at)
        } else {
            Vec::new()
        }
    }
}

impl HoverProvider for PowerBuilder {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if doc.language == "powerscript" {
            lsp::hover(doc, at)
        } else {
            None
        }
    }
}

impl DiagnosticsProvider for PowerBuilder {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if doc.language == "powerscript" {
            lsp::diagnostics(doc)
        } else {
            Vec::new()
        }
    }
}

impl DocumentIndexer for PowerBuilder {
    fn index(&mut self, doc: &IndexDocument) -> Edges {
        indexer::index(doc)
    }
}

register_plugin!(PowerBuilder, syntax, providers, hover, diagnostics, indexing);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::syntax::{FoldKind, Highlight, SymbolKind};

    const PS_SAMPLE: &str = r#"$PBExportHeader$n_sample.sru
$PBExportComments$Sample user object
forward
global type n_sample from nonvisualobject
end type
end forward

global type n_sample from nonvisualobject
end type

/// Sample greeting function
public function string of_greet (string as_name);
    string ls_msg = "Hello ~"world~"~n"
    integer li_count = 42
    boolean lb_ok = true
    date ld_today = 2026-12-21
    time lt_now = 12:30:45.123
    Alignment le_align = Center!

    #if defined DEBUG then
        MessageBox("Debug", ls_msg)
    #end if

    /* Multi-line
       comment */
    if li_count > 0 then
        SELECT emp_name INTO :ls_msg FROM employees WHERE emp_id = :li_count;
        return this.of_format(as_name)
    end if

    return ""
end function

event clicked pbm_bnclicked;
    call super::clicked
end event
"#;

    const DW_SAMPLE: &str = r#"$PBExportHeader$d_emp.srd
$PBExportComments$Employee list
release 22;
datawindow(units=0 timer_interval=0 color=1073741824)
header(height=72 color="536870912")
table(column=(type=long name=emp_id)
 retrieve="SELECT emp_id FROM emp")
column(band=detail id=1 visible="1" alignment="0")
"#;

    fn assert_valid_tokens(text: &str, tokens: &[openidea_plugin::syntax::Token]) {
        assert!(
            tokens.windows(2).all(|w| w[0].range.end <= w[1].range.start),
            "tokens must be sorted and non-overlapping"
        );
        assert!(
            tokens
                .iter()
                .all(|t| text.is_char_boundary(t.range.start) && text.is_char_boundary(t.range.end)),
            "tokens must lie on UTF-8 char boundaries"
        );
    }

    #[test]
    fn powerscript_highlights() {
        let tokens = powerscript::highlights(PS_SAMPLE);
        assert_valid_tokens(PS_SAMPLE, &tokens);

        let kind_of = |needle: &str| {
            let at = PS_SAMPLE.find(needle).expect(needle);
            tokens.iter().find(|t| t.range.start == at).map(|t| t.kind)
        };

        assert_eq!(kind_of("$PBExportHeader$"), Some(Highlight::Attribute));
        assert_eq!(kind_of("/// Sample"), Some(Highlight::DocComment));
        assert_eq!(kind_of("/* Multi-line"), Some(Highlight::Comment));
        assert_eq!(kind_of("global type"), Some(Highlight::Keyword));
        assert_eq!(kind_of("n_sample from"), Some(Highlight::Type));
        assert_eq!(kind_of("nonvisualobject"), Some(Highlight::Type));
        assert_eq!(kind_of("of_greet"), Some(Highlight::Function));
        assert_eq!(kind_of("MessageBox"), Some(Highlight::FunctionCall));
        assert_eq!(kind_of("true"), Some(Highlight::Atom));
        assert_eq!(kind_of("this.of_format"), Some(Highlight::SelfVariable));
        assert_eq!(kind_of("of_format"), Some(Highlight::FunctionCall));
        assert_eq!(kind_of("Center!"), Some(Highlight::Constant));
        assert_eq!(kind_of("pbm_bnclicked"), Some(Highlight::Constant));
        assert_eq!(kind_of("#if"), Some(Highlight::Macro));
        assert_eq!(kind_of("#end"), Some(Highlight::Macro));
        assert_eq!(kind_of("42"), Some(Highlight::Number));
        assert_eq!(kind_of("2026-12-21"), Some(Highlight::Number));
        assert_eq!(kind_of("12:30:45.123"), Some(Highlight::Number));
        assert_eq!(kind_of("~n"), Some(Highlight::Escape));
        assert_eq!(kind_of("SELECT"), Some(Highlight::Keyword));
        assert_eq!(kind_of("ls_msg FROM"), Some(Highlight::Variable));
    }

    #[test]
    fn powerscript_outline_and_folding() {
        let symbols = powerscript::outline(PS_SAMPLE);
        assert!(symbols.iter().any(|s| s.name == "n_sample" && s.kind == SymbolKind::Class));
        assert!(symbols.iter().any(|s| s.name == "of_greet" && s.kind == SymbolKind::Method));
        assert!(symbols.iter().any(|s| s.name == "clicked" && s.kind == SymbolKind::Event));

        let folds = powerscript::folding(PS_SAMPLE);
        assert!(folds.iter().any(|f| f.kind == FoldKind::Comment));
        assert!(folds.iter().any(|f| f.kind == FoldKind::Region));
    }

    #[test]
    fn datawindow_highlights_outline_folding() {
        let tokens = datawindow::highlights(DW_SAMPLE);
        assert_valid_tokens(DW_SAMPLE, &tokens);

        let kind_of = |needle: &str| {
            let at = DW_SAMPLE.find(needle).expect(needle);
            tokens.iter().find(|t| t.range.start == at).map(|t| t.kind)
        };

        assert_eq!(kind_of("$PBExportHeader$"), Some(Highlight::Attribute));
        assert_eq!(kind_of("release"), Some(Highlight::Keyword));
        assert_eq!(kind_of("datawindow"), Some(Highlight::Function));
        assert_eq!(kind_of("units"), Some(Highlight::Property));
        assert_eq!(kind_of("1073741824"), Some(Highlight::Number));
        assert_eq!(kind_of("\"536870912\""), Some(Highlight::String));

        let symbols = datawindow::outline(DW_SAMPLE);
        assert_eq!(
            symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            vec!["datawindow", "header", "table", "column"]
        );

        let folds = datawindow::folding(DW_SAMPLE);
        assert_eq!(folds.len(), 1);
    }

    #[test]
    fn lexers_survive_unterminated_and_unicode() {
        for text in [
            "\"unterminated",
            "/* open",
            "string s = \"한글 ~\"테스트\"",
            "a = 1e",
            "if a then",
            "end function",
        ] {
            let _ = powerscript::highlights(text);
            let _ = powerscript::outline(text);
            let _ = powerscript::folding(text);
            let _ = datawindow::highlights(text);
            let _ = datawindow::outline(text);
            let _ = datawindow::folding(text);
        }
    }

    #[test]
    fn lsp_diagnostics_detect_unterminated_and_unmatched() {
        let doc = Document {
            path: "/project/n_bad.sru".into(),
            language: "powerscript".into(),
            version: 1,
            text: "public function integer of_test()\nstring s = \"unterminated\nif true then\nend try\n".into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.iter().any(|d| d.message.contains("Unterminated string")));
        assert!(diags.iter().any(|d| d.message.contains("Unmatched `end try`")));
        assert!(diags.iter().any(|d| d.message.contains("Unclosed `function`")));
        assert!(diags.iter().any(|d| d.message.contains("Unclosed `if`")));

        let clean = Document {
            path: "/project/n_ok.sru".into(),
            language: "powerscript".into(),
            version: 1,
            text: PS_SAMPLE.into(),
        };
        assert!(lsp::diagnostics(&clean).is_empty(), "valid sample should have no diagnostics");
    }

    #[test]
    fn lsp_hover_definition_and_completion() {
        let doc = Document {
            path: "/project/n_sample.sru".into(),
            language: "powerscript".into(),
            version: 1,
            text: PS_SAMPLE.into(),
        };

        // Hover on `of_greet`
        let greet_pos = openidea_plugin::text::position(PS_SAMPLE, PS_SAMPLE.find("of_greet").unwrap());
        let hover = lsp::hover(&doc, greet_pos).expect("hover for of_greet");
        assert!(hover.markdown.contains("public function string of_greet"));
        assert!(hover.markdown.contains("Sample greeting function"));

        // Hover on built-in `MessageBox`
        let mb_pos = openidea_plugin::text::position(PS_SAMPLE, PS_SAMPLE.find("MessageBox").unwrap());
        let mb_hover = lsp::hover(&doc, mb_pos).expect("hover for MessageBox");
        assert!(mb_hover.markdown.contains("Displays a message dialog box"));

        // Go to Definition on `ls_msg` usage inside SELECT
        let usage = PS_SAMPLE.rfind("ls_msg").unwrap();
        let def_pos = openidea_plugin::text::position(PS_SAMPLE, usage);
        let defs = lsp::definition(&doc, def_pos);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, doc.path);
        assert_eq!(
            defs[0].range.start,
            openidea_plugin::text::position(PS_SAMPLE, PS_SAMPLE.find("ls_msg").unwrap())
        );

        // Completion contains doc symbols, variables, builtins, and snippets
        let items = lsp::completion(&doc, greet_pos, None);
        assert!(items.iter().any(|i| i.label == "of_greet"));
        assert!(items.iter().any(|i| i.label == "ls_msg"));
        assert!(items.iter().any(|i| i.label == "MessageBox"));
        assert!(items.iter().any(|i| i.label == "if..end if" && i.snippet));
    }

    #[test]
    fn document_indexer_cross_file_definitions_refs_and_aliases() {
        let base_src = r#"global type n_service from nonvisualobject
end type

public function string of_process (string as_in);
    return as_in
end function
"#;
        let caller_src = r#"global type n_client from n_service
end type

public function string of_run ();
    n_service lnv_svc
    lnv_svc = create n_service
    return of_process("ok")
end function
"#;
        let base_edges = indexer::index(&IndexDocument {
            path: "/project/n_service.sru".into(),
            text: base_src.into(),
            symbols: Vec::new(),
        });
        let caller_edges = indexer::index(&IndexDocument {
            path: "/project/n_client.sru".into(),
            text: caller_src.into(),
            symbols: Vec::new(),
        });

        // Base defines type#n_service and sym#of_process
        assert!(base_edges.definitions.iter().any(|d| d.key == "type#n_service"));
        assert!(base_edges.definitions.iter().any(|d| d.key == "sym#of_process"));

        // Caller references type#n_service (from, var decl, create) and sym#of_process (call)
        let svc_refs: Vec<_> = caller_edges.references.iter().filter(|r| r.key == "type#n_service").collect();
        assert_eq!(svc_refs.len(), 3, "expected from + var decl + create references to n_service");
        assert!(caller_edges.references.iter().any(|r| r.key == "sym#of_process"));

        // Inheritance alias: type#n_client# -> type#n_service#
        assert!(
            caller_edges
                .aliases
                .iter()
                .any(|a| a.prefix == "type#n_client#" && a.target == "type#n_service#")
        );

        // Anchor covers exact name `of_process`
        let call_anchor = caller_edges.references.iter().find(|r| r.key == "sym#of_process").unwrap();
        let start = openidea_plugin::text::offset(caller_src, call_anchor.range.start).unwrap();
        let end = openidea_plugin::text::offset(caller_src, call_anchor.range.end).unwrap();
        assert_eq!(&caller_src[start..end], "of_process");
    }

    #[test]
    fn sorted_tables_and_large_file_stay_fast() {
        assert!(powerscript::KEYWORDS.windows(2).all(|w| w[0] < w[1]), "KEYWORDS must be sorted");
        assert!(
            powerscript::PRIMITIVE_TYPES.windows(2).all(|w| w[0] < w[1]),
            "PRIMITIVE_TYPES must be sorted"
        );

        let chunk = "public function integer of_fn (string as_x);\n    n_svc lnv_s\n    return len(as_x)\nend function\n";
        let big = chunk.repeat(2000);
        let doc = Document { path: "/project/big.sru".into(), language: "powerscript".into(), version: 1, text: big.clone() };
        let idx_doc = IndexDocument { path: "/project/big.sru".into(), text: big.clone(), symbols: Vec::new() };

        assert!(!powerscript::highlights(&big).is_empty());
        assert_eq!(powerscript::outline(&big).len(), 2000);
        assert_eq!(powerscript::folding(&big).len(), 2000);
        assert!(lsp::diagnostics(&doc).is_empty());
        let edges = indexer::index(&idx_doc);
        assert_eq!(edges.definitions.len(), 2000);
        assert_eq!(edges.references.len(), 4000);
    }

    #[test]
    fn outline_and_definition_skip_forward_prototypes() {
        let src = r#"$PBExportHeader$n_dup.sru
forward
global type n_dup from nonvisualobject
end type
end forward

global type n_dup from nonvisualobject
event ue_save ( )
end type

forward prototypes
public function string of_greet (string as_name)
public subroutine of_noop ()
end prototypes

public function string of_greet (string as_name);
    return of_greet(as_name)
end function

public subroutine of_noop ();
    of_noop()
end subroutine

event ue_save ( );
end event
"#;
        let symbols = powerscript::outline(src);
        let count_sym = |name: &str| symbols.iter().filter(|s| s.name == name).count();
        assert_eq!(count_sym("n_dup"), 1, "should skip forward type declaration");
        assert_eq!(count_sym("of_greet"), 1, "should skip forward prototype");
        assert_eq!(count_sym("of_noop"), 1, "should skip subroutine prototype");
        assert_eq!(count_sym("ue_save"), 1, "should skip event declaration in type body");

        let doc = Document { path: "/project/n_dup.sru".into(), language: "powerscript".into(), version: 1, text: src.into() };
        let call_pos = openidea_plugin::text::position(src, src.rfind("of_greet").unwrap());
        let defs = lsp::definition(&doc, call_pos);
        assert_eq!(defs.len(), 1, "definition should jump directly to implementation");
        let impl_line = src[..src.find("public function string of_greet (string as_name);").unwrap()].matches('\n').count() as u32;
        assert_eq!(defs[0].range.start.line, impl_line);

        let edges = indexer::index(&IndexDocument { path: "/project/n_dup.sru".into(), text: src.into(), symbols: Vec::new() });
        assert_eq!(edges.definitions.iter().filter(|d| d.key == "type#n_dup").count(), 1);
        assert_eq!(edges.definitions.iter().filter(|d| d.key == "sym#of_greet").count(), 1);
        assert_eq!(edges.definitions.iter().filter(|d| d.key == "sym#ue_save").count(), 1);

        let diag_doc = Document { path: "/project/n_dup.sru".into(), language: "powerscript".into(), version: 1, text: src.into() };
        assert!(lsp::diagnostics(&diag_doc).is_empty(), "prototype declarations must not report unclosed blocks");

        let proto_only = Document {
            path: "/project/f_change_nonascii_char.srf".into(),
            language: "powerscript".into(),
            version: 1,
            text: "forward prototypes\nglobal function string f_change_nonascii_char (string as_text)\nend prototypes\n".into(),
        };
        assert!(lsp::diagnostics(&proto_only).is_empty(), "forward prototypes snippet must have no diagnostics");
    }

    #[test]
    fn inline_and_continued_if_statements() {
        let src = r#"if true then
	if isnull(ls_po) then	ls_po = '';
	if isnull(ls_pick) then	ls_pick = '';

	if (ls_po = '' OR Trim(ls_po) = 'Customer P.O #' ) and (ls_pick = '') then
		closewithreturn(this, sle_no.text)
	elseif ls_po <> '' then
		select max(invoiceno) into :ll_frompo_pick
		from nvlt_inv
		where customerpono = :ls_po;
		commit;
	elseif ls_pick <> '' then //#5195 Invoice search
		select max(invoiceno) into :ll_frompo_pick
		from nvlt_invd
		where sodid in (select top 1 sodid from nvlt_pickd where pickno = :ls_pick);
		commit;
	end if

	if (ls_po <> '' OR ls_pick <> '') then
		if isnull(ll_frompo_pick) then ll_frompo_pick = 99999999 ;
		ls_frompo_pick = string(ll_frompo_pick);
		if ll_frompo_pick > 0 then this.sle_no.text = ls_frompo_pick;
		closewithreturn(this, sle_no.text)
	end if
end if

if (a = 1 &
    or b = 2) then foo()

x = 1; if y = 2 then
    z = 3
end if
"#;
        let doc = Document {
            path: "/project/w_inv.srw".into(),
            language: "powerscript".into(),
            version: 1,
            text: src.into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
    }

    #[test]
    fn event_same_line_body_and_type_assignment() {
        let src = r#"public function integer of_check ();
    select col into :ls_x from tbl where
    type = 'A';
    return 1
end function

event dw_detail::rowfocuschanged;call super::rowfocuschanged;//this.dynamic event ue_style_color()
end event
"#;
        let doc = Document {
            path: "/project/w_detail.srw".into(),
            language: "powerscript".into(),
            version: 1,
            text: src.into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

        let symbols = powerscript::outline(src);
        let ev = symbols.iter().find(|s| s.name == "rowfocuschanged").expect("event rowfocuschanged");
        assert_eq!(ev.detail.as_deref(), Some("dw_detail"));
    }

    #[test]
    fn embedded_sql_on_keyword_does_not_open_on_block() {
        let src = r#"SELECT Count(*) INTO :li_count
	FROM NVLT_STYLECOLOR
			INNER JOIN NVLT_STYLECOLOR_REF
			ON NVLT_STYLECOLOR.style = NVLT_STYLECOLOR_REF.style AND
				NVLT_STYLECOLOR.color = NVLT_STYLECOLOR_REF.color
	WHERE NVLT_STYLECOLOR.style = :ls_pp_style AND
			NVLT_STYLECOLOR.color = :ls_pp_color AND
			Isnull(NVLT_STYLECOLOR_REF.prepack_yn, '') <> 'Y';
"#;
        let doc = Document {
            path: "/project/n_sql.sru".into(),
            language: "powerscript".into(),
            version: 1,
            text: src.into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        assert!(powerscript::outline(src).is_empty());
    }

    #[test]
    fn choose_case_after_semicolon_on_event_line() {
        let src = r#"event dw_detail::clicked;call super::clicked;choose case dwo.name
	case "style"
		IF ib_style_dropdwon = TRUE THEN
			f_add_new ( "style", dw_detail )
		END IF

	case "color"
		IF ib_style_dropdwon = TRUE THEN
			//f_add_new ( "color", dw_detail)
			this.event ue_style_color(row)
		END IF

	case "b_spc"
		this.event ue_check_style_price()
end choose
end event
"#;
        let doc = Document {
            path: "/project/w_click.srw".into(),
            language: "powerscript".into(),
            version: 1,
            text: src.into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
    }

    #[test]
    fn event_invocation_inside_event_body() {
        let src = r#"event clicked;dw_list.DataObject = 'r_inv_log'
Event ue_preretrieve()
end event
"#;
        let doc = Document {
            path: "/project/w_ev.srw".into(),
            language: "powerscript".into(),
            version: 1,
            text: src.into(),
        };
        let diags = lsp::diagnostics(&doc);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
    }
}
