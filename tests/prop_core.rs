use carto::lang::glob_match;
use carto::query::jaccard;
use carto::query::token_set;
use carto::model::{normalize_rel, tarjan_scc};
use proptest::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};

fn reference_glob_match(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (pl, nl) = (p.len(), n.len());
    let mut dp = vec![vec![false; nl + 1]; pl + 1];
    dp[pl][nl] = true;
    for i in (0..pl).rev() {
        for j in (0..=nl).rev() {
            dp[i][j] = match p[i] {
                '*' => dp[i + 1][j] || (j < nl && dp[i][j + 1]),
                '?' => j < nl && dp[i + 1][j + 1],
                c => j < nl && n[j] == c && dp[i + 1][j + 1],
            };
        }
    }
    dp[0][0]
}

proptest! {
    #[test]
    fn glob_match_agrees_with_dp_reference(pat in "[a-z*?./\\\\]{0,12}", name in "[a-z./\\\\]{0,12}") {
        prop_assert_eq!(
            glob_match(&pat, &name),
            reference_glob_match(&pat, &name),
            "pat={:?} name={:?}", pat, name
        );
    }

    #[test]
    fn glob_match_literal_matches_only_itself(name in "[a-z0-9_/-]{0,16}") {
        let with_suffix = format!("{}x", name);
        let with_prefix = format!("x{}", name);
        prop_assert!(glob_match(&name, &name));
        prop_assert!(!glob_match(&name, &with_suffix));
        prop_assert!(!glob_match(&name, &with_prefix));
    }

    #[test]
    fn glob_star_matches_any_run(prefix in "[a-z]{0,4}", suffix in "[a-z]{0,4}", name in "[a-z/]{0,10}") {
        let p_star = format!("{}*", prefix);
        let star_s = format!("*{}", suffix);
        let p_star_s = format!("{}*{}", prefix, suffix);
        let p_name = format!("{}{}", prefix, name);
        let name_s = format!("{}{}", name, suffix);
        let p_name_s = format!("{}{}{}", prefix, name, suffix);
        prop_assert!(glob_match("*", &name));
        prop_assert!(glob_match(&p_star, &p_name));
        prop_assert!(glob_match(&star_s, &name_s));
        prop_assert!(glob_match(&p_star_s, &p_name_s));
    }

    #[test]
    fn glob_question_matches_exactly_one_char(name in "[a-z]{0,10}") {
        prop_assert_eq!(glob_match("?", &name[..name.len().min(1)]), !name.is_empty());
        prop_assert!(glob_match("a?c", "abc"));
        prop_assert!(!glob_match("a?c", "ac"));
        prop_assert!(!glob_match("?", ""));
    }
}

fn reachable(adj: &HashMap<String, Vec<String>>, start: &str) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut stack = vec![start.to_string()];
    while let Some(v) = stack.pop() {
        if !seen.insert(v.clone()) {
            continue;
        }
        if let Some(ns) = adj.get(&v) {
            for n in ns {
                stack.push(n.clone());
            }
        }
    }
    seen
}

fn reference_sccs(ids: &[String], adj: &HashMap<String, Vec<String>>) -> Vec<Vec<String>> {
    let mut reach: HashMap<&str, HashSet<String>> = HashMap::new();
    for id in ids {
        reach.insert(id, reachable(adj, id));
    }
    let mut classes: Vec<Vec<String>> = Vec::new();
    let mut assigned: HashSet<String> = HashSet::new();
    for u in ids {
        if assigned.contains(u) {
            continue;
        }
        let self_loop = adj.get(u).map(|ns| ns.contains(u)).unwrap_or(false);
        let mut class: Vec<String> = vec![u.clone()];
        for v in ids {
            if v == u {
                continue;
            }
            let fwd = reach.get(u.as_str()).map(|r| r.contains(v)).unwrap_or(false);
            let bwd = reach.get(v.as_str()).map(|r| r.contains(u.as_str())).unwrap_or(false);
            if fwd && bwd {
                class.push(v.clone());
            }
        }
        class.sort();
        if class.len() > 1 || (class.len() == 1 && self_loop) {
            for m in &class {
                assigned.insert(m.clone());
            }
            classes.push(class);
        } else {
            assigned.insert(u.clone());
        }
    }
    classes.sort();
    classes
}

