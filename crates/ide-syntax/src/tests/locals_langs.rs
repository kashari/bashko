//! `locals` per language: shadowing, nested functions, lambdas, member
//! positions and broken code (a missing `;`).

use super::*;

#[test]
fn java() {
    let src = r#"class A {
  int x;
  int f(int a) {
    int x = 1;
    { int y = x + a; }
    Runnable r = () -> foo(x);
    Function<Integer, Integer> g = (b) -> b + this.x + a;
    String s = "x" + obj.x + obj.x() + x;
    for (int i = 0; i < x; i++) { int a2 = i; }
    try { run(); } catch (Exception e) { log(e, x); }
    return x;
  }
  void h() { x(); y = x; }
}
"#;
    // `x` #2 is the local; #1 the field; #5 `this.x`, #6 `"x"`, #7/#8 members.
    assert_local("java", src, "x", 2, 2, &[3, 4, 9, 10, 11, 12]);
    assert_local("java", src, "x", 12, 2, &[3, 4, 9, 10, 11, 12]);
    assert_eq!(assert_not_local("java", src, "x", 5), NotLocalReason::Member);
    assert_eq!(assert_not_local("java", src, "x", 7), NotLocalReason::Member);
    assert_eq!(assert_not_local("java", src, "x", 8), NotLocalReason::Member);
    assert_eq!(assert_not_local("java", src, "x", 13), NotLocalReason::Member, "method name");
    assert_eq!(assert_not_local("java", src, "x", 1), NotLocalReason::Member, "field");
    assert_eq!(assert_not_local("java", src, "x", 14), NotLocalReason::Unresolved, "field read outside `f`");
    assert_local("java", src, "a", 2, 1, &[2, 3]);
    assert_local("java", src, "b", 2, 1, &[2]);
    assert_local("java", src, "i", 2, 1, &[2, 3, 4]);
    assert_local("java", src, "e", 1, 1, &[2]);
    assert!(matches!(locals_at("java", src, "f", 1), Locals::NotLocal { .. }));
    assert!(matches!(locals_at("java", "class A { }", "class", 1), Locals::NoIdentifier));

    // An anonymous class's field shadows the local inside the class only.
    let anon = "class A {\n  void f() {\n    int n = 1;\n    Object o = new Object() {\n      int n = 2;\n      int g() { return n; }\n    };\n    use(n);\n  }\n}\n";
    assert_local("java", anon, "n", 1, 1, &[4]);
    assert_eq!(assert_not_local("java", anon, "n", 3), NotLocalReason::Member);

    // A missing `;` must not break resolution of the surrounding locals.
    let broken = "class A {\n  void f() {\n    int x = 1\n    int y = x + 2;\n    use(x, y);\n  }\n}\n";
    assert_local("java", broken, "x", 3, 1, &[2, 3]);
    assert_local("java", broken, "y", 2, 1, &[2]);
}

#[test]
fn javascript_and_typescript() {
    let src = r#"function f(a, {b, c: d}, ...rest) {
  let x = 1;
  { const x = 2; use(x); }
  const g = (y) => y + x;
  const h = z => z;
  const s = `x ${x}` + obj.x + {x}.x;
  class K { m(p) { return p + x + this.x; } }
  function inner() { return x + a + b + d + rest; }
  let w = x
  return x;
}
"#;
    for lang in ["javascript", "typescript", "typescriptreact"] {
        assert_local(lang, src, "x", 1, 1, &[4, 6, 8, 10, 12, 13, 14]);
        assert_local(lang, src, "x", 3, 2, &[3]);
        assert_eq!(assert_not_local(lang, src, "x", 7), NotLocalReason::Member);
        assert_eq!(assert_not_local(lang, src, "x", 9), NotLocalReason::Member);
        assert_eq!(assert_not_local(lang, src, "x", 11), NotLocalReason::Member);
        assert_local(lang, src, "a", 2, 1, &[2]);
        assert_local(lang, src, "b", 1, 1, &[2]);
        assert_local(lang, src, "d", 2, 1, &[2]);
        assert_local(lang, src, "rest", 1, 1, &[2]);
        assert_local(lang, src, "y", 1, 1, &[2]);
        assert_local(lang, src, "z", 2, 1, &[2]);
        assert_local(lang, src, "p", 1, 1, &[2]);
        assert_local(lang, src, "inner", 1, 1, &[]);
        assert_eq!(assert_not_local(lang, src, "f", 1), NotLocalReason::TopLevel);
    }
    // Class members never shadow locals in JS: they are only reachable through `this`.
    let cls = "function f() {\n  let m = 1;\n  class K { m = 2; m2() { return m; } }\n  return m;\n}\n";
    assert_local("javascript", cls, "m", 1, 1, &[3, 4]);
    let ts = "function t<T>(a: T, b?: number): T {\n  const x: number = b ?? 1;\n  return a ?? x;\n}\n";
    assert_local("typescript", ts, "a", 1, 1, &[2]);
    assert_local("typescript", ts, "b", 2, 1, &[2]);
    assert_local("typescript", ts, "x", 2, 1, &[2]);
}

