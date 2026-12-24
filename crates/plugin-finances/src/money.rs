//! Money (ADR-0144 section 3): an amount is an integer in the minor units of its ISO 4217
//! currency, read from decimal text and written back as decimal text, never through a float;
//! a rate is a currency's units per 1 EUR, also decimal text, and a conversion is exact integer
//! arithmetic rounded once, half away from zero.

/// The currencies of ISO 4217 with their minor units, by code (the list published 2026-09-17,
/// without the `X..` codes of metals, testing and special drawing rights).
pub const ISO_4217: [(&str, u32); 159] = [
    ("AED", 2),
    ("AFN", 2),
    ("ALL", 2),
    ("AMD", 2),
    ("AOA", 2),
    ("ARS", 2),
    ("AUD", 2),
    ("AWG", 2),
    ("AZN", 2),
    ("BAM", 2),
    ("BBD", 2),
    ("BDT", 2),
    ("BHD", 3),
    ("BIF", 0),
    ("BMD", 2),
    ("BND", 2),
    ("BOB", 2),
    ("BOV", 2),
    ("BRL", 2),
    ("BSD", 2),
    ("BTN", 2),
    ("BWP", 2),
    ("BYN", 2),
    ("BZD", 2),
    ("CAD", 2),
    ("CDF", 2),
    ("CHE", 2),
    ("CHF", 2),
    ("CHW", 2),
    ("CLF", 4),
    ("CLP", 0),
    ("CNY", 2),
    ("COP", 2),
    ("COU", 2),
    ("CRC", 2),
    ("CUP", 2),
    ("CVE", 2),
    ("CZK", 2),
    ("DJF", 0),
    ("DKK", 2),
    ("DOP", 2),
    ("DZD", 2),
    ("EGP", 2),
    ("ERN", 2),
    ("ETB", 2),
    ("EUR", 2),
    ("FJD", 2),
    ("FKP", 2),
    ("GBP", 2),
    ("GEL", 2),
    ("GHS", 2),
    ("GIP", 2),
    ("GMD", 2),
    ("GNF", 0),
    ("GTQ", 2),
    ("GYD", 2),
    ("HKD", 2),
    ("HNL", 2),
    ("HTG", 2),
    ("HUF", 2),
    ("IDR", 2),
    ("ILS", 2),
    ("INR", 2),
    ("IQD", 3),
    ("IRR", 2),
    ("ISK", 0),
    ("JMD", 2),
    ("JOD", 3),
    ("JPY", 0),
    ("KES", 2),
    ("KGS", 2),
    ("KHR", 2),
    ("KMF", 0),
    ("KPW", 2),
    ("KRW", 0),
    ("KWD", 3),
    ("KYD", 2),
    ("KZT", 2),
    ("LAK", 2),
    ("LBP", 2),
    ("LKR", 2),
    ("LRD", 2),
    ("LSL", 2),
    ("LYD", 3),
    ("MAD", 2),
    ("MDL", 2),
    ("MGA", 2),
    ("MKD", 2),
    ("MMK", 2),
    ("MNT", 2),
    ("MOP", 2),
    ("MRU", 2),
    ("MUR", 2),
    ("MVR", 2),
    ("MWK", 2),
    ("MXN", 2),
    ("MXV", 2),
    ("MYR", 2),
    ("MZN", 2),
    ("NAD", 2),
    ("NGN", 2),
    ("NIO", 2),
    ("NOK", 2),
    ("NPR", 2),
    ("NZD", 2),
    ("OMR", 3),
    ("PAB", 2),
    ("PEN", 2),
    ("PGK", 2),
    ("PHP", 2),
    ("PKR", 2),
    ("PLN", 2),
    ("PYG", 0),
    ("QAR", 2),
    ("RON", 2),
    ("RSD", 2),
    ("RUB", 2),
    ("RWF", 0),
    ("SAR", 2),
    ("SBD", 2),
    ("SCR", 2),
    ("SDG", 2),
    ("SEK", 2),
    ("SGD", 2),
    ("SHP", 2),
    ("SLE", 2),
    ("SOS", 2),
    ("SRD", 2),
    ("SSP", 2),
    ("STN", 2),
    ("SVC", 2),
    ("SYP", 2),
    ("SZL", 2),
    ("THB", 2),
    ("TJS", 2),
    ("TMT", 2),
    ("TND", 3),
    ("TOP", 2),
    ("TRY", 2),
    ("TTD", 2),
    ("TWD", 2),
    ("TZS", 2),
    ("UAH", 2),
    ("UGX", 0),
    ("USD", 2),
    ("USN", 2),
    ("UYI", 0),
    ("UYU", 2),
    ("UYW", 4),
    ("UZS", 2),
    ("VED", 2),
    ("VES", 2),
    ("VND", 0),
    ("VUV", 0),
    ("WST", 2),
    ("YER", 2),
    ("ZAR", 2),
    ("ZMW", 2),
    ("ZWG", 2),
];

