use super::*;

#[test]
fn names_are_read_from_declarations_per_language() {
    let cases: &[(Lang, &str, Option<&str>)] = &[
        (Lang::Rust, "pub fn sections(text: &str) -> Vec<Section> {", Some("sections")),
        (Lang::Rust, "pub(crate) async unsafe fn run<T>(x: T)", Some("run")),
        (Lang::Rust, "const fn limit() -> usize {", Some("limit")),
        (Lang::Rust, "pub struct Grants {", Some("Grants")),
        (Lang::Rust, "pub const MAX_TEXT: usize = 4;", Some("MAX_TEXT")),
        (Lang::Rust, "static mut COUNTER: u32 = 0;", Some("COUNTER")),
        (Lang::Rust, "macro_rules! str_enum {", Some("str_enum")),
        (Lang::Rust, "impl Engine {", None),
        (Lang::Rust, "impl<T> Trait for Engine {", None),
        (Lang::Rust, "const _: () = ();", None),
        (Lang::Rust, "fn ab()", None),
        (Lang::Python, "class SchedulerJob(BaseJob):", Some("SchedulerJob")),
        (Lang::Python, "def max_tis_per_loop(self):", Some("max_tis_per_loop")),
        (Lang::Python, "async def fetch(url):", Some("fetch")),
        (Lang::Python, "log = logging.getLogger(__name__)", None),
        (Lang::Go, "func (r *Runner) Start(ctx context.Context) error {", Some("Start")),
        (Lang::Go, "func NewRunner() *Runner {", Some("NewRunner")),
        (Lang::Go, "type Runner struct {", Some("Runner")),
        (Lang::Go, "var (", None),
        (Lang::Go, "const (", None),
        (Lang::Js, "export default async function loadPage(x) {", Some("loadPage")),
        (Lang::Js, "export function* walk(node) {", Some("walk")),
        (Lang::Js, "function *gen() {", Some("gen")),
        (Lang::Js, "export class Store {", Some("Store")),
        (Lang::Js, "export interface Props {", Some("Props")),
        (Lang::Js, "export type Route = string;", Some("Route")),
        (Lang::Js, "export default function (x) {", None),
        (Lang::Js, "export const handler = () => {};", Some("handler")),
        (Lang::Js, "let { a, b } = obj;", None),
        (Lang::Js, "export default class extends Base {", None),
        (Lang::Js, "module.exports = x;", None),
        (Lang::Python, "def été():", None),
    ];
    for (lang, line, want) in cases {
        assert_eq!(declared_name(*lang, line).as_deref(), *want, "{lang:?} {line}");
    }
    assert_eq!(
        declared_in(Lang::Python, "import os\nclass A_b:\n    def inner(self):\n        pass\ndef A_b():\n"),
        ["A_b"],
        "once, top level only"
    );
}

#[test]
fn run_inputs_are_plain_identifiers() {
    assert!(valid_name("SchedulerJob") && valid_name("max_tis_per_loop") && valid_name("_private"));
    assert!(!valid_name("ab") && !valid_name("a b c") && !valid_name("x\"y") && !valid_name("1abc") && !valid_name(&"a".repeat(101)));
    assert!(valid_prefix("S") && valid_prefix("max_") && !valid_prefix("") && !valid_prefix("a-b") && !valid_prefix(&"a".repeat(101)));
}

#[test]
fn a_mention_is_a_whole_identifier_and_in_markdown_only_in_code() {
    let code = "x = SchedulerJob(dag)\ny = SchedulerJobRunner()";
    assert_eq!(mention(code, "SchedulerJob", false).as_deref(), Some("x = SchedulerJob(dag)"));
    assert_eq!(mention("y = SchedulerJobRunner()", "SchedulerJob", false), None, "not part of a longer name");
    let md = "The SchedulerJob loop.\nUse `SchedulerJob` here.";
    assert_eq!(mention(md, "SchedulerJob", true).as_deref(), Some("Use SchedulerJob here."));
    assert_eq!(mention("Prose SchedulerJob only.", "SchedulerJob", true), None);
    assert_eq!(mention("~~~\nrun SchedulerJob\n~~~", "SchedulerJob", true).as_deref(), Some("run SchedulerJob"));
    assert_eq!(mention("```\n```\nprose SchedulerJob", "SchedulerJob", true), None, "the fence closed");
    let long = format!("{}SchedulerJob{}", "a ".repeat(100), " b".repeat(100));
    let s = mention(&long, "SchedulerJob", false).expect("found");
    assert!(s.starts_with("… ") && s.ends_with(" …") && s.contains("SchedulerJob") && s.chars().count() < 140, "{s}");
}

/// #40 Z2-F04: a one-line file of many hits costs a pass over the line, not one per hit.
#[test]
fn a_long_line_with_many_hits_is_scanned_in_linear_time() {
    let line = "<a ".repeat(87_381);
    let started = std::time::Instant::now();
    assert_eq!(mention(&line, "a", true), None, "no code span on the line");
    let spanned = format!("{line}`a` tail");
    assert!(mention(&spanned, "a", true).is_some_and(|s| s.contains('a')), "a hit in a code span at the end is still found");
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "took {:?}", started.elapsed());
    // Span semantics on one line: odd backticks before, one after.
    assert_eq!(mention("x `Foo` y Foo `z`", "Foo", true).as_deref(), Some("x Foo y Foo z"));
    assert_eq!(mention("a Foo `b", "Foo", true), None, "an unclosed span is not a span before it");
    assert_eq!(mention("`a Foo", "Foo", true), None, "no closing backtick after");
}
