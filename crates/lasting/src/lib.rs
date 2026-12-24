//! Which attributes of a person last and which change, by the words of the attribute's name, and
//! the age at which a statement of a changing one is stale (ADR-0199).

#![forbid(unsafe_code)]

/// The age in seconds past which a statement no longer speaks for the present: two years of
/// 365.25 days.
pub const STALE_SECONDS: u32 = 63_115_200;

/// Words that make an attribute lasting whatever else its name holds.
const LASTING: [&str; 12] = [
    "birth",
    "birthday",
    "birthdate",
    "birthplace",
    "born",
    "origin",
    "education",
    "degree",
    "diploma",
    "citizenship",
    "nationality",
    "native",
];

/// Words that make an attribute lasting only without a word of [`CHANGING`]: `full_name` is the
/// person's own, `employer_name` is not.
const NAMES: [&str; 2] = ["name", "surname"];

/// Words that make an attribute without a word of [`LASTING`] changing.
const CHANGING: [&str; 20] = [
    "city",
    "town",
    "country",
    "address",
    "residence",
    "location",
    "employer",
    "company",
    "workplace",
    "job",
    "position",
    "role",
    "title",
    "occupation",
    "profession",
    "salary",
    "income",
    "status",
    "level",
    "age",
];

/// What the name of an attribute says of its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nature {
    /// A value holds for life.
    Lasting,
    /// A value gives way to another one.
    Changing,
    /// The name does not tell.
    Untold,
}

/// The nature of `attribute` by its whole words, runs of letters and digits in any case.
pub fn nature(attribute: &str) -> Nature {
    let has = |list: &[&str]| {
        attribute
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| list.iter().any(|known| word.eq_ignore_ascii_case(known)))
    };
    if has(&LASTING) {
        Nature::Lasting
    } else if has(&CHANGING) {
        Nature::Changing
    } else if has(&NAMES) {
        Nature::Lasting
    } else {
        Nature::Untold
    }
}