#[test]
fn rust() {
    let src = r#"fn f(a: u32, (p, q): (u32, u32)) -> u32 {
    let x = 1;
    let x = x + a;
    { let y = x; }
    let g = |b: u32| b + x;
    let s = S { x, y: x };
    let t = obj.x + obj.x();
    match a { Some(v) => v + x, _ => 0 }
    println!("{}", x);
    let z = x
    x + p + q
}
"#;
    // The second `let x` shadows the first from the next statement on.
    assert_local("rust", src, "x", 1, 1, &[3]);
    assert_local("rust", src, "x", 3, 1, &[3]);
    assert_local("rust", src, "x", 2, 2, &[4, 5, 6, 7, 10, 11, 12, 13]);
    assert_local("rust", src, "x", 13, 2, &[4, 5, 6, 7, 10, 11, 12, 13]);
    assert_eq!(assert_not_local("rust", src, "x", 8), NotLocalReason::Member);
    assert_eq!(assert_not_local("rust", src, "x", 9), NotLocalReason::Member);
    assert_local("rust", src, "v", 1, 1, &[2]);
    assert_local("rust", src, "b", 2, 1, &[2]);
    assert_local("rust", src, "p", 2, 1, &[2]);
    assert_local("rust", src, "a", 1, 1, &[2, 3]);
    match locals_at("rust", src, "x", 2) {
        Locals::Local { symbol } => {
            assert!(symbol.certain);
            assert_eq!(symbol.kind, LocalKind::Var);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn go() {
    let src = r#"package main
func f(a int) int {
	x := 1
	if y := x + a; y > 0 { x := 2; use(x) }
	g := func(b int) int { return b + x }
	s := obj.x + P{x: x}.x
	for i, v := range xs { use(i, v) }
	var z int = x
	return x
}
"#;
    assert_local("go", src, "x", 1, 1, &[2, 5, 8, 10, 11]);
    assert_local("go", src, "x", 4, 3, &[4]);
    assert_eq!(assert_not_local("go", src, "x", 6), NotLocalReason::Member);
    assert_eq!(assert_not_local("go", src, "x", 7), NotLocalReason::Member, "composite literal key");
    assert_local("go", src, "y", 1, 1, &[2]);
    assert_local("go", src, "b", 2, 1, &[2]);
    assert_local("go", src, "v", 1, 1, &[2]);
    assert_eq!(assert_not_local("go", src, "f", 1), NotLocalReason::TopLevel);
}

#[test]
fn bash() {
    let src = "f() {\n  local x=1\n  y=\"$x and ${x}\"\n  echo $x $y\n  for i in 1 2; do echo $i; done\n}\n";
    assert_local("shellscript", src, "x", 1, 1, &[2, 3, 4]);
    // Loop variables and plain assignments are global in Bash.
    assert_eq!(assert_not_local("shellscript", src, "i", 2), NotLocalReason::Unresolved);
    assert_eq!(assert_not_local("shellscript", src, "y", 2), NotLocalReason::Unresolved);
}
