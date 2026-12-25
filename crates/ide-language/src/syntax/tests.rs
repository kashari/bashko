use super::*;
use crate::FoldKind;
use ide_core::{OutlineItem, Pos, SymbolKind, Visibility};

fn syntax() -> &'static Syntax {
    static S: OnceLock<Syntax> = OnceLock::new();
    S.get_or_init(Syntax::new)
}

fn lang(id: &str) -> LanguageId {
    LanguageId::new(id)
}

/// Renders an outline as indented `Kind name` lines.
fn render(items: &[OutlineItem]) -> String {
    fn go(items: &[OutlineItem], depth: usize, out: &mut String) {
        for i in items {
            out.push_str(&format!("{:indent$}{:?} {}\n", "", i.kind, i.name, indent = depth * 2));
            go(&i.children, depth + 1, out);
        }
    }
    let mut out = String::new();
    go(items, 0, &mut out);
    out
}

fn check_outline(id: &str, src: &str, expected: &str) {
    let actual = render(&syntax().outline(&lang(id), src));
    let expected = expected.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>();
    let base = expected.iter().map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    let expected: String = expected.iter().map(|l| format!("{}\n", &l[base..])).collect();
    assert_eq!(actual, expected, "outline for {id}:\n{actual}");
}

fn tags(id: &str, src: &str) -> Vec<(String, SymbolKind, Option<String>)> {
    syntax().tags(&lang(id), src).into_iter().map(|t| (t.name, t.kind, t.container)).collect()
}

fn has_tag(
    tags: &[(String, SymbolKind, Option<String>)],
    name: &str,
    kind: SymbolKind,
    container: Option<&str>,
) -> bool {
    tags.iter().any(|(n, k, c)| n == name && *k == kind && c.as_deref() == container)
}

fn folds(id: &str, src: &str) -> Vec<(u32, u32, FoldKind)> {
    syntax().folding(&lang(id), src).into_iter().map(|f| (f.start_line, f.end_line, f.kind)).collect()
}

#[test]
fn all_outline_queries_compile() {
    let mut errors = Vec::new();
    for g in &syntax().grammars {
        if let Err(e) = outline::OutlineQuery::new(&g.language, g.spec.outline) {
            errors.push(format!("{}: {e}", g.spec.name));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn every_grammar_parses_without_abi_errors() {
    for g in &syntax().grammars {
        assert!(parse(&g.language, "x", None).is_some(), "{} failed to parse", g.spec.name);
    }
}

#[test]
fn syntax_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Syntax>();
}

#[test]
fn unity_yaml_respects_the_parse_limit() {
    let language = lang("unity-yaml");
    let mut src = String::from("--- !u!1 &1\nGameObject:\n  m_Name: Player\n");
    src.push_str(&" ".repeat(MAX_PARSE_BYTES));
    assert!(syntax().outline(&language, &src).is_empty());
    assert!(syntax().highlights(&language, &src).is_none());
}

#[test]
fn supports_resolves_language_ids_and_grammar_names() {
    let s = syntax();
    for id in ["rust", "typescriptreact", "javascriptreact", "shellscript", "jsonc", "tsx"] {
        assert!(s.supports(&lang(id)), "{id}");
    }
    assert!(!s.supports(&lang("plaintext")));
    assert!(s.outline(&lang("plaintext"), "hello").is_empty());
    assert!(s.folding(&lang("nope"), "a\nb").is_empty());
    assert!(!s.fingerprint().is_empty());
    assert!(s.has_symbols(&lang("rust")));
    assert!(!s.has_symbols(&lang("json")));
    assert!(!s.has_symbols(&lang("markdown")));
    assert!(!s.has_symbols(&lang("plaintext")));
}

#[test]
fn user_languages_map_onto_bundled_grammars() {
    let cfg: crate::LanguageConfig =
        toml::from_str("id = \"mylang\"\nname = \"Mine\"\ntree-sitter = \"rust\"\n").unwrap();
    let missing: crate::LanguageConfig =
        toml::from_str("id = \"other\"\nname = \"Other\"\ntree-sitter = \"no-such-grammar\"\n").unwrap();
    let s = Syntax::with_languages(&[cfg, missing]);
    assert!(s.supports(&lang("mylang")));
    assert!(!s.supports(&lang("other")));
    assert_eq!(s.tags(&lang("mylang"), "fn a() {}").len(), 1);
}

#[test]
fn parallel_use_from_many_threads() {
    let src = "fn a() {}\nstruct B { x: i32 }\n";
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..50 {
                    assert_eq!(syntax().tags(&lang("rust"), src).len(), 3);
                    assert_eq!(syntax().tags(&lang("go"), "package m\nfunc f() {}\n").len(), 1);
                }
            });
        }
    });
}

// ---- outlines per language ----

