//! The plugins' days (ADR-0187 section 2): the client op `days` calls the `[days]` read tool of
//! every enabled plugin with `{"from", "to", "today"}`, all at once, and answers per plugin, in
//! name order, its C12 `Days` of the asked range or the refusal it met. One plugin's failure is
//! its entry's refusal and one audit line, never the whole answer's.

use std::thread;
use std::time::Instant;

use paseka_contracts::generated::c12::{Days, Op, Refusal, RefusalCode, RequestFace};
use paseka_contracts::plugin_client::{DaysAnswer, DaysEntry};
use serde_json::{Map, Value, json};

use super::{DEADLINE, Host, answer, refusal};
use crate::plugins::layer::date_days;
use crate::plugins::manifest::{Package, text_in};

/// The most days of one `days` request, `from` and `to` included: a month grid of six weeks.
pub const MAX_DAYS: i64 = 42;

/// Checks the range of a `days` request.
///
/// # Errors
/// `invalid` when `from` or `to` is not a date `YYYY-MM-DD`, `to` is before `from`, or the range
/// holds more than [`MAX_DAYS`] days.
pub fn check_range(from: &str, to: &str) -> Result<(), Refusal> {
    let date = |name: &str, text: &str| {
        date_days(text).ok_or_else(|| {
            refusal(
                RefusalCode::Invalid,
                format!("`{name}` is not a date YYYY-MM-DD: {text:?}"),
            )
        })
    };
    let (first, last) = (date("from", from)?, date("to", to)?);
    if last < first {
        return Err(refusal(
            RefusalCode::Invalid,
            format!("`to` {to} is before `from` {from}"),
        ));
    }
    if last - first + 1 > MAX_DAYS {
        return Err(refusal(
            RefusalCode::Invalid,
            format!("{from} to {to} is more than {MAX_DAYS} days"),
        ));
    }
    Ok(())
}

impl Host {
    /// The days `from` to `to` (a range [`check_range`] accepts) of every enabled plugin with
    /// `[days]`, in name order, each its title in `lang` and either the C12 `Days` its tool
    /// answered for that range or the refusal it met, with an audit line. The runs go at once,
    /// so the answer waits at most one run's deadline.
    pub fn days(&self, from: &str, to: &str, lang: &str) -> DaysAnswer {
        let asked: Vec<(Package, String)> = self
            .packages()
            .into_iter()
            .filter_map(|package| {
                let tool = package.manifest.days.as_ref()?.tool.clone();
                self.enabled(package.name()).then_some((package, tool))
            })
            .collect();
        let mut args = Map::new();
        args.insert("from".into(), json!(from));
        args.insert("to".into(), json!(to));
        args.insert("today".into(), json!(self.day_of(super::now())));
        let args = &args;
        let answered: Vec<Result<Days, Refusal>> = thread::scope(|scope| {
            let runs: Vec<_> = asked
                .iter()
                .map(|(package, tool)| {
                    thread::Builder::new()
                        .name("plugin-days".into())
                        .spawn_scoped(scope, move || self.days_of(package, tool, args, lang))
                })
                .collect();
            runs.into_iter()
                .map(|run| match run {
                    Ok(run) => run.join().unwrap_or_else(|_| {
                        Err(refusal(RefusalCode::Internal, "the run's thread panicked"))
                    }),
                    Err(e) => Err(refusal(
                        RefusalCode::Internal,
                        format!("the run's thread: {e}"),
                    )),
                })
                .collect()
        });
        let plugins = asked
            .iter()
            .zip(answered)
            .map(|((package, tool), answered)| {
                let checked = answered.and_then(|days| {
                    if days.from == from && days.to == to {
                        Ok(days)
                    } else {
                        Err(refusal(
                            RefusalCode::Internal,
                            format!(
                                "asked for {from} to {to}, answered {} to {}",
                                days.from, days.to
                            ),
                        ))
                    }
                });
                let (days, refused) = match checked {
                    Ok(days) => (Some(days), None),
                    Err(refused) => {
                        self.audit(
                            package.name(),
                            &format!("days {from} to {to} of {tool} failed: {}", refused.message),
                        );
                        (None, Some(refused))
                    }
                };
                DaysEntry {
                    plugin: package.name().to_owned(),
                    title: text_in(&package.manifest.title, lang),
                    days,
                    refusal: refused,
                }
            })
            .collect();
        DaysAnswer { plugins }
    }

    /// One run of `package`'s `[days]` tool `tool` with `args`, its answer read as C12 `Days`.
    fn days_of(
        &self,
        package: &Package,
        tool: &str,
        args: &Map<String, Value>,
        lang: &str,
    ) -> Result<Days, Refusal> {
        self.invoke(
            package,
            Op::Call,
            Some(tool),
            args.clone(),
            RequestFace::Host,
            None,
            None,
            lang,
            Instant::now() + DEADLINE,
            false,
        )
        .and_then(answer)
        .and_then(|value| {
            serde_json::from_value::<Days>(value)
                .map_err(|e| refusal(RefusalCode::Internal, format!("not a C12 Days: {e}")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_of_one_to_forty_two_days_in_order_is_accepted() {
        assert!(check_range("2026-12-17", "2026-12-17").is_ok());
        assert!(check_range("2026-11-30", "2027-01-10").is_ok());
        assert!(check_range("2024-02-28", "2024-03-01").is_ok());
    }

    #[test]
    fn a_range_backwards_too_long_or_not_of_dates_is_invalid() {
        for (from, to) in [
            ("2026-12-17", "2026-12-16"),
            ("2026-11-30", "2027-01-11"),
            ("2026-12-17", "2026-12-32"),
            ("2026-02-29", "2026-03-01"),
            ("17.12.2026", "2026-12-17"),
            ("", "2026-12-17"),
        ] {
            let refused = check_range(from, to).unwrap_err();
            assert_eq!(refused.code, RefusalCode::Invalid, "{from} {to}");
        }
    }
}
