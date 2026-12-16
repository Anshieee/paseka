//! The subset of ADR-0118 section 4.1 through `paseka_toml_subset::parse`, and every TOML form,
//! floats included, through `parse_lenient` (ADR-0136).

use paseka_toml_subset::{Document, Entry, Table, Value, parse, parse_lenient};

fn entry(key: &str, value: Value, line: usize) -> Entry {
    Entry {
        key: key.into(),
        value,
        line,
    }
}

fn strs(items: &[&str]) -> Value {
    Value::Strs(items.iter().map(|s| (*s).to_owned()).collect())
}

/// The bits of a float value, which compare exactly.
fn bits(value: &Value) -> Option<u64> {
    match value {
        Value::Float(n) => Some(n.to_bits()),
        _ => None,
    }
}

/// Each text is refused on its line with a reason holding its words.
fn assert_refused(cases: &[(&str, usize, &str)]) {
    for &(text, line, reason) in cases {
        let e = parse(text).expect_err(text);
        assert_eq!(
            (e.line, e.reason.contains(reason)),
            (line, true),
            "{text:?}: {e:?}"
        );
    }
}

#[test]
fn decodes_each_value_form_under_both_headers() {
    let text = "# a comment\r\n\
                top = \"a\\tb\\nc\\\"d\\\\e\"  # after\r\n\
                \n\
                [backup]\n\
                zero = 0\n\
                big = 9223372036854775807\n\
                on = true\n\
                off = false # after\n\
                \n\
                [[state]]\n\
                names = [\"x\", \"y\"]\n\
                ports = [1, 22]\n\
                none = []\n\
                [[ state ]]\n";
    let doc = parse(text).expect("parses");
    assert_eq!(
        doc,
        Document {
            root: vec![entry("top", Value::Str("a\tb\nc\"d\\e".into()), 2)],
            tables: vec![
                Table {
                    name: "backup".into(),
                    array: false,
                    line: 4,
                    entries: vec![
                        entry("zero", Value::Int(0), 5),
                        entry("big", Value::Int(9_223_372_036_854_775_807), 6),
                        entry("on", Value::Bool(true), 7),
                        entry("off", Value::Bool(false), 8),
                    ],
                },
                Table {
                    name: "state".into(),
                    array: true,
                    line: 10,
                    entries: vec![
                        entry("names", strs(&["x", "y"]), 11),
                        entry("ports", Value::Ints(vec![1, 22]), 12),
                        entry("none", strs(&[]), 13),
                    ],
                },
                Table {
                    name: "state".into(),
                    array: true,
                    line: 14,
                    entries: vec![],
                },
            ],
        }
    );
}

#[test]
fn arrays_span_lines_with_comments_and_a_trailing_comma() {
    let text = "[[state]]\n\
                exclude = [\n\
                \x20 \"*.lock\",\n\
                \x20 # Rebuilt from the notes.\n\
                \x20 \"index\",  # inline\n\
                \x20 \"**/__pycache__\",\n\
                ]\n\
                ids = [ # first\n\
                \x20 1,\n\
                \n\
                \x20 2 , ]\n\
                after = \"x\"\n";
    let doc = parse(text).expect("parses");
    let entries = &doc.tables[0].entries;
    assert_eq!(
        entries,
        &[
            entry("exclude", strs(&["*.lock", "index", "**/__pycache__"]), 2),
            entry("ids", Value::Ints(vec![1, 2]), 8),
            entry("after", Value::Str("x".into()), 12),
        ]
    );
}

#[test]
fn each_refused_form_gives_its_line() {
    let cases: &[(&str, usize, &str)] = &[
        ("a = 1\nb = 'x'\n", 2, "literal strings"),
        ("a = 1\nb = \"\"\"x\"\"\"\n", 2, "multi-line strings"),
        ("a = 1\nb = '''x'''\n", 2, "multi-line strings"),
        ("a = 1\nb = { c = 1 }\n", 2, "inline tables"),
        ("a = 1\nb = [{ c = 1 }]\n", 2, "inline tables"),
        ("a = 1\nb.c = 1\n", 2, "dotted keys"),
        ("a = 1\n[b . c]\n", 2, "dotted keys"),
        ("a = 1\nb = 1.5\n", 2, "floats"),
        ("a = 1\nb = 1e3\n", 2, "floats"),
        ("a = 1\nb = -inf\n", 2, "floats"),
        ("a = 1\nb = [1, 2.5]\n", 2, "floats"),
        ("a = 1\nb = 1979-05-27\n", 2, "dates"),
        ("a = 1\nb = 1979-05-27T07:32:00Z\n", 2, "dates"),
        ("a = 1\nb = 1979-05-27 07:32:00\n", 2, "dates"),
        ("a = 1\nb = 07:32:00\n", 2, "dates"),
        ("a = 1\nb = [[1], [2]]\n", 2, "nested arrays"),
        ("a = 1\nb = [\n  1,\n  [2],\n]\n", 4, "nested arrays"),
        ("a = 1\n[t]\nb = 1\nc = 2\nb = 3\n", 5, "duplicate key b"),
        ("a = 1\na = 2\n", 2, "duplicate key a"),
        ("[t]\nb = 1\n[u]\n[t]\n", 4, "table [t] given twice"),
        ("[[t]]\n[t]\n", 2, "both a table and an array of tables"),
        ("[t]\n[[t]]\n", 2, "both a table and an array of tables"),
        ("t = 1\n[t]\n", 2, "both a key and a table"),
    ];
    assert_refused(cases);
}