#[test]
fn outline_rust() {
    let src = r#"
use std::fmt;

pub struct Foo<T> {
    a: i32,
    pub b: T,
}

enum E { A, B(i32) }

trait Tr {
    fn req(&self);
    fn prov(&self) {}
}

impl<T> Foo<T> {
    pub fn new() -> Self { todo!() }
    fn inner() {
        fn nested() {}
    }
}

impl fmt::Display for Foo<i32> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { Ok(()) }
}

mod m {
    pub const K: u32 = 1;
    macro_rules! mac { () => {} }
    type Alias = u8;
}

fn main() {}
"#;
    check_outline(
        "rust",
        src,
        "
        Struct Foo
          Field a
          Field b
        Enum E
          EnumMember A
          EnumMember B
        Trait Tr
          Method req
          Method prov
        Namespace impl Foo<T>
          Method new
          Method inner
            Function nested
        Namespace impl fmt::Display for Foo<i32>
          Method fmt
        Module m
          Constant K
          Macro mac
          TypeAlias Alias
        Function main
        ",
    );
    let t = tags("rust", src);
    assert!(has_tag(&t, "new", SymbolKind::Method, Some("Foo")));
    assert!(has_tag(&t, "fmt", SymbolKind::Method, Some("Foo")));
    assert!(has_tag(&t, "nested", SymbolKind::Function, Some("inner")));
    assert!(has_tag(&t, "K", SymbolKind::Constant, Some("m")));
    assert!(!t.iter().any(|(n, _, _)| n.starts_with("impl")), "impl blocks are not symbols");
}

#[test]
fn outline_ranges_are_utf16() {
    let src = "/* 😀 é */ fn café() {}\n";
    let items = syntax().outline(&lang("rust"), src);
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.name, "café");
    // "/* 😀 é */ " is 11 UTF-16 units (the emoji counts twice).
    assert_eq!(item.range.start, Pos::new(0, 11));
    assert_eq!(item.selection_range.start, Pos::new(0, 14));
    assert_eq!(item.selection_range.end, Pos::new(0, 18));
    assert_eq!(item.range.end, Pos::new(0, 23));
}

#[test]
fn outline_typescript() {
    let src = r#"
import { a } from "a";
export interface Shape {
  area(): number;
  name: string;
}
export class Circle implements Shape {
  private r = 1;
  constructor(r: number) { this.r = r; }
  area(): number { return 3 * this.r; }
  handler = () => {};
}
enum Color { Red, Green = 2 }
type Id = string;
namespace NS { export function f() {} }
export function top(x: number): void {}
export const arrow = (y: string) => y;
const K = 1;
let v = 2;
"#;
    check_outline(
        "typescript",
        src,
        "
        Interface Shape
          Method area
          Property name
        Class Circle
          Field r
          Constructor constructor
          Method area
          Method handler
        Enum Color
          EnumMember Red
          EnumMember Green
        TypeAlias Id
        Namespace NS
          Function f
        Function top
        Function arrow
        Constant K
        Variable v
        ",
    );
    let t = tags("typescript", src);
    assert!(has_tag(&t, "area", SymbolKind::Method, Some("Circle")));
    assert!(has_tag(&t, "Circle", SymbolKind::Class, None));
}

#[test]
fn outline_tsx_and_jsx() {
    let src = "export function App() {\n  return <div className=\"x\">\n    <Child />\n  </div>;\n}\nclass Widget extends React.Component { render() { return <span/>; } }\n";
    let expected = "
        Function App
        Class Widget
          Method render
        ";
    check_outline("typescriptreact", src, expected);
    check_outline("javascriptreact", src, expected);
    assert!(folds("typescriptreact", src).contains(&(0, 4, FoldKind::Region)));
}

#[test]
fn outline_javascript() {
    check_outline(
        "javascript",
        r#"
class A extends B {
  #priv = 1;
  constructor() { super(); }
  static s() {}
}
function f(a, b) {}
function* gen() {}
const g = () => {};
module.exports.k = function () {};
var old = 1;
"#,
        "
        Class A
          Field #priv
          Constructor constructor
          Method s
        Function f
        Function gen
        Function g
        Function k
        Variable old
        ",
    );
}

#[test]
fn outline_go() {
    let src = r#"package main

import (
	"fmt"
)

type Server struct {
	Addr string
}

type Handler interface {
	Serve(w int) error
}

func (s *Server) Start() error { return nil }

func main() {}

const Version = "1"
"#;
    check_outline(
        "go",
        src,
        "
        Package main
        Struct Server
          Field Addr
        Interface Handler
          Method Serve
        Method Start
        Function main
        Constant Version
        ",
    );
    let t = tags("go", src);
    assert!(has_tag(&t, "Start", SymbolKind::Method, Some("Server")));
    assert!(has_tag(&t, "main", SymbolKind::Function, None));
}

#[test]
fn outline_java() {
    check_outline(
        "java",
        r#"
package com.x;
import java.util.List;
public class A extends B {
    private static final int K = 1;
    public A(String n) { }
    public void go(int x) {}
    enum Inner { X, Y }
    interface I { void m(); }
    record R(int a) {}
}
"#,
        "
        Class A
          Field K
          Constructor A
          Method go
          Enum Inner
            EnumMember X
            EnumMember Y
          Interface I
            Method m
          Class R
        ",
    );
}

