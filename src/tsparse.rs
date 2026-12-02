use crate::lang::{qual, text};
use crate::rustparse::{CallSite, ExportDecl, ImportBinding, ParsedFile, Symbol, UsePath};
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
    imports: Vec<ImportBinding>,
    exports: Vec<ExportDecl>,
    structs: std::collections::HashMap<String, std::collections::HashMap<String, String>>,
    field_uses: Vec<crate::rustparse::FieldUse>,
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
        imports: Vec::new(),
        exports: Vec::new(),
        structs: std::collections::HashMap::new(),
        field_uses: Vec::new(),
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
        field_refs: std::collections::HashMap::new(),
        field_uses: st.field_uses,
        ts_exports: Vec::new(),
        abi_names: Vec::new(),
        results: std::sync::Arc::new(std::collections::HashMap::new()),
        import_bindings: st.imports,
        exports: st.exports,
    }
}

fn count_complexity(node: Node, src: &[u8]) -> u64 {
    crate::lang::count_complexity(node, src, BRANCH_KINDS, BINARY_KIND)
}

fn collect_ts_props(
    node: Node,
    src: &[u8],
    tn: &str,
    structs: &mut std::collections::HashMap<String, std::collections::HashMap<String, String>>,
) {
    let mut c = node.walk();
    for ch in node.children(&mut c) {
        match ch.kind() {
            "property_signature" => {
                if let Some(n) = ch.child_by_field_name("name") {
                    let ty = ch
                        .child_by_field_name("type")
                        .map(|t| text(t, src))
                        .unwrap_or_default();
                    structs.entry(tn.to_string()).or_default().insert(text(n, src), ty);
                }
            }
            "statement_block" | "object_type" => collect_ts_props(ch, src, tn, structs),
            _ => {}
        }
    }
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

fn add_test_symbol(st: &mut State, node: Node, name: &str) {
    crate::lang::add_symbol(
        &mut st.symbols,
        &st.scope,
        st.src,
        node,
        "fn",
        name.to_string(),
        false,
        true,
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
                raw: raw.clone(),
            });
            let clause = node.child_by_field_name("clause").or_else(|| {
                let mut c = node.walk();
                let found = node.children(&mut c).find(|ch| ch.kind() == "import_clause");
                found
            });
            if let Some(clause) = clause {
                let mut c = clause.walk();
                for ch in clause.named_children(&mut c) {
                    match ch.kind() {
                        "named_imports" => {
                            let mut c2 = ch.walk();
                            for spec in ch.named_children(&mut c2) {
                                if spec.kind() != "import_specifier" {
                                    continue;
                                }
                                let imported = spec
                                    .child_by_field_name("name")
                                    .map(|n| text(n, st.src))
                                    .unwrap_or_default();
                                let local = spec
                                    .child_by_field_name("alias")
                                    .map(|n| text(n, st.src))
                                    .unwrap_or_else(|| imported.clone());
                                if !local.is_empty() {
                                    st.imports.push(ImportBinding {
                                        local,
                                        imported: Some(imported),
                                        namespace: false,
                                        source: raw.clone(),
                                    });
                                }
                            }
                        }
                        "namespace_import" => {
                            if let Some(alias) = ch
                                .named_children(&mut ch.walk())
                                .find(|n| n.kind() == "identifier")
                            {
                                let local = text(alias, st.src);
                                if !local.is_empty() {
                                    st.imports.push(ImportBinding {
                                        local,
                                        imported: None,
                                        namespace: true,
                                        source: raw.clone(),
                                    });
                                }
                            }
                        }
                        "identifier" => {
                            let local = text(ch, st.src);
                            if !local.is_empty() {
                                st.imports.push(ImportBinding {
                                    local,
                                    imported: None,
                                    namespace: false,
                                    source: raw.clone(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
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
            if let Some(src_node) = node.child_by_field_name("source") {
                let raw = text(src_node, st.src).trim_matches('"').trim_matches('\'').to_string();
                import_source(node, st);
                if !raw.is_empty() {
                    let clause = node.child_by_field_name("clause").or_else(|| {
                        let mut c = node.walk();
                        let found = node
                            .children(&mut c)
                            .find(|ch| ch.kind() == "export_clause" || ch.kind() == "namespace_export");
                        found
                    });
                    match clause {
                        Some(cl) if cl.kind() == "namespace_export" => {
                            if let Some(id) = cl.named_children(&mut cl.walk()).find(|n| n.kind() == "identifier") {
                                st.exports.push(ExportDecl {
                                    name: text(id, st.src),
                                    source: Some(raw.clone()),
                                    imported: None,
                                    star: false,
                                    namespace: true,
                                });
                            }
                        }
                        Some(cl) => {
                            let is_star = cl
                                .children(&mut cl.walk())
                                .any(|ch| ch.kind() == "*");
                            if is_star {
                                st.exports.push(ExportDecl {
                                    name: String::new(),
                                    source: Some(raw.clone()),
                                    imported: None,
                                    star: true,
                                    namespace: false,
                                });
                            }
                            let mut c2 = cl.walk();
                            for spec in cl.named_children(&mut c2) {
                                if spec.kind() != "export_specifier" {
                                    continue;
                                }
                                let name = spec.child_by_field_name("name").map(|n| text(n, st.src)).unwrap_or_default();
                                let alias = spec.child_by_field_name("alias").map(|n| text(n, st.src));
                                let exported = alias.unwrap_or_else(|| name.clone());
                                if !exported.is_empty() && exported != "default" {
                                    st.exports.push(ExportDecl {
                                        name: exported,
                                        source: Some(raw.clone()),
                                        imported: Some(name),
                                        star: false,
                                        namespace: false,
                                    });
                                }
                            }
                        }
                        None => {
                            st.exports.push(ExportDecl {
                                name: String::new(),
                                source: Some(raw.clone()),
                                imported: None,
                                star: true,
                                namespace: false,
                            });
                        }
                    }
                }
                return;
            }
            if let Some(decl) = node.child_by_field_name("declaration") {
                let is_default = node
                    .children(&mut node.walk())
                    .any(|ch| ch.kind() == "default");
                let before = st.symbols.len();
                visit(decl, st);
                for s in &st.symbols[before..] {
                    let name = if is_default { "default".to_string() } else { s.name.clone() };
                    st.exports.push(ExportDecl {
                        name,
                        source: None,
                        imported: None,
                        star: false,
                        namespace: false,
                    });
                }
                return;
            }
            if let Some(cl) = node.child_by_field_name("clause") {
                let mut c2 = cl.walk();
                for spec in cl.named_children(&mut c2) {
                    if spec.kind() != "export_specifier" {
                        continue;
                    }
                    let name = spec.child_by_field_name("name").map(|n| text(n, st.src)).unwrap_or_default();
                    let alias = spec.child_by_field_name("alias").map(|n| text(n, st.src));
                    let exported = alias.unwrap_or_else(|| name.clone());
                    if !exported.is_empty() && exported != "default" {
                        st.exports.push(ExportDecl {
                            name: exported,
                            source: None,
                            imported: Some(name),
                            star: false,
                            namespace: false,
                        });
                    }
                }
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
                        } else if ch.kind() == "public_field_definition" {
                            if let Some(mn) = ch.child_by_field_name("name") {
                                if let Some(v) = ch.child_by_field_name("value") {
                                    let mname = text(mn, st.src);
                                    let is_fn = v.kind() == "arrow_function" || v.kind() == "function";
                                    if is_fn {
                                        let q = qual(&st.scope, &mname);
                                        add_symbol(st, ch, "fn", mname, true);
                                        st.caller.push(q);
                                        let mut c2 = v.walk();
                                        for x in v.children(&mut c2) {
                                            visit(x, st);
                                        }
                                        st.caller.pop();
                                    } else {
                                        visit(v, st);
                                    }
                                }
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
                let tn = text(n, st.src);
                add_symbol(st, node, "interface", tn.clone(), false);
                if let Some(body) = node.child_by_field_name("body") {
                    collect_ts_props(body, st.src, &tn, &mut st.structs);
                }
            }
            return;
        }
        "type_alias_declaration" => {
            if let Some(n) = node.child_by_field_name("name") {
                let tn = text(n, st.src);
                add_symbol(st, node, "type", tn.clone(), false);
                if let Some(v) = node.child_by_field_name("value") {
                    if v.kind() == "object_type" {
                        collect_ts_props(v, st.src, &tn, &mut st.structs);
                    }
                }
            }
            return;
        }
        "member_expression" => {
            let is_call_fn = node
                .parent()
                .map(|p| p.kind() == "call_expression" && p.child_by_field_name("function").map(|f| f == node).unwrap_or(false))
                .unwrap_or(false);
            if !is_call_fn {
                if let Some(p) = node.child_by_field_name("property") {
                    let caller = st.caller.last().cloned().unwrap_or_default();
                    st.field_uses.push(crate::rustparse::FieldUse {
                        caller,
                        type_name: String::new(),
                        field: text(p, st.src),
                        write: false,
                    });
                }
            }
        }
        "object" => {
            let caller = st.caller.last().cloned().unwrap_or_default();
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "pair" {
                    if let Some(k) = ch.child_by_field_name("key") {
                        st.field_uses.push(crate::rustparse::FieldUse {
                            caller: caller.clone(),
                            type_name: String::new(),
                            field: text(k, st.src),
                            write: true,
                        });
                    }
                }
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            let module_level = st.scope.is_empty() && st.caller.is_empty();
            let kind = node.child(0).map(|c| text(c, st.src)).unwrap_or_else(|| "var".to_string());
            let kind = if kind == "const" { "const" } else { "var" };
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if ch.kind() == "variable_declarator" {
                    if let Some(n) = ch.child_by_field_name("name") {
                        let name = text(n, st.src);
                        let value = ch.child_by_field_name("value");
                        let is_fn = value
                            .map(|v| v.kind() == "arrow_function" || v.kind() == "function")
                            .unwrap_or(false);
                        if module_level {
                            add_symbol(st, ch, if is_fn { "fn" } else { kind }, name.clone(), false);
                        }
                        if is_fn && module_level {
                            if let Some(v) = value {
                                let q = qual(&st.scope, &name);
                                st.caller.push(q);
                                let mut c2 = v.walk();
                                for x in v.children(&mut c2) {
                                    visit(x, st);
                                }
                                st.caller.pop();
                            }
                        } else {
                            if let Some(v) = value {
                                visit(v, st);
                            }
                            let mut c2 = n.walk();
                            for x in n.children(&mut c2) {
                                visit(x, st);
                            }
                        }
                    }
                }
            }
            return;
        }
        "call_expression" => {
            if let Some(f) = node.child_by_field_name("function") {
                let (callee, method, path, receiver) = match f.kind() {
                    "identifier" => {
                        let c = text(f, st.src);
                        (c.clone(), false, vec![c], String::new())
                    }
                    "member_expression" => (
                        f.child_by_field_name("property")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                        true,
                        Vec::new(),
                        f.child_by_field_name("object")
                            .map(|x| text(x, st.src))
                            .unwrap_or_default(),
                    ),
                    _ => (text(f, st.src), false, Vec::new(), String::new()),
                };
                if !callee.is_empty() {
                    let caller = st.caller.last().cloned().unwrap_or_default();
                    let is_test_call = !method && (callee == "test" || callee == "it");
                    st.calls.push(CallSite {
                        caller,
                        callee,
                        method,
                        path,
                        receiver,
                        self_var: String::new(),
                        self_ty: String::new(),
                        base_ty: String::new(),
                        reason: None,
                        local_bound: false,
                    });
                    if is_test_call {
                        if let Some((tname, cb)) = test_callback(node, st.src) {
                            let q = qual(&st.scope, &tname);
                            add_test_symbol(st, node, &tname);
                            st.caller.push(q);
                            visit(cb, st);
                            st.caller.pop();
                            return;
                        }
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

fn test_callback<'a>(node: Node<'a>, src: &[u8]) -> Option<(String, Node<'a>)> {
    let args = node.child_by_field_name("arguments")?;
    let mut name: Option<String> = None;
    let mut cb: Option<Node> = None;
    let mut c = args.walk();
    for ch in args.named_children(&mut c) {
        match ch.kind() {
            "string" => {
                if name.is_none() {
                    let raw = text(ch, src);
                    let t = raw
                        .trim_start_matches('"')
                        .trim_start_matches('\'')
                        .trim_start_matches('`')
                        .trim_end_matches('"')
                        .trim_end_matches('\'')
                        .trim_end_matches('`');
                    name = Some(t.to_string());
                }
            }
            "arrow_function" | "function" => {
                if cb.is_none() {
                    cb = Some(ch);
                }
            }
            _ => {}
        }
    }
    match (name, cb) {
        (Some(n), Some(c)) if !n.is_empty() => Some((n, c)),
        _ => None,
    }
}

pub fn svelte_markup_calls(src: &[u8]) -> Vec<CallSite> {
    let s = String::from_utf8_lossy(src);
    let bytes = s.as_bytes();
    let mut calls = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &s[i..];
        if rest.starts_with("<script") || rest.starts_with("<style") {
            let close = if rest.starts_with("<script") { "</script>" } else { "</style>" };
            if let Some(gt) = rest.find('>') {
                let tag_end = i + gt + 1;
                if let Some(c) = s[tag_end..].find(close) {
                    i = tag_end + c + close.len();
                    continue;
                }
            }
        }
        if rest.starts_with("<!--") {
            if let Some(c) = rest.find("-->") {
                i += c + 3;
                continue;
            }
        }
        if bytes[i] == b'{' {
            if let Some((inner, next)) = extract_braced(&s, i) {
                collect_markup_expr(&inner, &mut calls);
                i = next;
                continue;
            }
        }
        i += s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    calls
}

fn extract_braced(s: &str, open: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut str_ch: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = str_ch {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                str_ch = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => str_ch = Some(b),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((s[open + 1..i].to_string(), i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn find_top_level(hay: &str, needle: &str) -> Option<usize> {
    let bytes = hay.as_bytes();
    let nb = needle.as_bytes();
    let mut depth = 0usize;
    let mut str_ch: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = str_ch {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                str_ch = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => str_ch = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {
                if depth == 0 && i + nb.len() <= bytes.len() && &bytes[i..i + nb.len()] == nb {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

pub fn svelte_markup_field_uses(src: &[u8]) -> Vec<crate::rustparse::FieldUse> {
    let s = String::from_utf8_lossy(src);
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &s[i..];
        if rest.starts_with("<script") || rest.starts_with("<style") {
            let close = if rest.starts_with("<script") { "</script>" } else { "</style>" };
            if let Some(gt) = rest.find('>') {
                let tag_end = i + gt + 1;
                if let Some(c) = s[tag_end..].find(close) {
                    i = tag_end + c + close.len();
                    continue;
                }
            }
        }
        if rest.starts_with("<!--") {
            if let Some(c) = rest.find("-->") {
                i += c + 3;
                continue;
            }
        }
        if bytes[i] == b'{' {
            if let Some((inner, next)) = extract_braced(&s, i) {
                collect_markup_fields(&inner, &mut out);
                i = next;
                continue;
            }
        }
        i += s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    out
}

fn collect_markup_fields(inner: &str, out: &mut Vec<crate::rustparse::FieldUse>) {
    let b = inner.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'.' && i + 1 < b.len() && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_') {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let field = &inner[i + 1..j];
            let prev_ok = i == 0 || b[i - 1] != b'.';
            if prev_ok && !field.is_empty() {
                out.push(crate::rustparse::FieldUse {
                    caller: String::new(),
                    type_name: String::new(),
                    field: field.to_string(),
                    write: false,
                });
            }
            i = j;
            continue;
        }
        i += 1;
    }
}

fn collect_markup_expr(inner: &str, calls: &mut Vec<CallSite>) {
    let t = inner.trim();
    if t.is_empty() || t.starts_with('/') || t.starts_with(':') {
        return;
    }
    let expr = if let Some(rest) = t.strip_prefix('#') {
        let mut parts = rest.trim_start().splitn(2, char::is_whitespace);
        let kw = parts.next().unwrap_or("");
        let mut e = parts.next().unwrap_or("").trim().to_string();
        if kw == "each" || kw == "await" {
            if let Some(idx) = find_top_level(&e, " as ") {
                e = e[..idx].trim().to_string();
            }
            if kw == "await" {
                if let Some(idx) = find_top_level(&e, " then ") {
                    e = e[..idx].trim().to_string();
                }
            }
        }
        e
    } else if let Some(rest) = t.strip_prefix('@') {
        let rest = rest.trim_start();
        match rest.strip_prefix("const") {
            Some(r) => match find_top_level(r, "=") {
                Some(eq) => r[eq + 1..].trim().to_string(),
                None => return,
            },
            None => return,
        }
    } else {
        t.to_string()
    };
    if expr.is_empty() {
        return;
    }
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
        .expect("tsx grammar loads");
    if let Some(tree) = parser.parse(expr.as_bytes(), None) {
        let mut st = State {
            src: expr.as_bytes(),
            scope: Vec::new(),
            caller: Vec::new(),
            symbols: Vec::new(),
            uses: Vec::new(),
            calls: Vec::new(),
            imports: Vec::new(),
            exports: Vec::new(),
            structs: std::collections::HashMap::new(),
            field_uses: Vec::new(),
        };
        visit(tree.root_node(), &mut st);
        calls.extend(st.calls);
    }
}
