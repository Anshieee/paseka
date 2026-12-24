//! Stash level 1 in `paseka-tg` (ADR-0128), an owner-designed addition, not a port: `/secret`
//! makes a one-time form link and answers with a reply keyboard whose button opens the form
//! page; the page's `web_app_data` payload is opened here and stored; `/secrets` lists the names
//! and comments and `/secret_delete NAME` deletes one. Of all this only a system event naming a
//! saved or deleted secret and its comment reaches the engine, never a payload or a value, and a
//! log line never names a payload or a value. Saving the Cloudflare token also sets up the R2
//! backup target (ADR-0163) and deleting it deletes that target's entry.

use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use paseka_contracts::config::Language;
use paseka_stash::form::FormError;
use paseka_stash::{Forms, Invalid, Store, placeholder, r2};
use serde_json::{Value, json};

use crate::ingress::StashRequest;
use crate::locale;

/// The form page when `stash.form_url` is unset: `docs/stash/` of the repository on GitHub
/// Pages.
pub const DEFAULT_FORM_URL: &str = "https://pasekahq.github.io/paseka/stash/";

/// The fixed texts, one `key = text` line per key.
const EN: &str = include_str!("stash.en.txt");
/// The same in Russian (ADR-0155).
const RU: &str = include_str!("stash.ru.txt");

/// The stash keys of `paseka.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashSettings {
    /// The store's directory (`stash.dir`, else the default under the state home); `None` when
    /// neither the key nor `XDG_STATE_HOME` or `HOME` names one.
    pub dir: Option<PathBuf>,
    /// The form page (`stash.form_url`, else [`DEFAULT_FORM_URL`]).
    pub form_url: String,
}

/// What the owner gets back: a plain text and, for a button or its removal, a `reply_markup`;
/// and, after a secret was saved, replaced or deleted, the system event for the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The text, sent without a parse mode.
    pub text: String,
    /// The reply keyboard to show or remove.
    pub markup: Option<Value>,
    /// The prompt of an internal turn telling the assistant the secret's name and comment, never
    /// its value, so it knows of the secret without the owner retelling it.
    pub event: Option<String>,
}

/// The pending links and the store; it lives on the channel's loop thread.
#[derive(Debug)]
pub struct Stash {
    forms: Forms,
    store: Option<Store>,
    form_url: String,
    install: Option<Language>,
    language: Language,
}

impl Stash {
    /// The stash of `settings`, answering in the install language `install` when
    /// `engine.language` sets one, else in the owner's.
    pub fn new(settings: StashSettings, install: Option<Language>) -> Self {
        Self {
            forms: Forms::new(),
            store: settings.dir.map(Store::new),
            form_url: settings.form_url,
            install,
            language: install.unwrap_or(Language::En),
        }
    }

    /// Answers `request`, received at `now` from an owner whose Telegram client is in `owner`.
    pub fn answer(
        &mut self,
        request: &StashRequest,
        owner: Option<Language>,
        now: Instant,
    ) -> Reply {
        self.language = self.install.or(owner).unwrap_or(Language::En);
        let Some(store) = &self.store else {
            eprintln!("paseka-tg: stash: no directory (set stash.dir, XDG_STATE_HOME or HOME)");
            return self.text(Text::NoStore);
        };
        match request {
            StashRequest::New => self.link(now),
            StashRequest::List => match store.list() {
                Ok(entries) if entries.is_empty() => self.text(Text::Empty),
                Ok(entries) => {
                    let mut text = self.words(Text::ListHead).to_owned();
                    for entry in entries {
                        text.push_str("\n• ");
                        text.push_str(&entry.name);
                        if !entry.comment.is_empty() {
                            text.push_str(" — ");
                            text.push_str(&entry.comment);
                        }
                    }
                    plain(text)
                }
                Err(e) => self.store_failed(&e),
            },
            StashRequest::Delete(None) => self.text(Text::DeleteUsage),
            StashRequest::Delete(Some(name)) => match store.delete(name) {
                Ok(true) => {
                    eprintln!("paseka-tg: stash: secret {name} deleted");
                    if name == r2::TOKEN {
                        match store.delete(r2::ENTRY) {
                            Ok(true) => eprintln!("paseka-tg: stash: secret {} deleted", r2::ENTRY),
                            Ok(false) => {}
                            Err(e) => eprintln!("paseka-tg: stash: {}: {e}", r2::ENTRY),
                        }
                    }
                    Reply {
                        event: Some(self.named(Text::DeletedEvent, name)),
                        ..plain(self.named(Text::Deleted, name))
                    }
                }
                Ok(false) => plain(self.named(Text::NoSuch, name)),
                Err(e) => self.store_failed(&e),
            },
            StashRequest::Form(payload) => self.form(payload, now),
        }
    }