#[test]
fn outline_bash() {
    check_outline(
        "shellscript",
        "#!/bin/bash\nNAME=foo\nbuild() {\n  echo hi\n}\nfunction deploy {\n  echo x\n}\n",
        "
        Variable NAME
        Function build
        Function deploy
        ",
    );
}

#[test]
fn outline_data_formats_are_outline_only() {
    let json = "{\n  \"name\": \"x\",\n  \"scripts\": {\n    \"build\": \"y\"\n  }\n}\n";
    check_outline(
        "json",
        json,
        "
        Key name
        Key scripts
          Key build
        ",
    );
    assert!(tags("json", json).is_empty());
    check_outline(
        "yaml",
        "on:\n  push:\n    branches: [main]\njobs:\n  build: {}\n",
        "
        Key on
          Key push
            Key branches
        Key jobs
          Key build
        ",
    );
    check_outline(
        "toml",
        "[package]\nname = \"x\"\n\n[[bin]]\nname = \"b\"\n",
        "
        Module package
          Key name
        Module bin
          Key name
        ",
    );
    check_outline(
        "markdown",
        "# Title\n\nIntro\n\n## A\n\ntext\n\n### Sub\n\n## B\n",
        "
        Key Title
          Key A
            Key Sub
          Key B
        ",
    );
    assert!(tags("markdown", "# Title\n").is_empty());
}

#[test]
fn outline_html_css_xml() {
    check_outline(
        "html",
        "<html>\n<body>\n  <div id=\"main\"><p>hi</p></div>\n  <script>let a = 1;</script>\n</body>\n</html>\n",
        "
        Field html
          Field body
            Field div
            Field script
              Variable a
        ",
    );
    check_outline(
        "css",
        ":root {\n  --accent: #fff;\n}\n.a, .b > c { color: red; }\n@media (max-width: 10px) {\n  .x { y: 1 }\n}\n",
        "
        Class :root
          Variable --accent
        Class .a, .b > c
        Namespace @media
          Class .x
        ",
    );
    check_outline(
        "xml",
        "<?xml version=\"1.0\"?>\n<project>\n  <dependencies>\n    <dependency/>\n  </dependencies>\n</project>\n",
        "
        Field project
          Field dependencies
            Field dependency
        ",
    );
}

// ---- folding ----

#[test]
fn folding_rust() {
    let src = r#"use a;
use b::{
    c,
};

// one
// two
// three
fn f() {
    let v = vec![
        1,
    ];
}

/* block
   comment */
// region Helpers
fn g() {}
// endregion
"#;
    assert_eq!(
        folds("rust", src),
        vec![
            (0, 3, FoldKind::Imports),
            (1, 3, FoldKind::Region),
            (5, 7, FoldKind::Comment),
            (8, 12, FoldKind::Region),
            (9, 11, FoldKind::Region),
            (14, 15, FoldKind::Comment),
            (16, 18, FoldKind::Region),
        ]
    );
}

#[test]
fn folding_typescript_import_run_ending_with_multiline_import() {
    let src = "import { ZodError } from 'zod'\nimport { Library } from './library.js'\nimport {\n  CreationIntent,\n} from './creation-assistant.js'\n";
    assert!(folds("typescript", src).contains(&(0, 4, FoldKind::Imports)));
}

#[test]
fn folding_script_imports_in_web_containers() {
    use ide_core::DocId;
    use std::sync::Arc;

    let src = "<template><div/></template>\n<script setup lang=\"ts\">\nimport { ref, normalizeStyle } from 'vue'\nimport { Button, CheckableTagGroup, Divider, Space } from 'antdv-next'\n</script>\n";
    let cache = SyntaxCache::new(Arc::new(Syntax::new()));
    for id in ["vue", "html", "svelte", "jsp"] {
        let expected = (2, 3, FoldKind::Imports);
        assert!(folds(id, src).contains(&expected), "{id}");
        let doc = DocId::next();
        cache.open(doc, &lang(id), 0);
        let cached = cache.folding(doc, &lang(id), 0, src);
        assert!(cached.iter().any(|f| (f.start_line, f.end_line, f.kind) == expected), "{id}");
    }

    let js = "<script>\r\nimport a from 'a'\r\nimport b from 'b'\r\n</script>\r\n";
    assert!(folds("vue", js).contains(&(1, 2, FoldKind::Imports)));
    let json = "<script type=\"application/json\">\nimport a from 'a'\nimport b from 'b'\n</script>\n";
    assert!(!folds("vue", json).iter().any(|f| f.2 == FoldKind::Imports));
}

