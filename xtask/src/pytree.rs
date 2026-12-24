//! The Python tree `hive-py/` (ADR-0068): its `module.toml`, its runtime and test locks and
//! the license ids of their pins against `deny.toml`.

use std::path::Path;

use crate::util::{self, Errors};

/// Directory of the Python tree, relative to the repository root.
pub const DIR: &str = "hive-py";

/// Packages admitted to `requirements.lock` by an ADR naming `hive-py` and `dep:py:<name>`.
pub const ADMITTED: &[&str] = &["cronsim"];

/// Packages admitted to `requirements-test.lock`: `pytest` (ADR-0068 section 3.5) and `mutmut`
/// (ADR-0197), each with the packages it requires.
pub const TEST_ADMITTED: &[&str] = &[
    "pytest",
    "iniconfig",
    "packaging",
    "pluggy",
    "pygments",
    "mutmut",
    "click",
    "coverage",
    "libcst",
    "linkify-it-py",
    "markdown-it-py",
    "mdit-py-plugins",
    "mdurl",
    "platformdirs",
    "pyyaml",
    "rich",
    "setproctitle",
    "textual",
    "typing-extensions",
];

/// License ids a pin of `requirements-test.lock` may carry beside `[licenses] allow` of
/// `deny.toml` (ADR-0197).
pub const TEST_LICENSES: &[&str] = &["PSF-2.0"];

/// One pin of a lock.
pub struct Pin {
    /// The name, normalised.
    pub name: String,
    pub version: String,
    /// The license expression of the pin's comment, empty without one.
    pub license: String,
    /// The number of the pin's first line.
    pub line: usize,
}

pub struct PyTree {
    pub role: String,
    pub contracts: Vec<String>,
    /// The pins of `requirements.lock`.
    pub packages: Vec<Pin>,
    /// The pins of `requirements-test.lock`.
    pub test_packages: Vec<Pin>,
}

/// Reads `module.toml`, `requirements.lock` and `requirements-test.lock` of the tree; every
/// malformed entry is an error.
pub fn load(root: &Path) -> Result<PyTree, Errors> {
    let mut errors = Errors::new();
    let module = format!("{DIR}/module.toml");
    let (role, contracts) = match util::read(&root.join(&module)).and_then(|t| {
        t.parse::<toml::Table>()
            .map_err(|e| format!("{module}: {e}"))
    }) {
        Ok(table) => {
            let role = table.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role.trim().is_empty() {
                errors.push(format!("{module}: role is missing"));
            }
            let contracts = match table.get("contracts").and_then(|v| v.as_array()) {
                Some(a) => a
                    .iter()
                    .filter_map(|v| {
                        let id = v.as_str();
                        if id.is_none() {
                            errors.push(format!("{module}: contract id {v} is not a string"));
                        }
                        id.map(str::to_string)
                    })
                    .collect(),
                None => {
                    errors.push(format!("{module}: contracts = [...] is missing"));
                    Vec::new()
                }
            };
            (role.to_string(), contracts)
        }
        Err(e) => {
            errors.push(e);
            (String::new(), Vec::new())
        }
    };
    let mut lock = |file: &str| {
        let rel = format!("{DIR}/{file}");
        match util::read(&root.join(&rel)) {
            Ok(text) => parse_lock(&rel, &text, &mut errors),
            Err(e) => {
                errors.push(e);
                Vec::new()
            }
        }
    };
    let packages = lock("requirements.lock");
    let test_packages = lock("requirements-test.lock");
    if errors.is_empty() {
        Ok(PyTree {
            role,
            contracts,
            packages,
            test_packages,
        })
    } else {
        Err(errors)
    }
}

/// The line without its comment: a `#` at the start or after whitespace, as pip reads it.
fn strip_comment(line: &str) -> &str {
    let mut prev_space = true;
    for (i, c) in line.char_indices() {
        if c == '#' && prev_space {
            return &line[..i];
        }
        prev_space = c.is_whitespace();
    }
    line
}

/// The lines of `text` as pip joins them, each with the number of its first line: a line
/// ending in `\` continues on the next unless it is a comment line, which ends the join.
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, String)> = None;
    for (n, line) in text.lines().enumerate() {
        let comment = line.trim_start().starts_with('#');
        if line.ends_with('\\') && !comment {
            let (_, joined) = open.get_or_insert_with(|| (n + 1, String::new()));
            joined.push_str(line.trim_matches('\\'));
            continue;
        }
        let (first, mut joined) = open.take().unwrap_or((n + 1, String::new()));
        if comment && !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(line);
        out.push((first, joined));
    }
    out.extend(open);
    out
}

