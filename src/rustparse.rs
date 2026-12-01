use tree_sitter::{Node, Parser};

#[derive(Clone)]
pub struct ParsedFile {
    pub path: String,
    pub loc: u64,
    pub span: (usize, usize),
    pub complexity: u64,
    pub symbols: Vec<Symbol>,
    pub modules: Vec<ModuleDecl>,
    pub uses: Vec<UsePath>,
    pub calls: Vec<CallSite>,
    pub structs: std::collections::HashMap<String, std::collections::HashMap<String, String>>,
    pub field_refs: std::collections::HashMap<String, Vec<String>>,
    pub results: std::collections::HashMap<String, Vec<String>>,
}

#[derive(Clone)]
pub struct Symbol {
    pub qual: String,
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub span: (usize, usize),
    pub loc: u64,
    pub complexity: u64,
    pub is_test: bool,
    pub in_impl: bool,
    pub parent: String,
}

#[derive(Clone)]
pub struct ModuleDecl {
    pub qual: String,
    pub name: String,
    pub inline: bool,
    pub path_attr: Option<String>,
    pub span: (usize, usize),
    pub loc: u64,
}

#[derive(Clone)]
pub struct UsePath {
    pub segments: Vec<String>,
    pub wildcard: bool,
    pub raw: String,
}

#[derive(Clone)]
pub struct CallSite {
    pub caller: String,
    pub callee: String,
    pub method: bool,
    pub receiver: String,
    pub self_var: String,
    pub self_ty: String,
    pub base_ty: String,
}

struct State<'a> {
    src: &'a [u8],
    scope: Vec<String>,
    in_impl: Vec<bool>,
    caller: Vec<String>,
    pending_attrs: Vec<String>,
    symbols: Vec<Symbol>,
    modules: Vec<ModuleDecl>,
    uses: Vec<UsePath>,
    calls: Vec<CallSite>,
}

pub fn parse_file(path: &str, src: &[u8]) -> ParsedFile {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("rust grammar loads");
    let tree = parser.parse(src, None).expect("parse never fails");
    let root = tree.root_node();
    let mut st = State {
        src,
        scope: Vec::new(),
        in_impl: Vec::new(),
        caller: Vec::new(),
        pending_attrs: Vec::new(),
        symbols: Vec::new(),
        modules: Vec::new(),
        uses: Vec::new(),
        calls: Vec::new(),
    };
    visit(root, &mut st);
    let complexity = 1 + count_complexity(root, src);
    ParsedFile {
        path: path.to_string(),
        loc: (root.end_position().row - root.start_position().row + 1) as u64,
        span: (root.start_byte(), root.end_byte()),
        complexity,
        symbols: st.symbols,
        modules: st.modules,
        uses: st.uses,
        calls: st.calls,
        structs: std::collections::HashMap::new(),
        field_refs: std::collections::HashMap::new(),
        results: std::collections::HashMap::new(),
    }
}

fn text(node: Node, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or("").to_string()
}

fn qual(scope: &[String], name: &str) -> String {
    let mut parts = scope.to_vec();
    parts.push(name.to_string());
    parts.join("::")
}

fn signature_of(node: Node, src: &[u8]) -> String {
    let raw = node.utf8_text(src).unwrap_or("");
    let cut = raw
        .find(['{', ';', '='])
        .unwrap_or(raw.len());
    let head = &raw[..cut];
    let collapsed: String = head.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(240).collect()
}

