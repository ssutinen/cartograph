use crate::lang::{qual, text};
use crate::rustparse::{CallSite, FieldUse, ParsedFile, Symbol, UsePath};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

const BRANCH_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "case_clause",
    "type_switch_statement",
    "expression_switch_statement",
];
const BINARY_KIND: &str = "binary_expression";
const SIG_STOP: &[char] = &['{'];

struct State<'a> {
    src: &'a [u8],
    src_path: &'a str,
    scope: Vec<String>,
    caller: Vec<String>,
    recv: Vec<(String, String)>,
    locals: Vec<HashMap<String, String>>,
    symbols: Vec<Symbol>,
    uses: Vec<UsePath>,
    calls: Vec<CallSite>,
    structs: HashMap<String, HashMap<String, String>>,
    field_refs: HashMap<String, Vec<String>>,
    field_uses: Vec<FieldUse>,
    results: HashMap<String, Vec<String>>,
}

pub fn parse_go(path: &str, src: &[u8]) -> ParsedFile {
    parse_go_shared(path, src, &std::sync::Arc::new(HashMap::new()))
}

pub fn parse_go_shared(path: &str, src: &[u8], shared_results: &std::sync::Arc<HashMap<String, Vec<String>>>) -> ParsedFile {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_go::LANGUAGE.into())
        .expect("go grammar loads");
    let tree = parser.parse(src, None).expect("parse");
    let root = tree.root_node();
    let mut st = State {
        src,
        src_path: path,
        scope: Vec::new(),
        caller: Vec::new(),
        recv: Vec::new(),
        locals: Vec::new(),
        symbols: Vec::new(),
        uses: Vec::new(),
        calls: Vec::new(),
        structs: HashMap::new(),
        field_refs: HashMap::new(),
        field_uses: Vec::new(),
        results: (**shared_results).clone(),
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
        path_refs: Vec::new(),
        structs: st.structs,
        field_refs: st.field_refs,
        field_uses: st.field_uses,
        ts_exports: Vec::new(),
        abi_names: Vec::new(),
        results: shared_results.clone(),
        import_bindings: Vec::new(),
        exports: Vec::new(),
    }
}

fn unquote(s: &str) -> String {
    s.trim_matches('"').trim_matches('`').to_string()
}

fn count_complexity(node: Node, src: &[u8]) -> u64 {
    crate::lang::count_complexity(node, src, BRANCH_KINDS, BINARY_KIND)
}

fn add_symbol(st: &mut State, node: Node, kind: &str, name: String, in_impl: bool, is_test: bool) {
    crate::lang::add_symbol(
        &mut st.symbols,
        &st.scope,
        st.src,
        node,
        kind,
        name,
        in_impl,
        is_test,
        SIG_STOP,
        BRANCH_KINDS,
        BINARY_KIND,
    );
}

fn receiver_info(node: Node, src: &[u8]) -> (String, String) {
    if let Some(recv) = node.child_by_field_name("receiver") {
        let mut c = recv.walk();
        for ch in recv.children(&mut c) {
            if ch.kind() == "parameter_declaration" {
                let ty = ch
                    .child_by_field_name("type")
                    .map(|t| text(t, src).trim_start_matches('*').to_string())
                    .unwrap_or_default();
                let var = ch
                    .child_by_field_name("name")
                    .map(|n| text(n, src))
                    .unwrap_or_default();
                return (var, ty);
            }
        }
    }
    (String::new(), String::new())
}

fn parse_results(node: Node, src: &[u8]) -> Vec<String> {
    if node.kind() == "parameter_list" {
        let mut out = Vec::new();
        let mut c = node.walk();
        for ch in node.children(&mut c) {
            if ch.kind() == "parameter_declaration" {
                if let Some(t) = ch.child_by_field_name("type") {
                    out.push(text(t, src));
                }
            }
        }
        out
    } else {
        vec![text(node, src)]
    }
}