/// The `name==version` or `name===version` pin of every requirement with the license
/// expression of its comment; comments and blank lines carry none.
fn parse_lock(rel: &str, text: &str, errors: &mut Errors) -> Vec<Pin> {
    let mut out = Vec::new();
    for (n, line) in logical_lines(text) {
        let req = strip_comment(&line);
        let license = line[req.len()..].strip_prefix('#').unwrap_or("").trim();
        let req = req.trim();
        if req.is_empty() {
            continue;
        }
        let pin = req.split_whitespace().next().unwrap_or("");
        let split = pin.split_once("===").or_else(|| pin.split_once("=="));
        match split {
            Some((name, version))
                if !name.is_empty()
                    && !name.contains('=')
                    && !version.is_empty()
                    && !version.contains('=') =>
            {
                out.push(Pin {
                    name: name.to_ascii_lowercase().replace(['_', '.'], "-"),
                    version: version.to_string(),
                    license: license.to_string(),
                    line: n,
                });
            }
            _ => errors.push(format!(
                "{rel}:{n}: `{pin}` is not an exact `name==version` pin"
            )),
        }
    }
    out
}

/// The license ids of `[licenses] allow` in `deny.toml`.
pub fn license_allow(root: &Path) -> Result<Vec<String>, String> {
    let table: toml::Table = util::read(&root.join("deny.toml"))?
        .parse()
        .map_err(|e| format!("deny.toml: {e}"))?;
    table
        .get("licenses")
        .and_then(|l| l.get("allow"))
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .ok_or_else(|| "deny.toml: [licenses] allow = [...] is missing".to_string())
}

/// One line for each pin of the lock `rel` without a license id or with an id, of any of an
/// `A OR B` or `A AND B` expression, outside `allow` (ADR-0068 section 3.5).
pub fn license_violations(rel: &str, pins: &[Pin], allow: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in pins {
        let ids: Vec<&str> = p
            .license
            .split_whitespace()
            .map(|w| w.trim_matches(['(', ')']))
            .filter(|w| !w.is_empty() && !matches!(*w, "OR" | "AND"))
            .collect();
        let denied: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| !allow.iter().any(|a| a.as_str() == *id))
            .collect();
        let at = format!("{rel}:{}: `{}=={}`", p.line, p.name, p.version);
        if ids.is_empty() {
            out.push(format!(
                "{at} has no license id in its comment (ADR-0068 section 3.5)"
            ));
        } else if !denied.is_empty() {
            out.push(format!(
                "{at}: license `{}` is not in `[licenses] allow` of deny.toml (ADR-0068 section 3.5)",
                denied.join("`, `")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins(text: &str) -> (Vec<Pin>, Errors) {
        let mut errors = Errors::new();
        let pins = parse_lock("x.lock", text, &mut errors);
        (pins, errors)
    }

    #[test]
    fn arbitrary_equality_pins_the_version() {
        let (p, errors) = pins("Foo.Bar===1.0+local --hash=sha256:00  # MIT\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            (p[0].name.as_str(), p[0].version.as_str()),
            ("foo-bar", "1.0+local")
        );
        assert_eq!(p[0].license, "MIT");
        let (_, errors) = pins("a====1\nb==\n==1\n");
        assert_eq!(errors.len(), 3, "{errors:?}");
    }

    #[test]
    fn backslash_continued_hash_lines_are_one_pin() {
        let text = "# head\npytest==8.4.2 \\\n    --hash=sha256:00 \\\n    --hash=sha256:11  # MIT\npluggy==1.6.0 \\\n# BSD-2-Clause\nx==1 \\";
        let (p, errors) = pins(text);
        assert!(errors.is_empty(), "{errors:?}");
        let got: Vec<_> = p
            .iter()
            .map(|p| (p.name.as_str(), p.line, p.license.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("pytest", 2, "MIT"),
                ("pluggy", 5, "BSD-2-Clause"),
                ("x", 7, "")
            ]
        );
    }

    #[test]
    fn a_license_id_outside_the_allow_list_names_the_package() {
        let (p, _) = pins(
            "a==1  # MIT\nb==2  # Apache-2.0 OR LGPL-2.1\nc==3  # (MIT OR BSD-2-Clause)\nd==4\n",
        );
        let allow = [
            "MIT".to_string(),
            "Apache-2.0".to_string(),
            "BSD-2-Clause".to_string(),
        ];
        assert_eq!(
            license_violations("x.lock", &p, &allow),
            [
                "x.lock:2: `b==2`: license `LGPL-2.1` is not in `[licenses] allow` of deny.toml (ADR-0068 section 3.5)",
                "x.lock:4: `d==4` has no license id in its comment (ADR-0068 section 3.5)",
            ]
        );
    }
}
