//! Telegram ingress (`paseka_channels::ingress::Update`): one update of `getUpdates` as arbitrary
//! bytes into `Update::from_slice`, then the accessors the ingress calls on it. `Ok` or `Err`,
//! never a panic; read through a JSON value (`Update::from_value`, the elements of a `getUpdates`
//! result) it is the same update.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_channels::ingress::{Update, UpdateKind};

fuzz_target!(|data: &[u8]| {
    let Ok(update) = Update::from_slice(data) else { return };
    // A string in a field the update ignores is not checked for lone surrogates, so the bytes
    // may be an update and still no JSON value: compared only when both read.
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(data)
        && let Ok(again) = Update::from_value(value)
    {
        assert_eq!(again, update, "from_slice and from_value agree");
    }
    match update.kind() {
        Some(UpdateKind::Message { message, .. }) => {
            let _ = message.chat.full_name();
            if let Some(user) = &message.from_user {
                let _ = user.full_name();
            }
        }
        Some(UpdateKind::Reaction(reaction)) => {
            let _ = reaction.chat.full_name();
            if let Some(user) = &reaction.user {
                let _ = user.full_name();
            }
        }
        Some(UpdateKind::Callback(query)) => {
            let _ = query.from_user.full_name();
        }
        None => {}
    }
});