fn count_complexity(node: Node, src: &[u8]) -> u64 {
    let mut n = 0u64;
    match node.kind() {
        "if_expression" | "while_expression" | "for_expression" | "loop_expression"
        | "match_arm" | "try_expression" => n += 1,
        "binary_operator" => {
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

fn attr_text(node: Node, src: &[u8]) -> Option<String> {
    let attr = node
        .children(&mut node.walk())
        .find(|c| c.kind() == "attribute")?;
    Some(attr.utf8_text(src).ok()?.to_string())
}

fn attr_name_of(attr: &str) -> &str {
    let t = attr.trim_start();
    let end = t
        .find(|c: char| c == '(' || c.is_whitespace())
        .unwrap_or(t.len());
    &t[..end]
}

fn attr_path_value(attr: &str) -> Option<String> {
    if attr_name_of(attr) != "path" {
        return None;
    }
    let bytes = attr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b'"' {
                j += 1;
            }
            return Some(attr[start..j].to_string());
        }
        i += 1;
    }
    None
}

fn leading_ident(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

fn collect_path(node: Node, src: &[u8]) -> Vec<String> {
    if node.kind() == "scoped_identifier" {
        let mut v = Vec::new();
        if let Some(p) = node.child_by_field_name("path") {
            v.extend(collect_path(p, src));
        }
        if let Some(n) = node.child_by_field_name("name") {
            v.push(text(n, src));
        }
        v
    } else {
        vec![text(node, src)]
    }
}

fn parse_use(node: Node, base: Vec<String>, out: &mut Vec<UsePath>, src: &[u8]) {
    match node.kind() {
        "scoped_identifier" | "identifier" | "type_identifier" => {
            let mut all = base;
            all.extend(collect_path(node, src));
            if !all.is_empty() {
                out.push(UsePath {
                    segments: all.clone(),
                    wildcard: false,
                    raw: all.join("::"),
                });
            }
        }
        "scoped_use_list" => {
            let mut base2 = base;
            if let Some(p) = node.child_by_field_name("path") {
                base2.extend(collect_path(p, src));
            }
            if let Some(list) = node.child_by_field_name("list") {
                let mut c = list.walk();
                for ch in list.named_children(&mut c) {
                    parse_use(ch, base2.clone(), out, src);
                }
            }
        }
        "use_list" => {
            let mut c = node.walk();
            for ch in node.named_children(&mut c) {
                parse_use(ch, base.clone(), out, src);
            }
        }
        "use_wildcard" => {
            let mut all = base;
            let mut c = node.walk();
            for ch in node.named_children(&mut c) {
                all.extend(collect_path(ch, src));
            }
            if !all.is_empty() {
                out.push(UsePath {
                    segments: all.clone(),
                    wildcard: true,
                    raw: all.join("::"),
                });
            }
        }
        "use_as_clause" => {
            if let Some(name) = node.child_by_field_name("name") {
                parse_use(name, base, out, src);
            }
        }
        _ => {
            let mut c = node.walk();
            for ch in node.named_children(&mut c) {
                parse_use(ch, base.clone(), out, src);
            }
        }
    }
}

fn add_symbol(st: &mut State, node: Node, kind: &str, name: String, is_test: bool) {
    let q = qual(&st.scope, &name);
    let in_impl = st.in_impl.last().copied().unwrap_or(false);
    let parent = st.scope.join("::");
    st.symbols.push(Symbol {
        span: (node.start_byte(), node.end_byte()),
        loc: (node.end_position().row - node.start_position().row + 1) as u64,
        complexity: 1 + count_complexity(node, st.src),
        signature: signature_of(node, st.src),
        qual: q,
        name,
        kind: kind.to_string(),
        is_test,
        in_impl,
        parent,
    });
}

fn visit(node: Node, st: &mut State) {
    match node.kind() {
        "macro_invocation" => {
            let mut c = node.walk();
            if let Some(tt) = node.children(&mut c).find(|ch| ch.kind() == "token_tree") {
                let raw = text(tt, st.src);
                let bytes = raw.as_bytes();
                let (inner, off) = if bytes.len() >= 2 && bytes[0] == b'{' && bytes[bytes.len() - 1] == b'}' {
                    (&raw[1..raw.len() - 1], tt.start_byte() + 1)
                } else {
                    (raw.as_str(), tt.start_byte())
                };
                const ITEM_HINTS: [&str; 10] = [
                    "mod ", "fn ", "struct ", "enum ", "impl ", "trait ", "const ", "static ", "type ", "use ",
                ];
                if ITEM_HINTS.iter().any(|h| inner.contains(h)) {
                    let mut p = Parser::new();
                    p.set_language(&tree_sitter_rust::LANGUAGE.into())
                        .expect("rust grammar loads");
                    if let Some(tree) = p.parse(inner.as_bytes(), None) {
                        let mut sub = State {
                            src: inner.as_bytes(),
                            scope: st.scope.clone(),
                            in_impl: st.in_impl.clone(),
                            caller: st.caller.clone(),
                            pending_attrs: Vec::new(),
                            symbols: Vec::new(),
                            modules: Vec::new(),
                            uses: Vec::new(),
                            calls: Vec::new(),
                        };
                        visit(tree.root_node(), &mut sub);
                        for mut s in sub.symbols {
                            s.span.0 += off;
                            s.span.1 += off;
                            st.symbols.push(s);
                        }
                        for mut m in sub.modules {
                            m.span.0 += off;
                            m.span.1 += off;
                            st.modules.push(m);
                        }
                        st.uses.extend(sub.uses);
                        st.calls.extend(sub.calls);
                    }
                }
            }
            return;
        }
        "attribute_item" => {
            if let Some(t) = attr_text(node, st.src) {
                st.pending_attrs.push(t);
            }
            return;
        }
        "use_declaration" => {
            st.pending_attrs.clear();
            if let Some(arg) = node.child_by_field_name("argument") {
                parse_use(arg, Vec::new(), &mut st.uses, st.src);
            }
            return;
        }
        "mod_item" => {
            let attrs: Vec<String> = st.pending_attrs.drain(..).collect();
            let path_attr = attrs.iter().find_map(|a| attr_path_value(a));
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = text(name_node, st.src);
                let q = qual(&st.scope, &name);
                let inline = node.child_by_field_name("body").is_some();
                st.modules.push(ModuleDecl {
                    span: (node.start_byte(), node.end_byte()),
                    loc: (node.end_position().row - node.start_position().row + 1) as u64,
                    qual: q,
                    inline,
                    path_attr,
                    name,
                });
                if inline {
                    st.scope.push(st.modules.last().unwrap().name.clone());
                    st.in_impl.push(false);
                    if let Some(body) = node.child_by_field_name("body") {
                        let mut c = body.walk();
                        for ch in body.children(&mut c) {
                            visit(ch, st);
                        }
                    }
                    st.scope.pop();
                    st.in_impl.pop();
                }
            }
            return;
        }
        "function_item" | "function_signature_item" => {
            let attrs: Vec<String> = st.pending_attrs.drain(..).collect();
            let is_test = attrs.iter().any(|a| attr_name_of(a) == "test");
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = text(name_node, st.src);
                let q = qual(&st.scope, &name);
                add_symbol(st, node, "fn", name, is_test);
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
        "impl_item" => {
            st.pending_attrs.clear();
            let type_text = node
                .child_by_field_name("type")
                .map(|t| text(t, st.src))
                .unwrap_or_default();
            let type_name = leading_ident(&type_text);
            if !type_name.is_empty() {
                add_symbol(st, node, "impl", type_name.clone(), false);
                st.scope.push(type_name);
                st.in_impl.push(true);
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        visit(ch, st);
                    }
                }
                st.scope.pop();
                st.in_impl.pop();
            }
            return;
        }
        "struct_item" => {
            let attrs: Vec<String> = st.pending_attrs.drain(..).collect();
            let _ = attrs;
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "struct", text(n, st.src), false);
            }
            return;
        }
        "enum_item" => {
            st.pending_attrs.clear();
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "enum", text(n, st.src), false);
            }
            return;
        }
        "trait_item" => {
            st.pending_attrs.clear();
            if let Some(n) = node.child_by_field_name("name") {
                let name = text(n, st.src);
                add_symbol(st, node, "trait", name.clone(), false);
                st.scope.push(name);
                st.in_impl.push(false);
                if let Some(body) = node.child_by_field_name("body") {
                    let mut c = body.walk();
                    for ch in body.children(&mut c) {
                        visit(ch, st);
                    }
                }
                st.scope.pop();
                st.in_impl.pop();
            }
            return;
        }
        "const_item" => {
            st.pending_attrs.clear();
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "const", text(n, st.src), false);
            }
            return;
        }
        "static_item" => {
            st.pending_attrs.clear();
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "static", text(n, st.src), false);
            }
            return;
        }
        "type_item" => {
            st.pending_attrs.clear();
            if let Some(n) = node.child_by_field_name("name") {
                add_symbol(st, node, "type", text(n, st.src), false);
            }
            return;
        }
        "call_expression" => {
            if let Some(f) = node.child_by_field_name("function") {
                let (callee, method) = match f.kind() {
                    "identifier" => (text(f, st.src), false),
                    "field_expression" => (
                        f.child_by_field_name("field")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        true,
                    ),
                    "scoped_identifier" => {
                        let segs = collect_path(f, st.src);
                        (segs.last().cloned().unwrap_or_default(), false)
                    }
                    _ => (leading_ident(&text(f, st.src)), false),
                };
                if let Some(caller) = st.caller.last() {
                    if !callee.is_empty() {
                        st.calls.push(CallSite {
                            caller: caller.clone(),
                            callee,
                            method,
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