fn graph_strategy() -> impl Strategy<Value = (Vec<String>, HashMap<String, Vec<String>>)> {
    let ids = prop::collection::vec("[a-z]{1,2}", 1..=8).prop_map(|v| {
        let mut s: Vec<String> = v;
        s.sort();
        s.dedup();
        s
    });
    (ids,).prop_flat_map(|(ids,)| {
        let n = ids.len();
        prop::collection::vec(prop::collection::vec(0..n, 0..=n), 0..=n).prop_map(move |adj_lists| {
            let mut adj: HashMap<String, Vec<String>> = HashMap::new();
            for (i, ns) in adj_lists.iter().enumerate() {
                adj.insert(ids[i].clone(), ns.iter().map(|&j| ids[j].clone()).collect());
            }
            (ids.clone(), adj)
        })
    })
}

proptest! {
    #[test]
    fn tarjan_scc_agrees_with_reachability_reference((ids, adj) in graph_strategy()) {
        prop_assert_eq!(tarjan_scc(&ids, &adj), reference_sccs(&ids, &adj));
    }

    #[test]
    fn tarjan_scc_output_is_sorted_and_deduped((ids, adj) in graph_strategy()) {
        let got = tarjan_scc(&ids, &adj);
        let mut sorted = got.clone();
        sorted.sort();
        prop_assert!(got == sorted);
        for scc in &got {
            let mut s = scc.clone();
            s.sort();
            s.dedup();
            prop_assert_eq!(&s, scc);
            prop_assert!(scc.len() > 1 || adj.get(&scc[0]).map(|ns| ns.contains(&scc[0])).unwrap_or(false));
        }
    }

    #[test]
    fn tarjan_scc_members_are_mutually_reachable((ids, adj) in graph_strategy()) {
        for scc in tarjan_scc(&ids, &adj) {
            for u in &scc {
                let r = reachable(&adj, u);
                for v in &scc {
                    prop_assert!(r.contains(v), "{:?} cannot reach {:?} within one SCC", u, v);
                }
            }
        }
    }

    #[test]
    fn tarjan_scc_condensation_is_acyclic((ids, adj) in graph_strategy()) {
        let sccs = tarjan_scc(&ids, &adj);
        let scc_of: HashMap<&str, usize> = sccs
            .iter()
            .enumerate()
            .flat_map(|(i, scc)| scc.iter().map(move |m| (m.as_str(), i)))
            .collect();
        let mut dag: HashMap<usize, HashSet<usize>> = HashMap::new();
        for (u, ns) in &adj {
            if let Some(&a) = scc_of.get(u.as_str()) {
                for v in ns {
                    if let Some(&b) = scc_of.get(v.as_str()) {
                        if a != b {
                            dag.entry(a).or_default().insert(b);
                        }
                    }
                }
            }
        }
        fn dfs(dag: &HashMap<usize, HashSet<usize>>, color: &mut HashMap<usize, u8>, u: usize) -> bool {
            color.insert(u, 1);
            if let Some(ns) = dag.get(&u) {
                for &v in ns {
                    match color.get(&v).copied() {
                        Some(1) => return false,
                        None if !dfs(dag, color, v) => return false,
                        _ => {}
                    }
                }
            }
            color.insert(u, 2);
            true
        }
        let mut color: HashMap<usize, u8> = HashMap::new();
        for i in 0..sccs.len() {
            prop_assert!(dfs(&dag, &mut color, i), "cycle found in SCC condensation");
        }
    }
}

proptest! {
    #[test]
    fn normalize_rel_is_idempotent(path in "[a-z./]{0,24}") {
        prop_assert_eq!(normalize_rel(&normalize_rel(&path)), normalize_rel(&path));
    }

    #[test]
    fn normalize_rel_output_has_clean_components(path in "[a-z./]{0,24}") {
        let out = normalize_rel(&path);
        if out != "." {
            for comp in out.split('/') {
                prop_assert!(!comp.is_empty() && comp != "." && comp != "..", "bad component in {:?}", out);
            }
        }
    }

    #[test]
    fn normalize_rel_drops_dot_and_collapses_dotdot(extra in "[a-z]{1,6}") {
        prop_assert_eq!(normalize_rel("./x"), "x");
        prop_assert_eq!(normalize_rel("a/./b"), "a/b");
        prop_assert_eq!(normalize_rel("a/b/../c"), "a/c");
        prop_assert_eq!(normalize_rel(&format!("a/{}/../b", extra)), "a/b");
        prop_assert_eq!(normalize_rel(""), ".");
    }
}


