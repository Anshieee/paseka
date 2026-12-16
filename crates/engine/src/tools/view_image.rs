//! `view_image`, an addition on top of the reference (ADR-0184): the requests carry an earlier
//! image of the owner only as its label `[Image imgN: …]` ([`crate::images::label`]); this tool
//! shows the image of an id. Its result is text, as a C4G `tool_result` carries text only; the
//! agent puts the image block itself after the step's results in the same message, for the
//! requests of that turn only ([`crate::agent`]).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use paseka_contracts::generated::c4g;
use serde_json::{Map, Value, json};

use super::{Context, Output, Tool, VIEW_IMAGE, object_schema};
use crate::images;

const DESCRIPTION: &str = "Shows an image the owner sent in this conversation, by the id in its \
    label [Image imgN …]. Images of earlier messages are not in your context, only their labels; \
    this tool shows the image itself. You can call it on any image, any number of times.";

/// The image ids of the request a step's calls answer, which the agent sets before they run.
#[derive(Debug, Clone, Default)]
pub struct Shown(Arc<Mutex<images::Ids>>);

impl Shown {
    /// Makes `ids` the images the next calls may show.
    pub fn set(&self, ids: &[(String, String)]) {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.clear();
        held.extend_from_slice(ids);
    }

    fn get(&self) -> images::Ids {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The tool `view_image` over the ids its registry is given.
pub struct ViewImage {
    shown: Shown,
}

impl ViewImage {
    /// The tool over `shown`.
    #[must_use]
    pub fn new(shown: Shown) -> Self {
        Self { shown }
    }
}

impl Tool for ViewImage {
    fn definition(&self) -> c4g::Tool {
        c4g::Tool {
            name: VIEW_IMAGE.into(),
            description: DESCRIPTION.into(),
            input_schema: object_schema(
                json!({"id": {"type": "string", "description": "Image id, e.g. img2"}}),
                &["id"],
            ),
            native: None,
        }
    }

    /// `Image <id> is attached below.` when the image of `id` can be attached; the agent then
    /// attaches it. An unknown id lists the known ones.
    fn run(&self, input: &Map<String, Value>, _ctx: Context<'_>) -> Output {
        let id = input.get("id").and_then(Value::as_str).unwrap_or("").trim();
        let ids = self.shown.get();
        let Some(path) = images::path_of(&ids, id) else {
            if ids.is_empty() {
                return Output::error(format!(
                    "No image {id:?} in this conversation; it has no images."
                ));
            }
            let known: Vec<&str> = ids.iter().map(|(id, _)| id.as_str()).collect();
            return Output::error(format!(
                "No image {id:?} in this conversation; ids: {}.",
                known.join(", ")
            ));
        };
        match images::check(Path::new(path)) {
            Ok(()) => Output::ok(format!("Image {id} is attached below.")),
            Err(reason) => Output::error(format!(
                "Image {id} (saved at {path}) cannot be shown: {reason}."
            )),
        }
    }
}
