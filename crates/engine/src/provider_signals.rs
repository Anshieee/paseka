//! What the model provider did instead of a normal answer in a turn (C6 `ProviderSignals`): a
//! refusal stop, and an answering model other than the one the turn's route alias pins.

use paseka_contracts::generated::c4g::{RoutesAnswer, StopReason};
use paseka_contracts::generated::c6::{ModelSwitch, ProviderSignals, Refusal};

use crate::agent::{Ended, Outcome};
use crate::window;

/// The `maxLength` of C6 `Refusal.category`; C4G bounds the vendor's category by nothing.
const MAX_CATEGORY_CHARS: usize = 128;

/// The signals of `outcome`, run on route `alias` of the gateway's `routes`: a refusal with the
/// last step's non-empty vendor category, cut to C6's length, when its loop ended on a `refusal`
/// stop; a model switch when the last routed step's answering model (its non-empty `stop` model,
/// else its `route` model) is not the one `routes` names for `alias`, both without a trailing
/// `-YYYYMMDD`; none when neither.
pub fn of(
    outcome: &Outcome,
    alias: &str,
    routes: Option<&RoutesAnswer>,
) -> Option<ProviderSignals> {
    let refusal = matches!(outcome.ended, Ended::Stopped(StopReason::Refusal)).then(|| Refusal {
        category: outcome
            .steps
            .last()
            .and_then(|step| step.refusal_category.as_deref())
            .filter(|category| !category.is_empty())
            .map(|category| category.chars().take(MAX_CATEGORY_CHARS).collect()),
    });
    let requested = routes.and_then(|routes| window::pinned_model(routes, alias));
    let answered = outcome.steps.iter().rev().find_map(|step| {
        let route = step.route.as_ref()?;
        let stopped = step.model.as_deref().filter(|model| !model.is_empty());
        Some(stopped.unwrap_or(&route.model))
    });
    let model_switch = requested
        .zip(answered)
        .filter(|(requested, answered)| undated(requested) != undated(answered))
        .map(|(requested, answered)| ModelSwitch {
            requested: requested.to_owned(),
            answered: answered.to_owned(),
        });
    if refusal.is_none() && model_switch.is_none() {
        return None;
    }
    Some(ProviderSignals {
        refusal,
        model_switch,
    })
}

/// `model` without a trailing `-YYYYMMDD` snapshot date.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => model,
    }
}
