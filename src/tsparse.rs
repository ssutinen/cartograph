use crate::lang::{qual, text};
use crate::rustparse::{CallSite, ParsedFile, Symbol, UsePath};
use tree_sitter::{Node, Parser};

const BRANCH_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "case_clause",
    "conditional_expression",
    "catch_clause",
];
const BINARY_KIND: &str = "binary_expression";
const SIG_STOP: &[char] = &['{'];

struct State<'a> {
    src: &'a [u8],
    scope: Vec<String>,
    caller: Vec<String>,
    symbols: Vec<Symbol>,
    uses: Vec<UsePath>,
    calls: Vec<CallSite>,
}

pub fn extract_svelte_scripts(src: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(src);
    let mut out = Vec::new();
    let mut rest = text.as_ref();
    while let Some(start) = rest.find("<script") {
        let after = &rest[start..];
        let Some(gt) = after.find('>') else { break };
        let body_start = start + gt + 1;
        let Some(end) = rest[body_start..].find("</script>") else { break };
        out.extend_from_slice(rest[body_start..body_start + end].as_bytes());
        out.extend_from_slice(b"\n;\n");
        rest = &rest[body_start + end + "</script>".len()..];
    }
    out
}

pub fn parse_ts(path: &str, src: &[u8], tsx: bool) -> ParsedFile {
    let mut parser = Parser::new();
    let lang: tree_sitter::Language = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    };
    parser.set_language(&lang).expect("ts grammar loads");
    let tree = parser.parse(src, None).expect("parse");
    let root = tree.root_node();
    let mut st = State {
        src,
        scope: Vec::new(),
        caller: Vec::new(),
        symbols: Vec::new(),
        uses: Vec::new(),
        calls: Vec::new(),
    };
    visit(root, &mut st);
    ParsedFile {
        path: path.to_string(),
        loc: (root.end_position().row - root.start_position().row + 1) as u64,
        span: (root.start_byte(), root.end_byte()),
        complexity: 1 + count_complexity(root, src),
        symbols: st.symbols,
        modules: Vec::new(),
        uses: st.uses,
        pub_uses: Vec::new(),
        calls: st.calls,
        structs: std::collections::HashMap::new(),
        field_refs: std::collections::HashMap::new(),
        results: std::collections::HashMap::new(),
    }
}

fn count_complexity(node: Node, src: &[u8]) -> u64 {
    crate::lang::count_complexity(node, src, BRANCH_KINDS, BINARY_KIND)
}

fn add_symbol(st: &mut State, node: Node, kind: &str, name: String, in_impl: bool) {
    crate::lang::add_symbol(
        &mut st.symbols,
        &st.scope,
        st.src,
        node,
        kind,
        name,
        in_impl,
        false,
        SIG_STOP,
        BRANCH_KINDS,
        BINARY_KIND,
    );
}

fn import_source(node: Node, st: &mut State) {
    if let Some(src_node) = node.child_by_field_name("source") {
        let raw = text(src_node, st.src).trim_matches('"').trim_matches('\'').to_string();
        if !raw.is_empty() {
            st.uses.push(UsePath {
                segments: raw.split('/').map(|s| s.to_string()).collect(),
                wildcard: false,
                alias: None,
                raw,
            });
        }
    }
}

fn visit(node: Node, st: &mut State) {
    match node.kind() {
        "import_statement" => {
            import_source(node, st);
            return;
        }
        "export_statement" => {
            if node.child_by_field_name("source").is_some() {
                import_source(node, st);
                return;
            }
            if let Some(decl) = node.child_by_field_name("declaration") {
                visit(decl, st);
            }
            return;
        }
        "function_declaration" | "generator_function_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                let name = text(n, st.src);
                let q = qual(&st.scope, &name);
                add_symbol(st, node, "fn", name, false);
                st.caller.push(q);
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        visit(ch, st);
                    }
                }
                st.caller.pop();
            }
            return;
        }
        "class_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                let name = text(n, st.src);
                add_symbol(st, node, "class", name.clone(), false);
                st.scope.push(name);
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        if ch.kind() == "method_definition" {
                            if let Some(mn) = ch.child_by_field_name("name") {
                                let mname = text(mn, st.src);
                                let q = qual(&st.scope, &mname);
                                add_symbol(st, ch, "fn", mname, true);
                                st.caller.push(q);
                                if let Some(b) = ch.child_by_field_name("body") {
                                    let mut c2 = b.walk();
                                    for x in b.children(&mut c2) {
                                        visit(x, st);
                                    }
                                }
                                st.caller.pop();
                            }
                        }
                    }
                }
                st.scope.pop();
            }
            return;
        }
        "interface_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "interface", text(n, st.src), false);
            }
            return;
        }
        "type_alias_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "type", text(n, st.src), false);
            }
            return;
        }
        "lexical_declaration" | "variable_declaration" => {
            let kind = node.child(0).map(|c| text(c, st.src)).unwrap_or_else(|| "var".to_string());
            let kind = if kind == "const" { "const" } else { "var" };
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "variable_declarator" {
                    if let Some(n) = ch.child_by_field_name("name") {
                        let name = text(n, st.src);
                        let is_fn = ch
                            .child_by_field_name("value")
                            .map(|v| v.kind() == "arrow_function" || v.kind() == "function")
                            .unwrap_or(false);
                        add_symbol(st, ch, if is_fn { "fn" } else { kind }, name, false);
                        if is_fn {
                            if let Some(v) = ch.child_by_field_name("value") {
                                let q = qual(&st.scope, &text(n, st.src));
                                st.caller.push(q);
                                let mut c2 = v.walk();
                                for x in v.children(&mut c2) {
                                    visit(x, st);
                                }
                                st.caller.pop();
                            }
                        }
                    }
                }
            }
            return;
        }
        "call_expression" => {
            if let Some(f) = node.child_by_field_name("function") {
                let (callee, method, path) = match f.kind() {
                    "identifier" => {
                        let c = text(f, st.src);
                        (c.clone(), false, vec![c])
                    }
                    "member_expression" => (
                        f.child_by_field_name("property")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        true,
                        Vec::new(),
                    ),
                    _ => (text(f, st.src), false, Vec::new()),
                };
                if let Some(caller) = st.caller.last() {
                    if !callee.is_empty() {
                        st.calls.push(CallSite {
                            caller: caller.clone(),
                            callee,
                            method,
                            path,
                            receiver: String::new(),
                            self_var: String::new(),
                            self_ty: String::new(),
                            base_ty: String::new(),
                        });
                    }
                }
            }
        }
        _ => {}
    }
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        visit(ch, st);
    }
}
