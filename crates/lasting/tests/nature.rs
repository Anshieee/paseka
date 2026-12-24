//! The nature of an attribute by the words of its name.

use paseka_lasting::{Nature, nature};

#[test]
fn whole_words_in_any_case_tell_a_lasting_attribute_from_a_changing_one() {
    for (attribute, told) in [
        ("birthday", Nature::Lasting),
        ("birth_city", Nature::Lasting),
        ("country_of_origin", Nature::Lasting),
        ("education_level", Nature::Lasting),
        ("Citizenship", Nature::Lasting),
        ("full_name", Nature::Lasting),
        ("surname", Nature::Lasting),
        ("employer_name", Nature::Changing),
        ("home_city", Nature::Changing),
        ("employer", Nature::Changing),
        ("Job-Role", Nature::Changing),
        ("english level", Nature::Changing),
        ("capacity", Nature::Untold),
        ("nickname", Nature::Untold),
        ("partner", Nature::Untold),
        ("", Nature::Untold),
    ] {
        assert_eq!(nature(attribute), told, "{attribute:?}");
    }
}