#[test]
fn folding_xml_custom_regions() {
    for (start, end) in [
        ("<!--region要折叠的内容-->", "<!-- endregion -->"),
        ("<!--region name-->", "<!--endregion-->"),
        ("<!-- <editor-fold desc=\"Head\"> -->", "<!-- </editor-fold> -->"),
    ] {
        let text = format!("<project>\n  {start}\n  <name>demo</name>\n  {end}\n</project>\n");
        assert!(folds("xml", &text).contains(&(1, 3, FoldKind::Region)), "{text}");
    }
}

#[test]
fn folding_custom_regions_use_configured_comment_tokens() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../../fixtures/folding/regions.json")).unwrap();
    let registry = LanguageRegistry::load(None).unwrap();
    let cache = SyntaxCache::new(std::sync::Arc::new(Syntax::new()));
    for language in fixture["languages"].as_array().unwrap() {
        let id = language.as_str().unwrap();
        let cfg = registry.get(&lang(id)).unwrap();
        let mut tokens = Vec::new();
        if let Some(line) = &cfg.line_comment {
            tokens.push((line.as_str(), ""));
        }
        if let Some((open, close)) = &cfg.block_comment {
            tokens.push((open.as_str(), close.as_str()));
        }
        for (open, close) in tokens {
            for space in ["", " ", "  "] {
                // Word delimiters require a separator in the language itself.
                if space.is_empty() && open.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                    continue;
                }
                let wrap = |body: &str| format!("  {open}{space}{body}{space}{close}");
                for marker in fixture["markers"].as_array().unwrap() {
                    let start = wrap(marker["start"].as_str().unwrap());
                    let end = wrap(marker["end"].as_str().unwrap());
                    let tokens = folding::CommentTokens::from(&cfg);
                    assert_eq!(folding::region_marker(&start, &tokens), Some(true), "{id}: {start}");
                    assert_eq!(folding::region_marker(&end, &tokens), Some(false), "{id}: {end}");
                    // Ruby block delimiters must occupy separate lines; Haskell
                    // interprets `--` followed immediately by a symbol as an operator.
                    if (id == "ruby" && open == "=begin") || (id == "haskell" && space.is_empty()) {
                        continue;
                    }
                    let text = format!("{start}\n\n{end}\n");
                    let expected = vec![(0, 2, FoldKind::Region)];
                    assert_eq!(folds(id, &text), expected, "{id}: {text}");
                    let doc = ide_core::DocId::next();
                    cache.open(doc, &lang(id), 0);
                    let actual = cache.folding(doc, &lang(id), 0, &text);
                    assert_eq!(cache.folding(doc, &lang(id), 0, &text), actual);
                    cache.close(doc);
                    assert_eq!(
                        actual.iter().map(|f| (f.start_line, f.end_line, f.kind)).collect::<Vec<_>>(),
                        expected,
                        "cached {id}: {text}"
                    );
                    let nested = format!("{end}\n\n{start}\n{start}\n\n{end}\n{end}\n{start}\n");
                    assert_eq!(
                        folds(id, &nested),
                        vec![(2, 6, FoldKind::Region), (3, 5, FoldKind::Region)],
                        "nested {id}: {nested}"
                    );
                }
                for invalid in fixture["invalid"].as_array().unwrap() {
                    let start = wrap(invalid.as_str().unwrap());
                    assert_eq!(
                        folding::region_marker(&start, &folding::CommentTokens::from(&cfg)),
                        None,
                        "invalid {id}: {start}"
                    );
                }
            }
        }
    }
}

#[test]
fn folding_data_and_markup() {
    assert_eq!(
        folds("json", "{\n  \"a\": [\n    1\n  ],\n  \"b\": {}\n}\n"),
        vec![(0, 5, FoldKind::Region), (1, 3, FoldKind::Region)]
    );
    assert_eq!(
        folds("yaml", "a:\n  b: 1\n  c:\n    - x\n    - y\nd: 2\n"),
        vec![(0, 4, FoldKind::Region), (2, 4, FoldKind::Region)]
    );
    assert_eq!(
        folds("html", "<div>\n  <!-- a\n  b -->\n  <p>x</p>\n</div>\n"),
        vec![(0, 4, FoldKind::Region), (1, 2, FoldKind::Comment)]
    );
    assert_eq!(
        folds("markdown", "# A\n\ntext\n\n```rust\nfn x() {}\n```\n\n# B\n\nmore\n"),
        vec![(0, 6, FoldKind::Region), (4, 6, FoldKind::Region), (8, 10, FoldKind::Region)]
    );
}

#[test]
fn folding_go_imports() {
    assert_eq!(
        folds("go", "package main\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n\nfunc main() {\n}\n"),
        vec![(2, 5, FoldKind::Imports), (7, 8, FoldKind::Region)]
    );
}