proptest! {
    #[test]
    fn token_set_tokens_are_clean(text in "[A-Za-z0-9_ !@#$%^&*()\\-\\+=\\[\\]{};':\",.<>/?\\\\|`~]{0,60}") {
        for t in token_set(&text) {
            prop_assert!(t.len() >= 2, "token {:?} shorter than 2", t);
            prop_assert!(t.chars().all(|c| c.is_alphanumeric()), "token {:?} not alphanumeric", t);
            prop_assert_eq!(t.as_str(), t.to_lowercase(), "token {:?} not lowercase", t);
            prop_assert!(!matches!(t.as_str(), "fn" | "let" | "mut" | "pub" | "use" | "if" | "else" | "for" | "while" | "return" | "match" | "struct" | "impl" | "mod" | "fn"), "keyword {:?} leaked", t);
        }
    }

    #[test]
    fn token_set_splits_on_non_alphanumeric(text in "[qw]{0,10}", sep in prop::sample::select(vec![" ", "-", "/", ".", ",", "(", ")", "{", "}"]), tail in "[qz]{2,10}") {
        let joined = format!("{}{}{}", text, sep, tail);
        let toks = token_set(&joined);
        let want: BTreeSet<String> = [text.as_str(), tail.as_str()]
            .into_iter()
            .filter(|t| t.len() >= 2)
            .map(|t| t.to_string())
            .collect();
        prop_assert_eq!(toks, want);
    }

    #[test]
    fn token_set_empty_on_noise_and_keywords(s in "[ !@#$%^&*()\\-\\+=\\[\\]]{0,20}", kw in prop::sample::select(vec!["fn", "let", "mut", "pub", "use", "if", "else", "for", "while", "return", "match", "struct", "impl", "mod"])) {
        let text = format!("{s} {kw} {s}");
        prop_assert!(token_set(&text).is_empty());
    }

    #[test]
    fn jaccard_is_symmetric_in_unit_interval(a in token_strategy(), b in token_strategy()) {
        let s = jaccard(&a, &b);
        prop_assert!(s >= 0.0 && s <= 1.0, "jaccard out of range: {}", s);
        prop_assert_eq!(s, jaccard(&b, &a));
    }

    #[test]
    fn jaccard_identical_sets_are_one_disjoint_are_zero(a in token_strategy()) {
        if !a.is_empty() {
            prop_assert_eq!(jaccard(&a, &a), 1.0);
        }
        let b: BTreeSet<String> = (0..a.len()).map(|i| format!("disjoint_{i}")).collect();
        if !a.is_empty() {
            prop_assert_eq!(jaccard(&a, &b), 0.0);
        }
    }

    #[test]
    fn jaccard_subset_bound(a in token_strategy(), extra in "[A-Za-z0-9_]{2,8}") {
        let mut b = a.clone();
        b.insert(extra.to_lowercase());
        if a.is_empty() {
            prop_assert_eq!(jaccard(&a, &b), 0.0);
        } else if b.len() == a.len() {
            prop_assert_eq!(jaccard(&a, &b), 1.0);
        } else {
            let s = jaccard(&a, &b);
            let expected = a.len() as f64 / (a.len() + 1) as f64;
            prop_assert!((s - expected).abs() < 1e-12, "subset jaccard {} != {}", s, expected);
        }
    }

    #[test]
    fn jaccard_empty_is_zero(a in token_strategy()) {
        let empty: BTreeSet<String> = BTreeSet::new();
        prop_assert_eq!(jaccard(&empty, &a), 0.0);
        prop_assert_eq!(jaccard(&a, &empty), 0.0);
        prop_assert_eq!(jaccard(&empty, &empty), 0.0);
    }
}

fn token_strategy() -> impl Strategy<Value = BTreeSet<String>> {
    prop::collection::vec("[A-Za-z0-9_]{0,8}", 0..=20).prop_map(|v| v.into_iter().collect())
}