/// The largest amount in minor units the program takes (10^15).
pub const MAX_MINOR: i64 = 1_000_000_000_000_000;

/// The minor-unit exponent of an ISO 4217 code, `None` for an unknown code.
pub fn exponent(code: &str) -> Option<u32> {
    ISO_4217
        .binary_search_by(|(c, _)| c.cmp(&code))
        .ok()
        .map(|i| ISO_4217[i].1)
}

/// The ISO 4217 code of `text` (trimmed, any case), or why it is not one.
///
/// # Errors
/// Not three letters, or not a code of the list.
pub fn currency(text: &str) -> Result<String, String> {
    let code = text.trim().to_ascii_uppercase();
    if exponent(&code).is_some() {
        Ok(code)
    } else {
        Err(format!(
            "{:?} is not an ISO 4217 currency code (EUR, RSD, USD, ...)",
            text.trim()
        ))
    }
}

fn pow10(n: u32) -> i128 {
    10_i128.pow(n)
}

/// The digits of a positive decimal `text` (`12`, `12.5`, `12,50`, `0.99`) as `(digits, scale)`:
/// the integer of all its digits and the number of them after the point. Trailing zeros after
/// the point are dropped.
fn decimal(text: &str) -> Option<(i128, u32)> {
    let text = text.trim();
    let text = if text.contains('.') {
        text.to_owned()
    } else {
        text.replacen(',', ".", 1)
    };
    let (int, frac) = match text.split_once('.') {
        Some((i, f)) => (i, f.trim_end_matches('0')),
        None => (text.as_str(), ""),
    };
    if int.is_empty() && frac.is_empty() && !text.contains('0') {
        return None;
    }
    if !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if int.len() + frac.len() > 24 {
        return None;
    }
    let digits = format!("{int}{frac}");
    let value: i128 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    Some((value, u32::try_from(frac.len()).ok()?))
}

/// The decimal text of a JSON amount: a string as given, a number as its JSON text.
pub fn amount_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The minor units of a positive decimal amount `text` in a currency of `exp` decimals.
///
/// # Errors
/// Not a plain decimal, zero or negative, more decimals than the currency has, or over
/// [`MAX_MINOR`].
pub fn parse_amount(text: &str, exp: u32) -> Result<i64, String> {
    let (digits, scale) = decimal(text).ok_or_else(|| {
        format!("amount {text:?} is not a plain decimal such as 12 or 12.50 (no sign, no spaces)")
    })?;
    if scale > exp {
        return Err(format!(
            "amount {text:?} has more decimals than the currency's {exp}"
        ));
    }
    let minor = digits * pow10(exp - scale);
    if minor <= 0 {
        return Err(format!("amount {text:?} is not above zero"));
    }
    i64::try_from(minor)
        .ok()
        .filter(|m| *m <= MAX_MINOR)
        .ok_or_else(|| format!("amount {text:?} is too large"))
}

/// The exact decimal text of `minor` units of a currency of `exp` decimals: `12.50`, `350`.
pub fn exact(minor: i64, exp: u32) -> String {
    if exp == 0 {
        return minor.to_string();
    }
    let unit = i64::try_from(pow10(exp)).unwrap_or(i64::MAX);
    let sign = if minor < 0 { "-" } else { "" };
    let abs = minor.unsigned_abs();
    let unit = unit.unsigned_abs();
    format!(
        "{sign}{}.{:0width$}",
        abs / unit,
        abs % unit,
        width = usize::try_from(exp).unwrap_or(2)
    )
}

/// `minor` units rounded to whole units, half away from zero.
pub fn whole(minor: i64, exp: u32) -> i64 {
    let unit = pow10(exp);
    let m = i128::from(minor);
    let half = unit / 2;
    let w = if m >= 0 {
        (m + half) / unit
    } else {
        -((-m + half) / unit)
    };
    i64::try_from(w).unwrap_or(0)
}

