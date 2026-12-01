use crate::rustparse::{CallSite, ParsedFile, Symbol, UsePath};
use tree_sitter::{Node, Parser};

struct State<'a> {
    src: &'a [u8],
    scope: Vec<String>,
    caller: Vec<String>,
    symbols: Vec<Symbol>,
    uses: Vec<UsePath>,
    calls: Vec<CallSite>,
}

pub fn parse_go(path: &str, src: &[u8]) -> ParsedFile {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_go::LANGUAGE.into())
        .expect("go grammar loads");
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
        calls: st.calls,
    }
}

fn text(node: Node, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or("").to_string()
}

fn unquote(s: &str) -> String {
    s.trim_matches('"').trim_matches('`').to_string()
}

fn qual(scope: &[String], name: &str) -> String {
    let mut parts = scope.to_vec();
    parts.push(name.to_string());
    parts.join("::")
}

fn signature_of(node: Node, src: &[u8]) -> String {
    let raw = node.utf8_text(src).unwrap_or("");
    let cut = raw.find('{').unwrap_or(raw.len());
    raw[..cut].split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect()
}

fn count_complexity(node: Node, src: &[u8]) -> u64 {
    let mut n = 0u64;
    match node.kind() {
        "if_statement" | "for_statement" | "case_clause" | "type_switch_statement"
        | "expression_switch_statement" => n += 1,
        "binary_expression" => {
            let t = node.utf8_text(src).unwrap_or("");
            if t.contains("&&") || t.contains("||") {
                n += 1;
            }
        }
        _ => {}
    }
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        n += count_complexity(ch, src);
    }
    n
}

fn add_symbol(st: &mut State, node: Node, kind: &str, name: String, in_impl: bool) {
    let parent = st.scope.join("::");
    st.symbols.push(Symbol {
        span: (node.start_byte(), node.end_byte()),
        loc: (node.end_position().row - node.start_position().row + 1) as u64,
        complexity: 1 + count_complexity(node, st.src),
        signature: signature_of(node, st.src),
        qual: qual(&st.scope, &name),
        name,
        kind: kind.to_string(),
        is_test: false,
        in_impl,
        parent,
    });
}

fn receiver_type(node: Node, src: &[u8]) -> String {
    if let Some(recv) = node.child_by_field_name("receiver") {
        let mut c = recv.walk();
        for ch in recv.children(&mut c) {
            if ch.kind() == "parameter_declaration" {
                if let Some(t) = ch.child_by_field_name("type") {
                    let tt = text(t, src);
                    let name = tt.trim_start_matches('*').to_string();
                    return name;
                }
            }
        }
    }
    String::new()
}

fn visit(node: Node, st: &mut State) {
    match node.kind() {
        "import_declaration" => {
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                match ch.kind() {
                    "import_spec" => {
                        if let Some(p) = ch.child_by_field_name("path") {
                            let raw = unquote(&text(p, st.src));
                            if !raw.is_empty() {
                                st.uses.push(UsePath {
                                    segments: raw.split('/').map(|s| s.to_string()).collect(),
                                    wildcard: false,
                                    raw,
                                });
                            }
                        }
                    }
                    "import_spec_list" => {
                        let mut c2 = ch.walk();
                        for spec in ch.children(&mut c2) {
                            if spec.kind() == "import_spec" {
                                if let Some(p) = spec.child_by_field_name("path") {
                                    let raw = unquote(&text(p, st.src));
                                    if !raw.is_empty() {
                                        st.uses.push(UsePath {
                                            segments: raw.split('/').map(|s| s.to_string()).collect(),
                                            wildcard: false,
                                            raw,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        "function_declaration" => {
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
        "method_declaration" => {
            let rtype = receiver_type(node, st.src);
            if let Some(n) = node.child_by_field_name("name") {
                let name = text(n, st.src);
                if !rtype.is_empty() {
                    add_symbol(st, node, "fn", name.clone(), true);
                    let q = format!("{rtype}::{name}");
                    st.scope.push(rtype);
                    st.caller.push(q);
                    if let Some(body) = node.child_by_field_name("body") {
                        let mut c = body.walk();
                        for ch in body.children(&mut c) {
                            visit(ch, st);
                        }
                    }
                    st.caller.pop();
                    st.scope.pop();
                } else {
                    add_symbol(st, node, "fn", name, false);
                }
            }
            return;
        }
        "type_declaration" => {
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "type_spec" {
                    if let Some(n) = ch.child_by_field_name("name") {
                        add_symbol(st, ch, "type", text(n, st.src), false);
                    }
                }
            }
            return;
        }
        "const_declaration" | "var_declaration" => {
            let kind = if node.kind() == "const_declaration" { "const" } else { "var" };
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "const_spec" || ch.kind() == "var_spec" {
                    match ch.child_by_field_name("name") {
                        Some(n) if n.kind() == "identifier" => {
                            add_symbol(st, ch, kind, text(n, st.src), false);
                        }
                        Some(n) if n.kind() == "name_list" => {
                            let mut c2 = n.walk();
                            for id in n.children(&mut c2) {
                                if id.kind() == "identifier" {
                                    add_symbol(st, ch, kind, text(id, st.src), false);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        "call_expression" => {
            if let Some(f) = node.child_by_field_name("function") {
                let (callee, method) = match f.kind() {
                    "identifier" => (text(f, st.src), false),
                    "selector_expression" => (
                        f.child_by_field_name("field")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        true,
                    ),
                    _ => (text(f, st.src), false),
                };
                if let Some(caller) = st.caller.last() {
                    if !callee.is_empty() {
                        st.calls.push(CallSite { caller: caller.clone(), callee, method });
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