#[test]
fn malformed_text_gives_its_line() {
    let cases: &[(&str, usize, &str)] = &[
        ("a = 1\n\"b\" = 1\n", 2, "quoted keys"),
        ("a = 1\nb\n", 2, "expected key = value"),
        ("a = 1\nb =\n", 2, "expected a value"),
        ("a = 1\nb = \"x\" y\n", 2, "unexpected text after the value"),
        ("a = 1\n[t] x\n", 2, "unexpected text after the header"),
        ("a = 1\n[t\n", 2, "expected ]"),
        ("a = 1\n[[t]\n", 2, "expected ]]"),
        ("a = 1\nb = \"x\\q\"\n", 2, "unsupported escape"),
        ("a = 1\nb = \"x\n", 2, "unterminated string"),
        ("a = 1\nb = \"x\u{1}\"\n", 2, "control character"),
        ("a = 1\nb = [\n  \"x\",\n", 2, "unterminated array"),
        ("a = 1\nb = [\"x\"\n\"y\"]\n", 3, "expected , or ]"),
        ("a = 1\nb = [\n  \"x\",\n  1,\n]\n", 4, "mixes"),
        ("a = 1\nb = [true]\n", 2, "only strings or only integers"),
        ("a = 1\nb = [1,,2]\n", 2, "expected a value"),
        ("a = 1\nb = -1\n", 2, "without a sign"),
        ("a = 1\nb = +1\n", 2, "without a sign"),
        ("a = 1\nb = 007\n", 2, "leading zero"),
        ("a = 1\nb = 1_000\n", 2, "underscore"),
        ("a = 1\nb = 0x1f\n", 2, "decimal digits"),
        ("a = 1\nb = 9223372036854775808\n", 2, "out of range"),
        ("a = 1\nb = yes\n", 2, "unsupported value"),
    ];
    assert_refused(cases);
}

#[test]
fn an_empty_text_is_an_empty_document() {
    assert_eq!(
        parse("\n# only a comment\n"),
        Ok(Document {
            root: vec![],
            tables: vec![]
        })
    );
}

#[test]
fn parse_lenient_reads_each_decimal_float_form() {
    let cases: &[(&str, f64)] = &[
        ("10.0", 10.0),
        ("0.2", 0.2),
        ("4.0", 4.0),
        ("0.0", 0.0),
        ("1e3", 1000.0),
        ("-1.5", -1.5),
        ("+2.0", 2.0),
        ("6.02E+2", 602.0),
        ("5e-1", 0.5),
        ("1_000.5", 1000.5),
    ];
    for &(token, want) in cases {
        let doc = parse_lenient(&format!("a = {token}  # x\n")).expect(token);
        assert_eq!(doc.root.len(), 1, "{token}");
        assert_eq!(bits(&doc.root[0].value), Some(want.to_bits()), "{token}");
    }
}

#[test]
fn parse_lenient_reads_a_gateway_config_with_spend_caps_and_prices() {
    let text = "socket = \"/run/q.sock\"\n\n[[logins]]\nname = \"a\"\nspend_cap = 10.0\n\n\
                [[prices]]\ninput = 4.0\ncache_read = 0.2\n\n[[routes]]\ndifficulty = 1\n";
    let doc = parse_lenient(text).expect("parses");
    assert_eq!(doc.tables.len(), 3);
    assert_eq!(doc.tables[0].entries[1].key, "spend_cap");
    assert_eq!(
        bits(&doc.tables[0].entries[1].value),
        Some(10.0_f64.to_bits())
    );
    assert_eq!(
        bits(&doc.tables[1].entries[1].value),
        Some(0.2_f64.to_bits())
    );
    assert_eq!(doc.tables[2].entries[0].value, Value::Int(1));
    let e = parse(text).expect_err("parse refuses floats");
    assert_eq!((e.line, e.reason.as_str()), (5, "floats are not supported"));
}