#[test]
fn go_compact_folds_keep_only_single_line_statements_inline() {
    let src = r#"package main

func f() {
    if err != nil {
        return err
    }
    if err != nil {
        return err // keep the comment on its own line
    }
    switch mode {
    case "compact":
        run()
    case "multi":
        run()
        stop()
    default:
        return err
    }
    if err != nil {
        return fmt.Errorf(
            "keep both lines")
    }
}
"#;
    let found = folds("go", src);
    let compact: Vec<_> = found.iter().copied().filter(|r| r.2 == FoldKind::Compact).collect();
    assert_eq!(compact, [(3, 5, FoldKind::Compact), (10, 11, FoldKind::Compact), (15, 16, FoldKind::Compact)]);
    assert!(found.contains(&(6, 8, FoldKind::Region)));
    assert!(found.contains(&(18, 21, FoldKind::Region)));
}

#[test]
fn go_compact_if_folds_are_limited_to_conventional_error_guards() {
    for (guard, kind) in [
        ("err != nil", FoldKind::Compact),
        ("nil != err", FoldKind::Compact),
        ("parseErr := parse(); parseErr != nil", FoldKind::Compact),
        ("cfg != nil", FoldKind::Region),
        ("err == nil", FoldKind::Region),
        ("invalid", FoldKind::Region),
    ] {
        let source = format!(
            "package main\nfunc f() error {{\n    if {guard} {{\n        return err\n    }}\n    return nil\n}}\n"
        );
        assert!(folds("go", &source).contains(&(2, 4, kind)), "unexpected fold for {guard}");
    }
}

#[test]
fn folds_are_unique_per_start_line_and_sorted() {
    for (id, src) in [
        ("typescript", "foo(function () {\n  bar([\n    1,\n  ]);\n});\n"),
        ("java", "class A {\n  void f() {\n    if (x) {\n    } else {\n    }\n  }\n}\n"),
    ] {
        let f = folds(id, src);
        assert!(f.windows(2).all(|w| w[0].0 < w[1].0), "{id}: {f:?}");
        assert!(f.iter().all(|(s, e, _)| s < e));
    }
}

// ---- selection ranges ----

fn sel_texts(id: &str, src: &str, caret: &str) -> Vec<String> {
    let at = src.find(caret).expect("caret marker");
    let src = src.replacen(caret, "", 1);
    let offset = src[..at].encode_utf16().count() as u32;
    let lines: Vec<&str> = src.split('\n').collect();
    let to_byte = |p: Pos| {
        let line_start: usize = lines[..p.line as usize].iter().map(|l| l.len() + 1).sum();
        let line = lines[p.line as usize];
        line_start + crate::syntax::lines::utf16_to_byte(line, p.col as usize)
    };
    syntax()
        .selection_ranges(&lang(id), &src, offset)
        .into_iter()
        .map(|r| src[to_byte(r.start)..to_byte(r.end)].to_owned())
        .collect()
}

#[test]
fn selection_ranges_rust_grow_outwards() {
    let src = "fn main() {\n    let total = compute(a + b|, c);\n}\n";
    let ranges = sel_texts("rust", src, "|");
    assert_eq!(ranges[0], "b");
    assert_eq!(ranges[1], "a + b");
    assert_eq!(ranges[2], "a + b, c");
    assert_eq!(ranges[3], "(a + b, c)");
    assert_eq!(ranges[4], "compute(a + b, c)");
    assert!(ranges.contains(&"let total = compute(a + b, c);".to_owned()));
    assert!(ranges.contains(&"{\n    let total = compute(a + b, c);\n}".to_owned()));
    assert_eq!(ranges.last().unwrap(), &src.replacen('|', "", 1));
    // Strictly growing.
    assert!(ranges.windows(2).all(|w| w[0].len() < w[1].len()));
}

#[test]
fn selection_ranges_words_inside_comments_and_strings() {
    let ranges = sel_texts("javascript", "x = \"hello wo|rld\"\n", "|");
    assert_eq!(&ranges[..3], &["world".to_owned(), "hello world".to_owned(), "\"hello world\"".to_owned()]);
    let ranges = sel_texts("rust", "// some com|ment text\nfn a() {}\n", "|");
    assert_eq!(ranges[0], "comment");
    assert_eq!(ranges[1], "// some comment text");
}

#[test]
fn selection_ranges_utf16_and_fallback() {
    let ranges = sel_texts("rust", "fn f() { let s = \"😀\"; let ab|c = 1; }\n", "|");
    assert_eq!(ranges[0], "abc");
    let ranges = sel_texts("plaintext", "one two\n  three fo|ur  \nfive\n", "|");
    assert_eq!(ranges, vec!["four", "three four", "  three four  ", "one two\n  three four  \nfive\n"]);
}

#[test]
fn caret_after_identifier_selects_it() {
    let ranges = sel_texts("typescript", "foo(bar|);\n", "|");
    assert_eq!(ranges[0], "bar");
}

#[test]
fn large_input_is_not_parsed() {
    let big = "a".repeat(MAX_PARSE_BYTES + 1);
    assert!(syntax().outline(&lang("rust"), &big).is_empty());
}

// --- web references -------------------------------------------------------------