/// `n` with its thousands grouped: `35 000` (a no-break space) in Russian, `35,000` in English.
pub fn grouped(n: i64, ru: bool) -> String {
    let digits = n.unsigned_abs().to_string();
    let sep = if ru { '\u{a0}' } else { ',' };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// An amount as the tab shows it: whole units with the code (`1 234 EUR`); an amount under one
/// unit keeps its decimals (`0.40 EUR`), so a small one never reads as zero.
pub fn shown(minor: i64, code: &str, ru: bool) -> String {
    let exp = exponent(code).unwrap_or(2);
    let w = whole(minor, exp);
    if w == 0 && minor != 0 {
        format!("{} {code}", exact(minor, exp))
    } else {
        format!("{} {code}", grouped(w, ru))
    }
}

/// A rate: units of a currency per 1 EUR, as `(digits, scale)`.
pub type Rate = (i128, u32);

/// The rate of EUR itself.
pub const EUR_RATE: Rate = (1, 0);

/// A rate from its decimal text: positive, at most 10 significant digits and 6 decimals (the
/// ECB gives 4 to 5 significant digits, a central bank's middle rate 4 decimals).
///
/// # Errors
/// Not such a decimal.
pub fn parse_rate(text: &str) -> Result<Rate, String> {
    let (digits, scale) = decimal(text)
        .ok_or_else(|| format!("rate {text:?} is not a plain decimal such as 117.1708"))?;
    if digits <= 0 {
        return Err(format!("rate {text:?} is not above zero"));
    }
    if scale > 6 || digits >= pow10(10) {
        return Err(format!(
            "rate {text:?} has more than 10 significant digits or 6 decimals"
        ));
    }
    Ok((digits, scale))
}

/// `minor` units of a currency of `from_exp` decimals and rate `from` (per 1 EUR) in a currency
/// of `to_exp` decimals and rate `to`, rounded half away from zero; `None` on an overflow.
pub fn convert(minor: i64, from_exp: u32, from: Rate, to_exp: u32, to: Rate) -> Option<i64> {
    // minor / 10^fe / (fm / 10^fs) * (tm / 10^ts) * 10^te
    let num = i128::from(minor)
        .checked_mul(pow10(from.1))?
        .checked_mul(to.0)?
        .checked_mul(pow10(to_exp))?;
    let den = pow10(from_exp)
        .checked_mul(from.0)?
        .checked_mul(pow10(to.1))?;
    if den <= 0 {
        return None;
    }
    let rounded = if num >= 0 {
        (num * 2 + den) / (den * 2)
    } else {
        -((-num * 2 + den) / (den * 2))
    };
    i64::try_from(rounded).ok()
}

/// The owner's currency words and signs with their codes.
const WORDS: [(&str, &str); 30] = [
    ("€", "EUR"),
    ("eur", "EUR"),
    ("euro", "EUR"),
    ("euros", "EUR"),
    ("евро", "EUR"),
    ("евр", "EUR"),
    ("rsd", "RSD"),
    ("din", "RSD"),
    ("dinar", "RSD"),
    ("dinara", "RSD"),
    ("dinars", "RSD"),
    ("дин", "RSD"),
    ("динар", "RSD"),
    ("динара", "RSD"),
    ("динаров", "RSD"),
    ("$", "USD"),
    ("usd", "USD"),
    ("dollar", "USD"),
    ("dollars", "USD"),
    ("доллар", "USD"),
    ("доллара", "USD"),
    ("долларов", "USD"),
    ("₽", "RUB"),
    ("руб", "RUB"),
    ("рубль", "RUB"),
    ("рубля", "RUB"),
    ("рублей", "RUB"),
    ("£", "GBP"),
    ("фунтов", "GBP"),
    ("gbp", "GBP"),
];

/// The ISO code a currency word of the owner names: `euro`, `€`, `din`, `usd`, a Russian word, ...
pub fn currency_word(word: &str) -> Option<&'static str> {
    let w = word.trim().to_lowercase();
    let w = w.trim_matches(|c: char| c == '.' || c == ',' || c == '!' || c == '?');
    WORDS
        .iter()
        .find(|(k, _)| *k == w)
        .map(|(_, c)| *c)
        .or_else(|| {
            let upper = w.to_ascii_uppercase();
            ISO_4217.iter().find(|(c, _)| *c == upper).map(|(c, _)| *c)
        })
}