    fn link(&mut self, now: Instant) -> Reply {
        let link = match self.forms.create(now) {
            Ok(link) => link,
            Err(e) => {
                eprintln!("paseka-tg: stash: no link made: {e}");
                return self.text(Text::Failed);
            }
        };
        let url = link.url(&self.form_url, self.language_code());
        eprintln!(
            "paseka-tg: stash: form link made, {} pending",
            self.forms.pending(now)
        );
        Reply {
            text: self.words(Text::Link).to_owned(),
            markup: Some(json!({
                "keyboard": [[{"text": self.words(Text::Button), "web_app": {"url": url}}]],
                "one_time_keyboard": true,
                "resize_keyboard": true,
            })),
            event: None,
        }
    }

    fn form(&mut self, payload: &str, now: Instant) -> Reply {
        let removed = Some(json!({"remove_keyboard": true}));
        let filled = match self.forms.open(payload, now) {
            Ok(filled) => filled,
            Err(e) => {
                eprintln!("paseka-tg: stash: form refused: {e}");
                return Reply {
                    text: self.refused(e),
                    markup: removed,
                    event: None,
                };
            }
        };
        let Some(store) = &self.store else {
            return self.text(Text::NoStore);
        };
        let updated = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut event = None;
        let text = match store.put(&filled, updated) {
            Ok(replaced) => {
                let done = if replaced { "replaced" } else { "saved" };
                eprintln!("paseka-tg: stash: a secret {done}");
                let (head, said) = if replaced {
                    (Text::Replaced, Text::ReplacedEvent)
                } else {
                    (Text::Saved, Text::SavedEvent)
                };
                let mut comment = if filled.comment.is_empty() {
                    String::new()
                } else {
                    let comment = self
                        .words(Text::EventComment)
                        .replace("{comment}", &filled.comment);
                    format!(" {comment}")
                };
                let mut answer = format!(
                    "{} {}",
                    self.named(head, &filled.name),
                    self.words(Text::Use)
                        .replace("{placeholder}", &placeholder(&filled.name))
                );
                if filled.name == r2::TOKEN {
                    let line = super::r2::set_up(store, &filled.value, updated).line(self.language);
                    comment = format!("{comment}; {line}");
                    answer = format!("{answer}\n{line}");
                }
                event = Some(format!(
                    "{}{comment}{}",
                    self.named(said, &filled.name),
                    self.words(Text::EventUse)
                        .replace("{placeholder}", &placeholder(&filled.name))
                ));
                answer
            }
            Err(e) => {
                eprintln!("paseka-tg: stash: a secret not stored: {e}");
                self.words(Text::Failed).to_owned()
            }
        };
        Reply {
            text,
            markup: removed,
            event,
        }
    }

    fn store_failed(&self, e: &paseka_stash::StoreError) -> Reply {
        eprintln!("paseka-tg: stash: {e}");
        self.text(Text::Failed)
    }

    fn refused(&self, e: FormError) -> String {
        let reason = match e {
            FormError::UnknownLink | FormError::Expired => Text::Stale,
            FormError::Invalid(Invalid::Name) => Text::BadName,
            FormError::Invalid(Invalid::Comment) => Text::BadComment,
            FormError::Invalid(Invalid::Value) => Text::BadValue,
            FormError::TooLarge => Text::TooLarge,
            FormError::Random | FormError::Malformed | FormError::Undecryptable => Text::Damaged,
        };
        format!("{} {}", self.words(reason), self.words(Text::Again))
    }

    fn language_code(&self) -> &'static str {
        match self.language {
            Language::Ru => "ru",
            Language::En => "en",
        }
    }

    fn text(&self, text: Text) -> Reply {
        plain(self.words(text).to_owned())
    }

    fn named(&self, text: Text, name: &str) -> String {
        self.words(text).replace("{name}", name)
    }

    fn words(&self, text: Text) -> &'static str {
        locale::words(EN, RU, self.language, text.key())
    }
}

fn plain(text: String) -> Reply {
    Reply {
        text,
        markup: None,
        event: None,
    }
}

/// The fixed texts of the stash, a line each of `stash.en.txt` and `stash.ru.txt`.
#[derive(Debug, Clone, Copy)]
enum Text {
    Link,
    Button,
    Saved,
    Replaced,
    Use,
    Stale,
    Damaged,
    TooLarge,
    BadName,
    BadComment,
    BadValue,
    Again,
    Empty,
    ListHead,
    DeleteUsage,
    Deleted,
    NoSuch,
    Failed,
    NoStore,
    SavedEvent,
    ReplacedEvent,
    DeletedEvent,
    EventComment,
    EventUse,
}

