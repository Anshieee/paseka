//! The `paseka-tg` daemon: settings from `paseka.toml`, the channel's lifecycle, the delivery to
//! the owner (ADR-0032) with the files of final replies (ADR-0052) and the owner's inbox turns
//! (ADR-0036), and the owner's stash of secrets (ADR-0128).

mod channel;
mod dashboard;
mod feedback;
mod follow;
mod guest_gate;
mod inbox;
mod link;
mod locale;
mod media;
mod outbound;
mod provider;
pub(crate) mod r2;
mod sent;
mod settings;
mod signals;
mod stash;

pub use channel::{Channel, Dispatch, RunError};
pub use follow::{EMPTY_ANSWER, QUOTA_RESET_RU, QUOTA_RU};
pub use guest_gate::{
    Failure, GATE_TIMEOUT, GateWorker, GuestGate, GuestGateConfig, Route, Verdict, route,
};
pub use inbox::Inbox;
pub use link::{Counts, Hold, Link, spawn_vital};
pub use outbound::{Closed, Outbound, Outbox};
pub use provider::FailureReply;
pub use sent::SentTexts;
pub use settings::{AlertSettings, Settings, SettingsError, Transport, load_bot, load_stash};
pub use signals::{refusal_line, switch_line};
pub use stash::{DEFAULT_FORM_URL, Reply, Stash, StashSettings};