/// The amount and the currency an answer such as `12 euro`, `12.50 EUR`, `€12` or `350` names,
/// each when present: the first number and the first currency word.
pub fn money_in(text: &str) -> (Option<String>, Option<&'static str>) {
    let mut amount = None;
    let mut code = None;
    let mut spaced = String::new();
    let mut last: Option<bool> = None;
    for c in text.chars() {
        let digit = c.is_ascii_digit() || ((c == '.' || c == ',') && last == Some(true));
        let kind = if c.is_whitespace() { None } else { Some(digit) };
        if kind.is_some() && last.is_some() && kind != last {
            spaced.push(' ');
        }
        spaced.push(c);
        last = kind;
    }
    for token in spaced.split_whitespace() {
        let t = token.trim_end_matches(['.', ',']);
        if amount.is_none() && t.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
            amount = Some(t.to_owned());
        } else if code.is_none() {
            code = currency_word(t);
        }
    }
    (amount, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_knows_the_exponents() {
        assert!(ISO_4217.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(exponent("EUR"), Some(2));
        assert_eq!(exponent("RSD"), Some(2));
        assert_eq!(exponent("JPY"), Some(0));
        assert_eq!(exponent("KWD"), Some(3));
        assert_eq!(exponent("XAU"), None);
        assert_eq!(currency(" eur ").unwrap(), "EUR");
        assert!(currency("EURO").is_err());
    }

    #[test]
    fn amounts_are_exact_minor_units() {
        assert_eq!(parse_amount("12", 2), Ok(1200));
        assert_eq!(parse_amount("12.5", 2), Ok(1250));
        assert_eq!(parse_amount("12,50", 2), Ok(1250));
        assert_eq!(parse_amount("17.77", 2), Ok(1777));
        assert_eq!(parse_amount("0.1", 2), Ok(10));
        assert_eq!(parse_amount("35000", 2), Ok(3_500_000));
        assert_eq!(parse_amount("1000.0", 0), Ok(1000));
        assert!(parse_amount("12.345", 2).is_err());
        assert!(parse_amount("0", 2).is_err());
        assert!(parse_amount("-5", 2).is_err());
        assert!(parse_amount("1 200", 2).is_err());
        assert!(parse_amount("1e3", 2).is_err());
        assert!(parse_amount("", 2).is_err());
        assert!(parse_amount(".", 2).is_err());
        assert_eq!(exact(1250, 2), "12.50");
        assert_eq!(exact(5, 2), "0.05");
        assert_eq!(exact(350, 0), "350");
        assert_eq!(whole(1250, 2), 13);
        assert_eq!(whole(1249, 2), 12);
        assert_eq!(whole(-1250, 2), -13);
        assert_eq!(shown(3_500_000, "RSD", true), "35\u{a0}000 RSD");
        assert_eq!(shown(40, "EUR", false), "0.40 EUR");
        assert_eq!(grouped(1_234_567, false), "1,234,567");
    }

    #[test]
    fn a_conversion_rounds_once() {
        // 35 000 RSD at 117.1708 RSD per EUR is 298.71 EUR.
        let rsd = parse_rate("117.1708").unwrap();
        assert_eq!(convert(3_500_000, 2, rsd, 2, EUR_RATE), Some(29_871));
        // 12 EUR in RSD.
        assert_eq!(convert(1200, 2, EUR_RATE, 2, rsd), Some(140_605));
        // 1000 JPY at 173.91 per EUR into USD at 1.0894: 6.26 USD.
        let jpy = parse_rate("173.91").unwrap();
        let usd = parse_rate("1.0894").unwrap();
        assert_eq!(convert(1000, 0, jpy, 2, usd), Some(626));
        assert!(parse_rate("0").is_err());
        assert!(parse_rate("1.1234567").is_err());
    }

    #[test]
    fn an_answer_names_its_amount_and_currency() {
        assert_eq!(money_in("12 евро"), (Some("12".to_owned()), Some("EUR")));
        assert_eq!(money_in("€12.50"), (Some("12.50".to_owned()), Some("EUR")));
        assert_eq!(
            money_in("35000din"),
            (Some("35000".to_owned()), Some("RSD"))
        );
        assert_eq!(
            money_in("12,5 RSD."),
            (Some("12,5".to_owned()), Some("RSD"))
        );
        assert_eq!(money_in("350"), (Some("350".to_owned()), None));
        assert_eq!(money_in("в евро"), (None, Some("EUR")));
        assert_eq!(money_in("не помню"), (None, None));
    }
}