#[test]
fn literals_are_outermost_comments_and_strings() {
    let src = "// note \"q\"\nfn main() { let s = \"a // b\"; /* c */ let c = 'x'; }\n";
    let found: Vec<(&str, LiteralKind)> =
        syntax().literals(&lang("rust"), src).unwrap().iter().map(|l| (&src[l.start..l.end], l.kind)).collect();
    assert_eq!(
        found,
        vec![
            ("// note \"q\"", LiteralKind::Comment),
            ("\"a // b\"", LiteralKind::String),
            ("/* c */", LiteralKind::Comment),
            ("'x'", LiteralKind::String),
        ]
    );
    assert!(syntax().literals(&lang("plaintext"), "// x").is_none());
}

/// `name: visibility` for every outline item, depth-first.
fn visibilities(id: &str, src: &str) -> Vec<(String, Option<Visibility>)> {
    fn go(items: &[OutlineItem], out: &mut Vec<(String, Option<Visibility>)>) {
        for i in items {
            out.push((i.name.clone(), i.visibility));
            go(&i.children, out);
        }
    }
    let mut out = Vec::new();
    go(&syntax().outline(&lang(id), src), &mut out);
    out
}

fn vis_of(list: &[(String, Option<Visibility>)], name: &str) -> Option<Visibility> {
    list.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name} in {list:?}")).1
}

#[test]
fn outline_visibility_rust() {
    let src = "pub struct S { a: i32, pub b: i32, pub(crate) c: i32 }\n\
               trait T { fn req(&self); }\n\
               impl T for S { fn req(&self) {} }\n\
               impl S { pub fn new() {} fn helper() {} }\n\
               fn main() {}\n";
    let v = visibilities("rust", src);
    assert_eq!(vis_of(&v, "S"), Some(Visibility::Public));
    assert_eq!(vis_of(&v, "a"), Some(Visibility::Private));
    assert_eq!(vis_of(&v, "b"), Some(Visibility::Public));
    assert_eq!(vis_of(&v, "c"), Some(Visibility::Package));
    assert_eq!(vis_of(&v, "new"), Some(Visibility::Public));
    assert_eq!(vis_of(&v, "helper"), Some(Visibility::Private));
    assert_eq!(vis_of(&v, "main"), Some(Visibility::Private));
    assert_eq!(vis_of(&v, "impl T for S"), None);
    // Trait members and trait impl members follow the trait.
    assert!(v.iter().filter(|(n, _)| n == "req").all(|(_, vis)| vis.is_none()));
}

#[test]
fn outline_visibility_java_ts() {
    let java = "public class A {\n  private int x;\n  protected void p() {}\n  void pkg() {}\n  public A() {}\n}\ninterface I { void m(); }\n";
    let v = visibilities("java", java);
    assert_eq!(vis_of(&v, "x"), Some(Visibility::Private));
    assert_eq!(vis_of(&v, "p"), Some(Visibility::Protected));
    assert_eq!(vis_of(&v, "pkg"), Some(Visibility::Package));
    assert_eq!(vis_of(&v, "A"), Some(Visibility::Public));
    assert_eq!(vis_of(&v, "m"), None);

    let ts = "class C {\n  private a = 1;\n  protected b(): void {}\n  c(): void {}\n  #d = 2;\n}\n";
    let v = visibilities("typescript", ts);
    assert_eq!(vis_of(&v, "a"), Some(Visibility::Private));
    assert_eq!(vis_of(&v, "b"), Some(Visibility::Protected));
    assert_eq!(vis_of(&v, "c"), None);
    assert_eq!(vis_of(&v, "#d"), Some(Visibility::Private));
}

#[test]
fn merge_visibility_matches_by_name_and_position() {
    fn clear(items: &mut [OutlineItem]) {
        for i in items {
            i.visibility = None;
            clear(&mut i.children);
        }
    }
    let src = "struct S { a: i32 }\nfn f() {}\n";
    let ts = syntax().outline(&lang("rust"), src);
    let mut lsp = ts.clone();
    clear(&mut lsp);
    lsp[1].name = "renamed".into();
    crate::merge_visibility(&mut lsp, &ts);
    assert_eq!(lsp[0].visibility, Some(Visibility::Private));
    assert_eq!(lsp[0].children[0].visibility, Some(Visibility::Private));
    assert_eq!(lsp[1].visibility, None);
}