#[test]
fn parse_lenient_refuses_malformed_floats() {
    let cases: &[(&str, &str)] = &[
        ("1.", "malformed float"),
        ("1.0.0", "malformed float"),
        ("1__0.0", "malformed float"),
        ("1_.0", "malformed float"),
        ("01.5", "malformed float"),
        ("1e", "malformed float"),
        ("1.5e+", "malformed float"),
        (".5", "unsupported value"),
        ("1e999", "float out of range"),
    ];
    for &(token, reason) in cases {
        let text = format!("a = 1\nb = {token}\n");
        let e = parse_lenient(&text).expect_err(token);
        assert_eq!((e.line, e.reason.as_str()), (2, reason), "{token}");
    }
}

/// The forms of qb's gateway config (its `docs/config.md`): quoted and dotted table names,
/// arrays of tables under a table, an inline table, an octal mode, a chain of inline tables.
const QB_GATEWAY: &str = r#"# gateway
socket = "/run/q/gateway.sock"
socket_mode = 0o660
max_attempts = 3

[[logins]]
name = "login-a"
kind = "oauth_anthropic"
credentials = 'creds/login-a.json'
spend_cap = 10.0

[[routes]]
alias = "chat"
role = "paseka"
difficulty = 2
expected_minutes = 5
logins = ["login-a"]

[[routes]]
alias = "relay"
chain = [
  { vendor = "v1", model = "m-1" },  # first
  { vendor = "v2", model = "m-2", effort = "high" },
]

[[routes]]
alias = "steps"

[[routes.chain]]
vendor = "v3"

[prices."model-a"]
input = 4.0
cache_write = 5e0

[prices.'model.b']
input = 1.5

[usage]
file = "/var/q/usage.jsonl"
keep_days = 30

[fronts]
models = { "model-x-2026" = "chat", "gpt-x" = "chat" }
listen = "127.0.0.1:9000"
ping_interval_s = 15

[[fronts.clients]]
name = "client-a"
token_file = "/var/q/a.token"
routes = ["chat"]

[[fronts.clients]]
name = "client-b"
token_file = "/var/q/b.token"
routes = ["chat", "relay"]

[fronts.messages]
vendor = "v1"

[fronts.openai]
vendor = "v2"
max_tokens = 4096
"#;

#[test]
fn parse_lenient_reads_every_form_of_a_qb_gateway_config() {
    let doc = parse_lenient(QB_GATEWAY).expect("parses");
    assert_eq!(
        doc.root,
        vec![
            entry("socket", Value::Str("/run/q/gateway.sock".into()), 2),
            entry("max_attempts", Value::Int(3), 4),
        ]
    );
    let names: Vec<(&str, bool, usize)> = doc
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.array, t.line))
        .collect();
    assert_eq!(
        names,
        vec![
            ("logins", true, 6),
            ("routes", true, 12),
            ("routes", true, 19),
            ("routes", true, 26),
            ("routes.chain", true, 29),
            ("prices.model-a", false, 32),
            ("prices.\"model.b\"", false, 36),
            ("usage", false, 39),
            ("fronts", false, 43),
            ("fronts.clients", true, 48),
            ("fronts.clients", true, 53),
            ("fronts.messages", false, 58),
            ("fronts.openai", false, 61),
        ]
    );
    assert_eq!(
        doc.tables[0].entries[..3],
        [
            entry("name", Value::Str("login-a".into()), 7),
            entry("kind", Value::Str("oauth_anthropic".into()), 8),
            entry("credentials", Value::Str("creds/login-a.json".into()), 9),
        ]
    );
    assert_eq!(
        bits(&doc.tables[0].entries[3].value),
        Some(10.0_f64.to_bits())
    );
    assert_eq!(
        doc.tables[1].entries[4],
        entry("logins", strs(&["login-a"]), 17)
    );
    // The chain of inline tables is skipped; the route keeps its alias.
    assert_eq!(
        doc.tables[2].entries,
        vec![entry("alias", Value::Str("relay".into()), 20)]
    );
    assert_eq!(
        doc.tables[4].entries,
        vec![entry("vendor", Value::Str("v3".into()), 30)]
    );
    assert_eq!(
        bits(&doc.tables[5].entries[1].value),
        Some(5.0_f64.to_bits())
    );
    // The inline table `models` is skipped; the keys around it are read.
    let fronts: Vec<&str> = doc.tables[8]
        .entries
        .iter()
        .map(|e| e.key.as_str())
        .collect();
    assert_eq!(fronts, ["listen", "ping_interval_s"]);
    assert_eq!(
        doc.tables[10].entries[2],
        entry("routes", strs(&["chat", "relay"]), 56)
    );
    assert_eq!(
        doc.tables[12].entries[1],
        entry("max_tokens", Value::Int(4096), 63)
    );

    // The strict reader refuses the same text on its first form outside the subset.
    let e = parse(QB_GATEWAY).expect_err("octal");
    assert_eq!(e.line, 3);
}