fn parse_params(node: Node, src: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        if ch.kind() != "parameter_declaration" {
            continue;
        }
        let ty = ch
            .child_by_field_name("type")
            .map(|t| text(t, src))
            .unwrap_or_default();
        if let Some(n) = ch.child_by_field_name("name") {
            match n.kind() {
                "identifier" => {
                    map.insert(text(n, src), ty);
                }
                "name_list" => {
                    let mut c2 = n.walk();
                    for id in n.children(&mut c2) {
                        if id.kind() == "identifier" {
                            map.insert(text(id, src), ty.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    map
}

fn collect_method_values(node: Node, src: &[u8], self_var: &str, out: &mut Vec<String>) {
    if node.kind() == "selector_expression" {
        let operand = node.child_by_field_name("operand").map(|o| text(o, src)).unwrap_or_default();
        if operand == self_var {
            if let Some(f) = node.child_by_field_name("field") {
                let name = text(f, src);
                if !name.is_empty() && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        collect_method_values(ch, src, self_var, out);
    }
}

fn parse_struct_fields(st: &mut State, type_name: &str, ty_node: Node) {
    if ty_node.kind() != "struct_type" {
        return;
    }
    let fields = st.structs.entry(type_name.to_string()).or_default();
    let mut c = ty_node.walk();
    for ch in ty_node.children(&mut c) {
        let decls: Vec<Node> = if ch.kind() == "field_declaration" {
            vec![ch]
        } else if ch.kind() == "field_declaration_list" {
            let mut c2 = ch.walk();
            ch.children(&mut c2).filter(|d| d.kind() == "field_declaration").collect()
        } else {
            continue;
        };
        for d in decls {
            let ty = d
                .child_by_field_name("type")
                .map(|t| text(t, st.src))
                .unwrap_or_default();
            if let Some(n) = d.child_by_field_name("name") {
                match n.kind() {
                    "identifier" | "field_identifier" => {
                        fields.insert(text(n, st.src), ty);
                    }
                    "name_list" => {
                        let mut c2 = n.walk();
                        for id in n.children(&mut c2) {
                            if id.kind() == "identifier" || id.kind() == "field_identifier" {
                                fields.insert(text(id, st.src), ty.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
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
                                    alias: None,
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
                                            alias: None,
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
                let is_test = st.src_path.ends_with("_test.go") && name.starts_with("Test");
                add_symbol(st, node, "fn", name, false, is_test);
                if let Some(res) = node.child_by_field_name("result") {
                    st.results.insert(q.clone(), parse_results(res, st.src));
                }
                st.caller.push(q);
                if let Some(params) = node.child_by_field_name("parameters") {
                    st.locals.push(parse_params(params, st.src));
                } else {
                    st.locals.push(HashMap::new());
                }
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        visit(ch, st);
                    }
                }
                st.locals.pop();
                st.caller.pop();
            }
            return;
        }
        "method_declaration" => {
            let (rvar, rtype) = receiver_info(node, st.src);
            if let Some(n) = node.child_by_field_name("name") {
                let name = text(n, st.src);
                if !rtype.is_empty() {
                    st.scope.push(rtype.clone());
                    add_symbol(st, node, "fn", name.clone(), true, false);
                    let q = qual(&st.scope, &name);
                    if let Some(res) = node.child_by_field_name("result") {
                        st.results.insert(q.clone(), parse_results(res, st.src));
                    }
                    st.caller.push(q);
                    st.recv.push((rvar.clone(), rtype.clone()));
                    let mut scope = HashMap::new();
                    if !rvar.is_empty() {
                        scope.insert(rvar, rtype.clone());
                    }
                    if let Some(params) = node.child_by_field_name("parameters") {
                        scope.extend(parse_params(params, st.src));
                    }
                    st.locals.push(scope);
                    if let Some(body) = node.child_by_field_name("body") {
                        let mut c = body.walk();
                        for ch in body.children(&mut c) {
                            visit(ch, st);
                        }
                    }
                    st.locals.pop();
                    st.recv.pop();
                    st.caller.pop();
                    st.scope.pop();
                } else {
                    add_symbol(st, node, "fn", name, false, false);
                }
            }
            return;
        }
        "type_declaration" => {
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "type_spec" {
                    if let Some(n) = ch.child_by_field_name("name") {
                        let tn = text(n, st.src);
                        add_symbol(st, ch, "type", tn.clone(), false, false);
                        if let Some(t) = ch.child_by_field_name("type") {
                            parse_struct_fields(st, &tn, t);
                        }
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
                            add_symbol(st, ch, kind, text(n, st.src), false, false);
                        }
                        Some(n) if n.kind() == "name_list" => {
                            let mut c2 = n.walk();
                            for id in n.children(&mut c2) {
                                if id.kind() == "identifier" {
                                    add_symbol(st, ch, kind, text(id, st.src), false, false);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        "assignment_statement" => {
            fn unwrap<'a>(n: Node<'a>) -> Option<Node<'a>> {
                if n.kind() == "expression_list" {
                    n.child(0)
                } else {
                    Some(n)
                }
            }
            if let (Some(lhs), Some(rhs)) = (node.child_by_field_name("left").and_then(unwrap), node.child_by_field_name("right")) {
                if let Some((self_var, self_ty)) = st.recv.last().cloned() {
                    if !self_ty.is_empty() && lhs.kind() == "selector_expression" {
                        let operand = lhs.child_by_field_name("operand").map(|o| text(o, st.src)).unwrap_or_default();
                        if operand == self_var {
                            if let Some(f) = lhs.child_by_field_name("field") {
                                let key = format!("{}.{}", self_ty, text(f, st.src));
                                let mut names = Vec::new();
                                collect_method_values(rhs, st.src, &self_var, &mut names);
                                let entry = st.field_refs.entry(key).or_default();
                                for n in names {
                                    if !entry.contains(&n) {
                                        entry.push(n);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        "short_var_declaration" => {
            fn unwrap_list<'a>(n: Node<'a>) -> Vec<Node<'a>> {
                if n.kind() == "expression_list" {
                    (0..n.named_child_count()).filter_map(|i| n.named_child(i as u32)).collect()
                } else {
                    vec![n]
                }
            }
            if let (Some(lhs), Some(rhs)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) {
                let lefts = unwrap_list(lhs);
                let rights = unwrap_list(rhs);
                if rights.len() == 1 && rights[0].kind() == "call_expression" {
                    if let Some(f) = rights[0].child_by_field_name("function") {
                        let key = match f.kind() {
                            "identifier" => text(f, st.src),
                            "selector_expression" => {
                                let recv = f.child_by_field_name("operand").map(|o| text(o, st.src)).unwrap_or_default();
                                let field = f.child_by_field_name("field").map(|x| text(x, st.src)).unwrap_or_default();
                                let parts: Vec<&str> = recv.split('.').collect();
                                let (self_var, self_ty) = st.recv.last().cloned().unwrap_or_default();
                                if parts.len() == 2 && parts[0] == self_var && !self_ty.is_empty() {
                                    st.structs
                                        .get(&self_ty)
                                        .and_then(|flds| flds.get(parts[1]))
                                        .map(|t| format!("{}::{}", t.trim_start_matches('*').rsplit('.').next().unwrap_or(t), field))
                                        .unwrap_or_default()
                                } else {
                                    String::new()
                                }
                            }
                            _ => String::new(),
                        };
                        if !key.is_empty() {
                            if let Some(res) = st.results.get(&key).cloned() {
                                if let Some(scope) = st.locals.last_mut() {
                                    for (i, l) in lefts.iter().enumerate() {
                                        if l.kind() == "identifier" {
                                            if let Some(ty) = res.get(i) {
                                                scope.insert(text(*l, st.src), ty.clone());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        "call_expression" => {
            if let Some(f) = node.child_by_field_name("function") {
                let (callee, method, receiver, path) = match f.kind() {
                    "identifier" => {
                        let c = text(f, st.src);
                        (c.clone(), false, String::new(), vec![c])
                    }
                    "selector_expression" => (
                        f.child_by_field_name("field")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        true,
                        f.child_by_field_name("operand")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        Vec::new(),
                    ),
                    _ => (text(f, st.src), false, String::new(), Vec::new()),
                };
                {
                    if !callee.is_empty() {
                        let caller = st.caller.last().cloned().unwrap_or_default();
                        let (self_var, self_ty) = st.recv.last().cloned().unwrap_or_default();
                        let base_ty = if receiver.is_empty()
                            || !receiver.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
                        {
                            String::new()
                        } else {
                            let base = receiver.split('.').next().unwrap_or("");
                            if base == self_var && !self_ty.is_empty() {
                                self_ty.clone()
                            } else {
                                st.locals
                                    .iter()
                                    .rev()
                                    .find_map(|m| m.get(base).cloned())
                                    .unwrap_or_default()
                            }
                        };
                        st.calls.push(CallSite {
                            caller: caller.clone(),
                            callee,
                            method,
                            path,
                            receiver,
                            self_var,
                            self_ty,
                            base_ty,
                            reason: None,
                            local_bound: false,
                        });
                    }
                }
            }
        }
        "composite_literal" => {
            let caller = st.caller.last().cloned().unwrap_or_default();
            if let Some(t) = node.child_by_field_name("type") {
                let tn = text(t, st.src);
                let tn = tn.rsplit('.').next().unwrap_or(&tn).to_string();
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        collect_literal_fields(ch, st.src, &tn, &caller, &mut st.field_uses);
                    }
                }
            }
        }
        "selector_expression" => {
            let is_call_fn = node
                .parent()
                .map(|p| p.kind() == "call_expression" && p.child_by_field_name("function").map(|f| f == node).unwrap_or(false))
                .unwrap_or(false);
            if !is_call_fn {
                if let Some(f) = node.child_by_field_name("field") {
                    let caller = st.caller.last().cloned().unwrap_or_default();
                    st.field_uses.push(FieldUse {
                        caller,
                        type_name: String::new(),
                        field: text(f, st.src),
                        write: false,
                    });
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

fn collect_literal_fields(node: Node, src: &[u8], tn: &str, caller: &str, out: &mut Vec<FieldUse>) {
    match node.kind() {
        "literal_value" | "element_list" => {
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                collect_literal_fields(ch, src, tn, caller, out);
            }
        }
        "keyed_element" => {
            if let Some(k) = node.child_by_field_name("key") {
                out.push(FieldUse {
                    caller: caller.to_string(),
                    type_name: tn.to_string(),
                    field: text(k, src),
                    write: true,
                });
            }
        }
        _ => {}
    }
}
