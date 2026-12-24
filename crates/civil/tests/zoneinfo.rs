//! [`Zone`] against an independent reader of the same files: `fixtures/zoneinfo/table.txt` holds
//! what Python's `zoneinfo` makes of the zone files beside it, at every transition and far from
//! any (`ci/civil_zones.py` writes both).

#![allow(missing_docs, clippy::unwrap_used)]

use std::path::Path;

use paseka_civil::Zone;

#[test]
fn a_zone_reads_as_pythons_zoneinfo_reads_it() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/zoneinfo");
    let table = std::fs::read_to_string(dir.join("table.txt")).unwrap();
    let mut lines = table.lines();
    let data = lines.next().unwrap();
    assert!(data.starts_with("tzdata "), "{data}");

    let mut zone = Zone::utc();
    let (mut zones, mut instants) = (0, 0);
    let mut wrong = Vec::new();
    for line in lines {
        if let Some(name) = line.strip_prefix("zone ") {
            zone = Zone::named(name, &[&dir]).unwrap();
            zones += 1;
            continue;
        }
        let mut fields = line.split(' ');
        let t: i64 = fields.next().unwrap().parse().unwrap();
        let offset: i64 = fields.next().unwrap().parse().unwrap();
        let local = fields.next().unwrap();
        let l = zone.local(t);
        let read = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            l.year, l.month, l.day, l.hour, l.minute, l.second
        );
        if (l.offset, read.as_str()) != (offset, local) {
            let name = zone.name().unwrap_or("UTC");
            wrong.push(format!(
                "{name} at {t}: {read} offset {}, not {local} offset {offset}",
                l.offset
            ));
        }
        instants += 1;
    }
    assert!(
        wrong.is_empty(),
        "{data}, {} of {instants} instants differ, first {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(20)]
    );
    assert_eq!(zones, 11);
    assert!(instants > 3_000, "{instants} instants");
}