#[test]
fn merge_kinds_names_types_a_server_reported_as_values_or_type_parameters() {
    fn kinds(items: &[OutlineItem], out: &mut Vec<(String, SymbolKind)>) {
        for i in items {
            out.push((i.name.clone(), i.kind));
            kinds(&i.children, out);
        }
    }
    /// The syntax outline with each kind replaced as a server reports it.
    fn as_server(ts: &[OutlineItem], server: &[(&str, SymbolKind)]) -> Vec<OutlineItem> {
        fn set(items: &mut [OutlineItem], server: &[(&str, SymbolKind)], at: &mut usize) {
            for i in items {
                i.kind = server[*at].1;
                assert_eq!(i.name, server[*at].0);
                *at += 1;
                set(&mut i.children, server, at);
            }
        }
        let mut lsp = ts.to_vec();
        set(&mut lsp, server, &mut 0);
        lsp
    }
    fn merged(language: &str, src: &str, server: &[(&str, SymbolKind)]) -> Vec<(String, SymbolKind)> {
        let ts = syntax().outline(&lang(language), src);
        let mut lsp = as_server(&ts, server);
        crate::merge_kinds(&mut lsp, &ts);
        let mut out = Vec::new();
        kinds(&lsp, &mut out);
        out
    }
    use SymbolKind as K;
    let owned = |v: &[(&str, SymbolKind)]| v.iter().map(|(n, k)| (n.to_string(), *k)).collect::<Vec<_>>();

    // typescript-language-server: a type alias is a Variable; `const` is one too.
    let ts = "type Cents = number;\ninterface Shape {}\nconst rate = 1;\n";
    assert_eq!(
        merged("typescript", ts, &[("Cents", K::Variable), ("Shape", K::Interface), ("rate", K::Variable)]),
        owned(&[("Cents", K::TypeAlias), ("Shape", K::Interface), ("rate", K::Variable)]),
    );

    // rust-analyzer: type aliases and associated types are TypeParameters, a trait an Interface.
    let rs = "pub type Meters = u32;\ntrait Measure { type Unit; }\nstruct Rope;\nimpl Measure for Rope { type Unit = Meters; }\n";
    assert_eq!(
        merged(
            "rust",
            rs,
            &[
                ("Meters", K::TypeParameter),
                ("Measure", K::Interface),
                ("Unit", K::TypeParameter),
                ("Rope", K::Struct),
                ("impl Measure for Rope", K::Variable),
                ("Unit", K::TypeParameter),
            ],
        ),
        owned(&[
            ("Meters", K::TypeAlias),
            ("Measure", K::Interface),
            ("Unit", K::TypeAlias),
            ("Rope", K::Struct),
            ("impl Measure for Rope", K::Variable),
            ("Unit", K::TypeAlias),
        ]),
    );

    // A type kind the server chose stays: gopls's Struct.
    let go = "package p\n\ntype Point struct{}\n";
    assert_eq!(
        merged("go", go, &[("p", K::Package), ("Point", K::Struct)]),
        owned(&[("p", K::Package), ("Point", K::Struct)])
    );
}

// ---------------------------------------------------------------------------
// Script regions of Vue SFCs and HTML documents

// ---------------------------------------------------------------------------
// Outline with nested <script> declarations (Vue SFC / HTML)

#[test]
fn html_outline_nests_script_declarations() {
    let src = "<html><body>\n<script>\nfunction boot() {}\nconst app = 1;\n</script>\n\
               <script type=\"application/json\">{\"a\": 1}</script>\n</body></html>";
    check_outline(
        "html",
        src,
        "
        Field html
          Field body
            Field script
              Function boot
              Constant app
            Field script
        ",
    );
}

#[test]
fn vue_outline_nests_script_declarations_without_a_grammar() {
    let src = "<template>\n  <div class=\"app\"/>\n</template>\n\
               <script setup lang=\"ts\">\ninterface Props { size: number }\nfunction scale(n: number) {}\n</script>\n\
               <style scoped>\n.app { color: red }\n</style>";
    check_outline(
        "vue",
        src,
        "
        Field template
        Field script
          Interface Props
            Property size
          Function scale
        Field style
        ",
    );
}

#[test]
fn script_outline_positions_are_document_coordinates() {
    use super::lines::LineIndex;
    let src = "<template><!-- 😀 --></template>\r\n<script lang=\"ts\">\r\nconst answer = 42;\r\n</script>";
    let outline = syntax().outline(&lang("vue"), src);
    let decl = &outline.iter().find(|i| i.name == "script").unwrap().children[0];
    // Cross-check against the document's own byte -> UTF-16 conversion.
    let idx = LineIndex::new(src);
    let at = src.find("answer").unwrap();
    assert_eq!(decl.selection_range, idx.range(at, at + "answer".len()));
    // `@def.constant` captures the declarator (`answer = 42`), not the `const` keyword.
    assert_eq!(decl.range, idx.range(at, src.find("42;").unwrap() + 2));
}

#[test]
fn cached_outline_matches_syntax_outline_for_web_documents() {
    use ide_core::DocId;
    use std::sync::Arc;
    let cache = SyntaxCache::new(Arc::new(Syntax::new()));
    let id = DocId::next();
    let src = "<template><div/></template>\n<script lang=\"ts\">\nconst app = 1;\n</script>\n";
    cache.open(id, &lang("vue"), 0);
    assert_eq!(cache.outline(id, &lang("vue"), 0, src).as_ref(), &syntax().outline(&lang("vue"), src));
    cache.open(id, &lang("html"), 0);
    assert_eq!(cache.outline(id, &lang("html"), 0, src).as_ref(), &syntax().outline(&lang("html"), src));
}

