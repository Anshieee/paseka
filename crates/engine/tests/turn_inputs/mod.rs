//! The builders of the turn-context counter's inputs: copies of the committed inputs directory
//! and input files written into one.

use std::fs;
use std::path::{Path, PathBuf};

use paseka_engine::turn_tokens::Input;
use serde_json::{Value, json};

use crate::fake_gateway::{Scratch, copy_tree};

/// The committed inputs directory.
pub(crate) const FIXTURE: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/turn-context");

/// A copy of the committed inputs directory as `name` inside `scratch`.
pub(crate) fn committed(scratch: &Scratch, name: &str) -> PathBuf {
    let dir = scratch.path(name);
    copy_tree(Path::new(FIXTURE), &dir);
    dir
}

/// The input object of `message` after no history, recalling no fact.
pub(crate) fn input(message: &str) -> Value {
    json!({"message": message, "history": [], "memory": []})
}

/// A garden fact of `text` about `entity`, as the recall receives it.
pub(crate) fn fact(text: &str, entity: &str) -> Value {
    json!({
        "fact": text,
        "entity": entity,
        "valid_from": 1_764_547_200,
        "source_ref": "chat:synthetic-1",
        "score": 0.9,
        "fact_id": "fact-1",
    })
}

/// Writes `text` as the input file `<id>.json` in `dir`.
pub(crate) fn write(dir: &Path, id: &str, text: &str) {
    fs::write(dir.join(format!("{id}.json")), text).unwrap();
}

/// The input of the file `<id>.json` in `dir`.
pub(crate) fn read(dir: &Path, id: &str) -> Input {
    Input::read(&dir.join(format!("{id}.json"))).unwrap()
}
