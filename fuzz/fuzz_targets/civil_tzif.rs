//! `paseka_civil::Zone::from_tzif` over arbitrary bytes as a TZif file (versions 1 to 4, with
//! the POSIX `TZ` rule of its footer): never a panic; a zone that reads answers `local` for any
//! instant with a date and time in range and a local time that is the instant shifted by its
//! offset (`days_from_civil` of its date gives the day back).
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_civil::{Zone, days_from_civil, month_len};

/// The extremes and a sweep of 1960 to 2100, a little over two years apart, off the hour.
fn instants() -> impl Iterator<Item = i64> {
    [i64::MIN, i64::MIN + 1, -(1 << 40), -(1 << 31), -1, 0, 1 << 31, 1 << 40, i64::MAX - 1, i64::MAX]
        .into_iter()
        .chain((0..64).map(|i| -315_619_200 + i * 69_413_537))
}

fuzz_target!(|data: &[u8]| {
    let Some(zone) = Zone::from_tzif(data) else { return };
    for t in instants() {
        let offset = zone.offset_at(t);
        let l = zone.local(t);
        assert_eq!(l.offset, offset, "local and offset_at agree at {t}");
        assert!((1..=12).contains(&l.month), "month {} at {t}", l.month);
        assert!(l.day >= 1 && i64::from(l.day) <= month_len(l.year, i64::from(l.month)), "day {} at {t}", l.day);
        assert!(l.hour < 24 && l.minute < 60 && l.second < 60, "{l:?} at {t}");
        // Away from the extremes the local time is t + offset exactly.
        if t.checked_add(offset).is_some_and(|s| s.unsigned_abs() < 1 << 50) {
            let days = days_from_civil(l.year, i64::from(l.month), i64::from(l.day));
            let tod = i64::from(l.hour) * 3600 + i64::from(l.minute) * 60 + i64::from(l.second);
            assert_eq!(days * 86_400 + tod, t + offset, "{l:?} at {t} offset {offset}");
        }
        let _ = (l.dmy_hm(), l.ymd_hm(), l.iso());
    }
});
