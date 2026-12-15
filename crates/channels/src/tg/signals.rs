//! The owner's lines for the model provider's signals of a turn (C6 `ProviderSignals`): a
//! refusal and an answer by another model than the route pins, in the install language.

use paseka_contracts::config::Language;
use paseka_contracts::generated::c6::{ModelSwitch, Refusal};

use super::locale;

/// The English lines, one `key = text` line per key.
const EN: &str = "refusal = ⚠️ The model declined to answer this request.\n\
                  refusal_category = ⚠️ The model declined to answer this request. \
                  (category: {category})\n\
                  model_switch = ℹ️ Answered by {answered} instead of {requested}.\n";
/// The Russian lines, a locale file.
const RU: &str = include_str!("signals.ru.txt");

/// The line that the provider refused to answer, naming its category when it has one.
pub fn refusal_line(refusal: &Refusal, language: Language) -> String {
    match &refusal.category {
        Some(category) => {
            locale::words(EN, RU, language, "refusal_category").replace("{category}", category)
        }
        None => locale::words(EN, RU, language, "refusal").to_owned(),
    }
}

/// The line that `switch.answered` answered instead of `switch.requested`.
pub fn switch_line(switch: &ModelSwitch, language: Language) -> String {
    locale::words(EN, RU, language, "model_switch")
        .replace("{answered}", &switch.answered)
        .replace("{requested}", &switch.requested)
}
