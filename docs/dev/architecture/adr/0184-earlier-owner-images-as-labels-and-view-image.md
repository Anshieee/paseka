# ADR-0184: Earlier owner images reach the model as labels and the `view_image` tool

Status: accepted
Date: 2026-12-15
Affects: crates/engine
Takes over: ADR-0085 (the last section).
Relates to: ADR-0085 (the owner's images reach the model as image blocks)

## Context

- ADR-0085 attaches the owner's images as pixels to the turn that brings them only. Later turns see
  the pointer `[Image attached at: <path>]` and nothing else, and the model has no way to look at an
  earlier image again: it asked the owner to send a screenshot once more, or answered about it from
  memory.
- The reference agent (`agent/image_routing.py`) behaves the same: it attaches an image natively
  to its own turn only and keeps no way back to it. Its `vision_analyze` asks an auxiliary model about
  an image, which is not in the port map.
- The owner-images eval (pasekahq/paseka-evals, `owner-images/run_tools.py`, 23 synthetic cases
  × 3 runs on the main route) compared four ways. Variant `B_label_tool` (this turn's images as pixels,
  every image labelled `[Image imgN …]`, earlier ones only through a `view_image(id)` tool) brought the
  "send the screenshot again" failures from 4 to 0 without a prompt change. Variant `C_tool_only`
  (no pixels at all, even this turn's) did worse and is not taken. The owner decided to take the tool
  alone as a hotfix and to leave the prompt wordings of that eval for later.

## Decision

1. Each request labels the owner's images in its copy of the history: every pointer line of a user
   message's text becomes `[Image imgN: …]`, one id per path in order of first appearance in the
   request. The turn's input, whose images the request attaches as before, says
   `[Image imgN: attached below; saved at <path>]`; every earlier one says
   `[Image imgN: sent by the owner earlier; not shown here, view_image("imgN") shows it; saved at <path>]`.
   The label keeps the path, so tools that take a path still reach the file (ADR-0085 decision 2).
   The journal keeps the pointers: labels exist only in the requests, and a compaction summarises the
   stored text, after which the ids are counted again over the compacted history.
2. A new tool `view_image(id)` for the owner's turns (registered with the built-in tools of
   `owner_turn::tools`), its description as in the eval. A C4G `tool_result` carries text only, so
   the tool answers `Image imgN is attached below.` and the agent puts the image block right after the
   step's results in the same user message, as the eval does. An unknown id is an error listing the
   known ids; a file that cannot be attached is an error with the reason.
3. That image block, like the turn's own images, is sent for the rest of the turn only: the turn keeps
   the results without it, so the journal does not grow by image bytes and later turns are not billed
   for them again; a later turn calls `view_image` again.
4. No prompt changes: the system prompt and the turn's notes stay as they are.

## Consequences

- One more tool in the owner's tool list (a few hundred tokens of definition) and one more model
  request in a turn that opens an earlier image.
- The prefix of the next turn's request changes at the message whose images were attached or shown,
  as it already did for the turn's own images (ADR-0085); the trace names it `context`.
- An id names an image only within the request's history: after a compaction the ids are counted
  again, so an id the assistant wrote before it may name another image.
- A difference from the reference agent, recorded here as rule 4 of the porting rules asks.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0085: The owner's images reach the model as image blocks

- Decision 1: C6 `SubmitTurnRequest.images` carries 1 to 10 absolute paths of local image files in
  arrival order.
- Decision 2: `paseka-tg` writes the prepared text, or, when there is none, the note `[The owner
  sent this image without a caption.]`, and then one `[Image attached at: <path>]` line per image,
  so tools that take a path still reach the file. The note is not the reference's question "What do
  you see in this image?": that made the model describe the image unasked instead of reading it in
  the conversation's context.
- Decision 3: the engine reads each file, at most 3.75 MiB raw, so that its base64 stays within the
  5 MiB a vendor takes per image, names its media type by signature (PNG, JPEG, GIF, WebP) and appends an
  `image` block after the turn's input in the copy each request of the turn sends. The journal
  keeps the prompt without the blocks: history does not grow by image bytes, and later turns are
  not billed for them again. An image it cannot attach becomes a text line in that copy that says
  so.
- Decision 4: a token estimate takes an image block at a flat 1500 tokens, not by the length of its
  base64.
- A model without vision gets the block too: the routes of the owner's assistant have vision. A
  text fallback per model, the reference's `image_input_mode`, can come later without a contract
  change.