#[test]
fn script_outlines_compose_positions_across_multiple_blocks() {
    use super::lines::LineIndex;

    let src = "<template>中文😀</template><script lang=ts>/* 中文😀 */ function first() { return 1; }</script>\r\n<script setup lang=ts>/* 中文😀 */ const second = 2;\r\nfunction third() {}\r\n</script>";
    let lines = LineIndex::new(src);
    for id in ["html", "vue", "svelte", "jsp"] {
        let items = syntax().outline(&lang(id), src);
        let scripts: Vec<_> = items.iter().filter(|item| item.name == "script").collect();
        assert_eq!(scripts.len(), 2, "{id}");
        assert_eq!(scripts[0].children.len(), 1);
        assert_eq!(scripts[1].children.len(), 2);
        for (item, name) in scripts.iter().flat_map(|s| &s.children).zip(["first", "second", "third"]) {
            let byte = src.find(name).unwrap();
            assert_eq!(item.name, name);
            assert_eq!(item.selection_range, lines.range(byte, byte + name.len()), "{id}: {name}");
        }
    }
}

#[test]
fn script_outline_attaches_to_case_insensitive_html_tags() {
    check_outline("html", "<SCRIPT>function boot() {}</SCRIPT>", "Field SCRIPT\n  Function boot");
}

fn rust_impl_traits(src: &str) -> Vec<(String, Option<Range>)> {
    syntax().outline(&lang("rust"), src).into_iter().map(|i| (i.name, i.implements)).collect()
}

#[test]
fn outline_rust_impl_names_the_trait_in_the_header() {
    let at = |l, a, b| Some(Range::new(Pos::new(l, a), Pos::new(l, b)));
    assert_eq!(rust_impl_traits("impl<T> fmt::Display for Foo<T> {}\n")[0].1, at(0, 13, 20));
    assert_eq!(rust_impl_traits("impl<T: Clone> Shape<T> for\n    Holder<T>\nwhere T: Copy\n{}\n")[0].1, at(0, 15, 20));
    assert_eq!(rust_impl_traits("impl Trait<{ N }> for Arr {}\n")[0].1, at(0, 5, 10));
    assert_eq!(rust_impl_traits("impl Foo {}\n")[0].1, None);
}

#[test]
fn outline_rust_impl_names_the_self_type_in_the_header() {
    let text_of = |src: &str| {
        let item = syntax().outline(&lang("rust"), src).remove(0);
        let at = |r: Option<Range>| {
            r.map(|r| {
                src.lines().nth(r.start.line as usize).unwrap()[r.start.col as usize..r.end.col as usize].to_owned()
            })
        };
        (at(item.implements), at(item.self_type))
    };
    let some = |a: &str, b: &str| (Some(a.to_owned()), Some(b.to_owned()));
    assert_eq!(text_of("impl Trait<{ 2 > 1 }> for Holder {}\n"), some("Trait", "Holder"));
    let bounds = (0..12).map(|i| format!("    T: B{i},\n")).collect::<String>();
    assert_eq!(text_of(&format!("impl<T> Shape<T> for Holder<T>\nwhere\n{bounds}{{}}\n")), some("Shape", "Holder"));
    assert_eq!(text_of("impl<'a> Tr for &'a mut Foo<u8> {}\n"), some("Tr", "Foo"));
    assert_eq!(text_of("impl a::Foo<u8> {}\n"), (None, Some("Foo".to_owned())));
}

#[test]
fn merge_impl_traits_marks_server_impls_by_their_self_type() {
    let src = "trait Shape {}\nimpl<T> Shape for\n    Holder<T> {\n    fn area(&self) {}\n}\n";
    let ts = syntax().outline(&lang("rust"), src);
    let ts_impl = ts.iter().find(|i| i.implements.is_some()).unwrap();
    let mut server = ts_impl.clone();
    server.name = "impl Shape for Holder<T>".into();
    server.kind = SymbolKind::Variable;
    server.implements = None;
    server.self_type = None;
    server.selection_range = Range::new(Pos::new(2, 4), Pos::new(2, 13));
    let mut lsp = vec![server];
    crate::merge_impl_traits(&mut lsp, &ts);
    assert_eq!(lsp[0].implements, ts_impl.implements);
    assert_eq!(lsp[0].implements.unwrap().start, Pos::new(1, 8));
    assert_eq!(lsp[0].self_type, ts_impl.self_type);
    assert_eq!(lsp[0].self_type.unwrap().start, Pos::new(2, 4));
}

// ---- F# ----

#[test]
fn cfml_survives_unclosed_and_mismatched_tags() {
    for src in [
        "<cfcomponent>\n<cffunction name=\"a\">\n<cfif x>\n",
        "<cffunction name=\"a\"></cfif></cffunction>\n",
        "<cfscript>\nfunction broken( {\n",
        "component {\nfunction f() {\n",
        "<cfquery name=\"q\">SELECT",
    ] {
        let _ = syntax().outline(&lang("cfml"), src);
        let _ = syntax().folding(&lang("cfml"), src);
        let _ = syntax().tags(&lang("cfml"), src);
    }
}