#[test]
fn parse_lenient_reads_each_string_and_key_form() {
    let text = "\"quoted key\" = 'C:\\path'\n\
                a.b . \"c\" = \"t\\u00e9\\U0001F600\\b\\f\\r\\e\\\\\"\n\
                tab = \"x\ty\"\n\
                multi = \"\"\"\n  one\n  two \\\n    three\"\"\"\n\
                raw = '''\nno \\escape ''here'''''\n\
                quotes = \"\"\"a \"\"b\"\"\"\"\"\n\
                \n\
                [ 'x' . y ]\n\
                k = 1\n";
    let doc = parse_lenient(text).expect("parses");
    assert_eq!(
        doc.root,
        vec![
            entry("\"quoted key\"", Value::Str("C:\\path".into()), 1),
            entry(
                "a.b.c",
                Value::Str("t\u{e9}\u{1F600}\u{8}\u{c}\r\u{1b}\\".into()),
                2
            ),
            entry("tab", Value::Str("x\ty".into()), 3),
            entry("multi", Value::Str("  one\n  two three".into()), 4),
            entry("raw", Value::Str("no \\escape ''here''".into()), 8),
            entry("quotes", Value::Str("a \"\"b\"\"".into()), 10),
        ]
    );
    assert_eq!(
        doc.tables,
        vec![Table {
            name: "x.y".into(),
            array: false,
            line: 12,
            entries: vec![entry("k", Value::Int(1), 13)],
        }]
    );
}

#[test]
fn parse_lenient_skips_each_value_outside_value_to_its_end() {
    for skipped in [
        "{ a = 1, b.c = \"}\", d = { e = [1, 2] } }",
        "{\n  a = 1,  # x\n  b = 2,\n}",
        "{}",
        "[[1, 2], [\"a\"]]",
        "[1, \"a\"]",
        "[1.5, 2.5]",
        "[true]",
        "[{ a = 1 }, { b = '}' }]",
        "-1",
        "+7",
        "1_000",
        "0x1F",
        "0o660",
        "0b101",
        "inf",
        "-nan",
        "1979-05-27",
        "1979-05-27T07:32:00Z",
        "1979-05-27 07:32:00.5-07:00",
        "07:32:00",
    ] {
        let text = format!("a = {skipped}  # after\nb = \"kept\"\n[t]\nc = 1\n");
        let doc = parse_lenient(&text).unwrap_or_else(|e| panic!("{skipped:?}: {e:?}"));
        let kept = 1 + skipped.matches('\n').count();
        assert_eq!(
            doc.root,
            vec![entry("b", Value::Str("kept".into()), kept + 1)],
            "{skipped:?}"
        );
        assert_eq!(
            doc.tables[0].entries,
            vec![entry("c", Value::Int(1), kept + 3)],
            "{skipped:?}"
        );
    }
}

#[test]
fn parse_lenient_still_refuses_text_that_is_no_toml() {
    let cases: &[(&str, usize, &str)] = &[
        (
            "[[logins]]\nname = \"a\"\ncredentials = \"x.json\n",
            3,
            "unterminated string",
        ),
        ("a = 1\nb = 'x\n", 2, "unterminated string"),
        (
            "a = 1\nb = \"\"\"x\n\n",
            2,
            "unterminated multi-line string",
        ),
        ("a = 1\nb = { c = 1\n", 2, "unterminated inline table"),
        (
            "a = 1\nb = { c = 1 d = 2 }\n",
            2,
            "expected , or } in an inline table",
        ),
        ("a = 1\nb = [\n  [1],\n", 2, "unterminated array"),
        ("a = 1\nb = \"\\q\"\n", 2, "unsupported escape"),
        ("a = 1\nb = \"\\u12\"\n", 2, "malformed unicode escape"),
        ("a = 1\nb = \"\\uD800\"\n", 2, "malformed unicode escape"),
        ("a = 1\nb = yes\n", 2, "unsupported value"),
        ("a = 1\nb = 007\n", 2, "leading zero"),
        ("a = 1\nb = 1.\n", 2, "malformed float"),
        ("a = 1\nb = 1\nb = 2\n", 3, "duplicate key b"),
        ("a = 1\nb = 1\n\"b\" = 2\n", 3, "duplicate key b"),
        ("[p.\"m\"]\n[p.m]\n", 2, "table [p.m] given twice"),
        ("a = 1\n[t\n", 2, "expected ]"),
        ("a = 1\n[a.]\n", 2, "expected a bare key"),
        ("a = 1\nb = \"x\" y\n", 2, "unexpected text after the value"),
    ];
    for &(text, line, reason) in cases {
        let e = parse_lenient(text).expect_err(text);
        assert_eq!(
            (e.line, e.reason.contains(reason)),
            (line, true),
            "{text:?}: {e:?}"
        );
    }
}