impl Text {
    /// The key of its line in the locale files.
    fn key(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Button => "button",
            Self::Saved => "saved",
            Self::Replaced => "replaced",
            Self::Use => "use",
            Self::Stale => "stale",
            Self::Damaged => "damaged",
            Self::TooLarge => "too_large",
            Self::BadName => "bad_name",
            Self::BadComment => "bad_comment",
            Self::BadValue => "bad_value",
            Self::Again => "again",
            Self::Empty => "empty",
            Self::ListHead => "list_head",
            Self::DeleteUsage => "delete_usage",
            Self::Deleted => "deleted",
            Self::NoSuch => "no_such",
            Self::Failed => "failed",
            Self::NoStore => "no_store",
            Self::SavedEvent => "saved_event",
            Self::ReplacedEvent => "replaced_event",
            Self::DeletedEvent => "deleted_event",
            Self::EventComment => "event_comment",
            Self::EventUse => "event_use",
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use paseka_stash::form::{Secret, seal};

    const VALUE: &str = "canary-stash-value-91c4";

    fn stash(name: &str, install: Option<Language>) -> (Stash, PathBuf) {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = StashSettings {
            dir: Some(dir.clone()),
            form_url: DEFAULT_FORM_URL.to_owned(),
        };
        (Stash::new(settings, install), dir)
    }

    fn query(reply: &Reply, key: &str) -> String {
        let url = reply.markup.as_ref().unwrap()["keyboard"][0][0]["web_app"]["url"]
            .as_str()
            .unwrap()
            .to_owned();
        let (_, query) = url.split_once('?').unwrap();
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{key}=")))
            .unwrap()
            .to_owned()
    }

    #[test]
    fn a_saved_secret_gives_the_engine_its_name_and_comment_never_its_value() {
        let (mut stash, dir) = stash("paseka-tg-stash-event", None);
        let now = Instant::now();
        let link = stash.answer(&StashRequest::New, None, now);
        assert_eq!(link.event, None);
        let payload = seal(
            &query(&link, "t"),
            &query(&link, "k"),
            "gh",
            "CI pushes",
            VALUE,
        )
        .unwrap();
        let saved = stash.answer(&StashRequest::Form(payload.clone()), None, now);
        assert!(saved.text.contains("«gh» saved"), "{}", saved.text);
        let event = saved.event.unwrap();
        assert!(
            event.starts_with("[System event, not the owner's message"),
            "{event}"
        );
        assert!(event.contains("saved the secret «gh»"), "{event}");
        assert!(event.contains("«CI pushes»"), "{event}");
        assert!(event.contains("{{secret:gh}}"), "{event}");
        assert!(!event.contains(VALUE), "{event}");

        // A refused payload and the list say nothing to the engine.
        let refused = stash.answer(&StashRequest::Form(payload), None, now);
        assert_eq!(refused.event, None);
        assert_eq!(stash.answer(&StashRequest::List, None, now).event, None);

        let deleted = stash.answer(&StashRequest::Delete(Some("gh".to_owned())), None, now);
        let event = deleted.event.unwrap();
        assert!(event.contains("deleted the secret «gh»"), "{event}");
        let missing = stash.answer(&StashRequest::Delete(Some("gh".to_owned())), None, now);
        assert_eq!(missing.event, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn both_locale_files_have_the_same_keys() {
        let keys = |text: &'static str| -> Vec<&str> {
            text.lines()
                .filter_map(|line| line.split_once(" = "))
                .map(|(key, _)| key)
                .collect()
        };
        assert_eq!(keys(EN), keys(RU));
        for text in [Text::Link, Text::Use, Text::DeletedEvent, Text::EventUse] {
            assert!(keys(EN).contains(&text.key()), "{text:?}");
        }
    }

    #[test]
    fn the_install_language_wins_and_without_it_the_owners_language_is_used() {
        let now = Instant::now();
        let (mut owner, dir) = stash("paseka-tg-stash-owner", None);
        let secret = Secret {
            name: "gh".to_owned(),
            comment: String::new(),
            value: VALUE.to_owned(),
        };
        Store::new(dir.clone()).put(&secret, 1).unwrap();
        let reply = owner.answer(&StashRequest::List, Some(Language::Ru), now);
        assert!(
            reply
                .text
                .starts_with(locale::words(EN, RU, Language::Ru, "list_head")),
            "{}",
            reply.text
        );
        let reply = owner.answer(&StashRequest::List, None, now);
        assert!(reply.text.starts_with("Secrets"), "{}", reply.text);
        let reply = owner.answer(
            &StashRequest::Delete(Some("gh".to_owned())),
            Some(Language::Ru),
            now,
        );
        let ru = |key| locale::words(EN, RU, Language::Ru, key).replace("{name}", "gh");
        assert_eq!(reply.text, ru("deleted"));
        assert_eq!(reply.event, Some(ru("deleted_event")));
        std::fs::remove_dir_all(dir).unwrap();

        let (mut install, dir) = stash("paseka-tg-stash-install", Some(Language::En));
        let reply = install.answer(&StashRequest::List, Some(Language::Ru), now);
        assert!(reply.text.starts_with("No secrets"), "{}", reply.text);
        let _ = std::fs::remove_dir_all(dir);
    }
}
