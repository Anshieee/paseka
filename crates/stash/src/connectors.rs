//! The connector registry (ADR-0159 section 6): each external service the owner reaches with a
//! credential from this stash, the secret names that hold it, the hosts it may reach, the
//! capabilities it gives and the one cheap call that tells whether the credential works.

/// What a connector gives (ADR-0159 section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Typed tools for the agent's turns.
    Tools,
    /// A scheduled pull of raw items into the archive (C11).
    Source,
    /// A target for backups or files.
    Storage,
    /// A model-free service the core uses.
    Service,
}

/// How a connector's check tells whether its credential works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// One call that sends the first secret in a header.
    Header(Header),
    /// An OAuth 2.0 refresh with the client of the first secret and the grant of the second.
    OAuth(OAuth),
}

/// The cheap call of a header check: `method` of `path` on its first host over HTTPS, with
/// `body`, the media type `accept` and its first secret in the header `header` after `prefix`; a
/// 2xx answer passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// What the call is, in the owner's words.
    pub what: &'static str,
    /// The HTTP method.
    pub method: &'static str,
    /// The path and query.
    pub path: &'static str,
    /// The header that carries the secret.
    pub header: &'static str,
    /// The text before the secret in that header.
    pub prefix: &'static str,
    /// The JSON body, sent as `application/json`; empty for none.
    pub body: &'static str,
    /// The `Accept` header.
    pub accept: &'static str,
    /// The check of a token an account owns, for a service whose tokens a user or an account may
    /// own; `None` when only `path` checks a token.
    pub account: Option<&'static AccountTokens>,
}

/// How a header check tells a token an account owns from one a user owns, and checks the former:
/// the account list at `accounts`, then the verification at `path`, the id and `suffix` of the
/// one account it lists.
///
/// A token starting with `account_prefix` takes only that path, one starting with `user_prefix`
/// only the header check's own path; a token with neither prefix (made before the service
/// prefixed its tokens) tries the user path first and, when that refuses it with a 4xx other
/// than 429, the account path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountTokens {
    /// The prefix of a token an account owns.
    pub account_prefix: &'static str,
    /// The prefix of a token a user owns.
    pub user_prefix: &'static str,
    /// The path and query of the account list, `GET` with the token; its JSON answer lists the
    /// accounts under `result[].id`.
    pub accounts: &'static str,
    /// The `GET` path of an account's verification: this prefix, the account's id and `suffix`.
    pub path: &'static str,
    /// What follows the account's id in that path.
    pub suffix: &'static str,
}

/// Which token a check with [`AccountTokens`] holds, by its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenOwner {
    /// A user's token: only the user path.
    User,
    /// An account's token: only the account path.
    Account,
    /// No known prefix: the user path, then the account path.
    Either,
}

impl AccountTokens {
    /// Which token `token` is, by its prefix.
    pub fn owner(&self, token: &str) -> TokenOwner {
        if token.starts_with(self.account_prefix) {
            TokenOwner::Account
        } else if token.starts_with(self.user_prefix) {
            TokenOwner::User
        } else {
            TokenOwner::Either
        }
    }

    /// The verification path of the account `account_id`.
    pub fn path_of(&self, account_id: &str) -> String {
        format!("{}{account_id}{}", self.path, self.suffix)
    }
}

/// An OAuth 2.0 connector of a Web application client: the owner consents on `authorize` in the
/// browser, the code is exchanged at `token_path` of the first host, and the check refreshes the
/// grant there; a 2xx refresh passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OAuth {
    /// What the refresh is, in the owner's words.
    pub what: &'static str,
    /// The consent page, opened by the owner's browser.
    pub authorize: &'static str,
    /// The token endpoint's path on the first host.
    pub token_path: &'static str,
    /// The stash name of the grant paseka writes: the refresh token and the granted scopes.
    pub grant: &'static str,
    /// Its services, one scope each, in the order the settings show them.
    pub services: &'static [Service],
    /// The Russian titles of its services, one `name = title` line each (ADR-0155).
    pub titles_ru: &'static str,
    /// What the owner sends with /secret under its client's name, as a refused one's todo says.
    pub credential: &'static str,
}

/// One service of an OAuth connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    /// Its name, as the settings key it.
    pub name: &'static str,
    /// Its title in English.
    pub title_en: &'static str,
    /// The scope that grants it.
    pub scope: &'static str,
    /// Every call its adapter may make with the grant; the broker sends no other (ADR-0191).
    pub operations: &'static [Operation],
}

/// What an operation does, which decides the callers that may make it (ADR-0191).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// Reads the owner's data.
    Read,
    /// Writes the owner's own data: a draft, a label, an event of the owner's calendar.
    WriteSelf,
    /// Acts outside the owner's data: mail to people, money, deletion.
    ActExternal,
}

/// One call of a service: `method` to `host` (port 443) on a path that matches `path`, in which
/// a `{id}` segment stands for one segment of ASCII letters, digits, `-` and `_`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operation {
    /// Its name, unique in its connector, which a plugin's manifest names.
    pub name: &'static str,
    /// What it does.
    pub tag: Tag,
    /// The HTTP method.
    pub method: &'static str,
    /// The host, without the port.
    pub host: &'static str,
    /// The path pattern, without a query.
    pub path: &'static str,
}

/// The Gmail API's host.
const GMAIL: &str = "gmail.googleapis.com";

/// Gmail's operations: the reads of `paseka-connector-gmail`, and the label list and the writes
/// the assistant's tools and an approved plugin make (ADR-0194).
const GMAIL_OPERATIONS: &[Operation] = &[
    Operation {
        name: "gmail.messages.list",
        tag: Tag::Read,
        method: "GET",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages",
    },
    Operation {
        name: "gmail.messages.get",
        tag: Tag::Read,
        method: "GET",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages/{id}",
    },
    Operation {
        name: "gmail.labels.list",
        tag: Tag::Read,
        method: "GET",
        host: GMAIL,
        path: "/gmail/v1/users/me/labels",
    },
    Operation {
        name: "gmail.messages.modify",
        tag: Tag::WriteSelf,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages/{id}/modify",
    },
    Operation {
        name: "gmail.drafts.create",
        tag: Tag::WriteSelf,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/drafts",
    },
    Operation {
        name: "gmail.labels.create",
        tag: Tag::WriteSelf,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/labels",
    },
    Operation {
        name: "gmail.messages.send",
        tag: Tag::ActExternal,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages/send",
    },
    Operation {
        name: "gmail.drafts.send",
        tag: Tag::ActExternal,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/drafts/send",
    },
    Operation {
        name: "gmail.messages.trash",
        tag: Tag::ActExternal,
        method: "POST",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages/{id}/trash",
    },
    Operation {
        name: "gmail.messages.delete",
        tag: Tag::ActExternal,
        method: "DELETE",
        host: GMAIL,
        path: "/gmail/v1/users/me/messages/{id}",
    },
    Operation {
        name: "gmail.labels.delete",
        tag: Tag::ActExternal,
        method: "DELETE",
        host: GMAIL,
        path: "/gmail/v1/users/me/labels/{id}",
    },
];

/// The Calendar API's host.
const CALENDAR: &str = "www.googleapis.com";

/// Calendar's operations on the owner's primary calendar: the reads of
/// `paseka-connector-calendar` and the writes an adapter of it may need, none of which is
/// implemented. A call matches the first operation of its route; ADR-0191 section 13 says how a
/// write's attendees and notifications pick its tag.
const CALENDAR_OPERATIONS: &[Operation] = &[
    Operation {
        name: "calendar.calendarList.list",
        tag: Tag::Read,
        method: "GET",
        host: CALENDAR,
        path: "/calendar/v3/users/me/calendarList",
    },
    Operation {
        name: "calendar.events.list",
        tag: Tag::Read,
        method: "GET",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events",
    },
    Operation {
        name: "calendar.events.get",
        tag: Tag::Read,
        method: "GET",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events/{id}",
    },
    Operation {
        name: "calendar.events.insert",
        tag: Tag::WriteSelf,
        method: "POST",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events",
    },
    Operation {
        name: "calendar.events.patch",
        tag: Tag::WriteSelf,
        method: "PATCH",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events/{id}",
    },
    Operation {
        name: "calendar.events.invite",
        tag: Tag::ActExternal,
        method: "POST",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events",
    },
    Operation {
        name: "calendar.events.notify",
        tag: Tag::ActExternal,
        method: "PATCH",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events/{id}",
    },
    Operation {
        name: "calendar.events.move",
        tag: Tag::ActExternal,
        method: "POST",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events/{id}/move",
    },
    Operation {
        name: "calendar.events.delete",
        tag: Tag::ActExternal,
        method: "DELETE",
        host: CALENDAR,
        path: "/calendar/v3/calendars/primary/events/{id}",
    },
];

impl OAuth {
    /// The title of `service` in `lang`: its Russian title for `ru`, else its English one.
    pub fn title(&self, service: &Service, lang: &str) -> &'static str {
        match lang {
            "ru" => self.title_ru(service.name).unwrap_or(service.title_en),
            _ => service.title_en,
        }
    }

    /// The Russian title of the service `name`: its `name = title` line of `titles_ru`.
    fn title_ru(&self, name: &str) -> Option<&'static str> {
        self.titles_ru
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = "))
    }
}

/// How the owner gets a connector's credential: one step per line of `en` and of `ru`, and the
/// links of each step in step order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guide {
    /// The steps in English.
    pub en: &'static str,
    /// The steps in Russian.
    pub ru: &'static str,
    /// The `https://` links of each step.
    pub links: &'static [&'static [&'static str]],
}

/// One step of a guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// What the owner does.
    pub text: &'static str,
    /// The pages the step opens.
    pub links: &'static [&'static str],
}

impl Guide {
    /// The steps in `lang`, Russian for `ru` and English otherwise.
    pub fn steps(&self, lang: &str) -> impl Iterator<Item = Step> {
        let text = if lang == "ru" { self.ru } else { self.en };
        text.lines()
            .zip(self.links)
            .map(|(text, links)| Step { text, links })
    }
}

/// One connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connector {
    /// Its name, as `paseka doctor` and the settings show it.
    pub name: &'static str,
    /// Its title in English.
    pub title_en: &'static str,
    /// Its title in Russian.
    pub title_ru: &'static str,
    /// What it gives.
    pub capabilities: &'static [Capability],
    /// The stash names of its credential; the first is the one a header check sends or an OAuth
    /// connector's client.
    pub secrets: &'static [&'static str],
    /// The `host:port` entries it may reach; the check calls the first.
    pub hosts: &'static [&'static str],
    /// Its check.
    pub check: Check,
    /// How the owner gets its credential, when the settings explain it.
    pub guide: Option<Guide>,
}

impl Connector {
    /// The first secret: the one a header check sends, or an OAuth connector's client.
    pub fn secret(&self) -> &'static str {
        self.secrets[0]
    }

    /// The host the check calls, without the HTTPS port; an OAuth connector's token endpoint.
    pub fn host(&self) -> &'static str {
        let host = self.hosts[0];
        host.strip_suffix(":443").unwrap_or(host)
    }
}

/// Every connector, in the order `paseka doctor` prints them.
pub const CONNECTORS: &[Connector] = &[
    Connector {
        name: "garmin",
        title_en: "Garmin",
        title_ru: "Garmin",
        capabilities: &[Capability::Source],
        secrets: &["GARMIN_API_KEY"],
        hosts: &["personal.connectapi.garmin.com:443"],
        check: Check::Header(Header {
            what: "the key-for-token exchange",
            method: "POST",
            path: "/personalapitoken-service/personal-api/personal-api-key/token",
            header: "Authorization",
            prefix: "ApiKey ",
            body: "",
            accept: "*/*",
            account: None,
        }),
        guide: None,
    },
    Connector {
        name: "exa",
        title_en: "Exa",
        title_ru: "Exa",
        capabilities: &[Capability::Tools],
        secrets: &["EXA_API_KEY"],
        hosts: &["api.exa.ai:443"],
        // No text, highlights or summary asked: the cheapest priced call Exa offers.
        check: Check::Header(Header {
            what: "the contents call of one page",
            method: "POST",
            path: "/contents",
            header: "x-api-key",
            prefix: "",
            body: r#"{"urls":["https://exa.ai"]}"#,
            accept: "*/*",
            account: None,
        }),
        guide: None,
    },
    Connector {
        name: "groq",
        title_en: "Groq",
        title_ru: "Groq",
        capabilities: &[Capability::Service],
        secrets: &["GROQ_API_KEY"],
        hosts: &["api.groq.com:443"],
        check: Check::Header(Header {
            what: "the model list",
            method: "GET",
            path: "/openai/v1/models",
            header: "Authorization",
            prefix: "Bearer ",
            body: "",
            accept: "*/*",
            account: None,
        }),
        guide: None,
    },
    Connector {
        name: "github",
        title_en: "GitHub",
        title_ru: "GitHub",
        capabilities: &[Capability::Tools],
        secrets: &["GITHUB_TOKEN"],
        hosts: &["api.github.com:443"],
        // Both a fine-grained and a classic token may read their own user; GitHub refuses a call
        // without a User-Agent and names its own media type for `Accept`.
        check: Check::Header(Header {
            what: "the signed-in user",
            method: "GET",
            path: "/user",
            header: "Authorization",
            prefix: "Bearer ",
            body: "",
            accept: "application/vnd.github+json",
            account: None,
        }),
        guide: Some(Guide {
            en: include_str!("guides/github.en.txt"),
            ru: include_str!("guides/github.ru.txt"),
            links: &[
                &[],
                &["https://github.com/settings/personal-access-tokens/new"],
                &["https://github.com/settings/tokens/new"],
                &[],
                &[],
                &[],
            ],
        }),
    },
    Connector {
        name: "cloudflare",
        title_en: "Cloudflare",
        title_ru: "Cloudflare",
        capabilities: &[Capability::Tools],
        secrets: &["CLOUDFLARE_API_TOKEN"],
        hosts: &["api.cloudflare.com:443"],
        // Any API token may verify itself, whatever it grants: a user's token (`cfut_`) at the user
        // path, an account's token (`cfat_`, Manage Account -> API Tokens) only at its account's
        // path, which needs the account id from the account list. An older token without a
        // prefix tries both.
        check: Check::Header(Header {
            what: "the token verification",
            method: "GET",
            path: "/client/v4/user/tokens/verify",
            header: "Authorization",
            prefix: "Bearer ",
            body: "",
            accept: "application/json",
            account: Some(&AccountTokens {
                account_prefix: "cfat_",
                user_prefix: "cfut_",
                accounts: "/client/v4/accounts?per_page=50",
                path: "/client/v4/accounts/",
                suffix: "/tokens/verify",
            }),
        }),
        guide: Some(Guide {
            en: include_str!("guides/cloudflare.en.txt"),
            ru: include_str!("guides/cloudflare.ru.txt"),
            links: &[
                &["https://dash.cloudflare.com/?to=/:account/api-tokens"],
                &[],
                &[],
                &[],
                &[],
                &[],
            ],
        }),
    },
    Connector {
        name: "google",
        title_en: "Google",
        title_ru: "Google",
        capabilities: &[Capability::Tools],
        secrets: &["GOOGLE_OAUTH_CLIENT", "GOOGLE_OAUTH_TOKEN"],
        hosts: &["oauth2.googleapis.com:443", "accounts.google.com:443"],
        check: Check::OAuth(OAuth {
            what: "the token refresh",
            authorize: "https://accounts.google.com/o/oauth2/v2/auth",
            token_path: "/token",
            grant: "GOOGLE_OAUTH_TOKEN",
            services: &[
                Service {
                    name: "gmail",
                    title_en: "Gmail",
                    scope: "https://www.googleapis.com/auth/gmail.modify",
                    operations: GMAIL_OPERATIONS,
                },
                Service {
                    name: "calendar",
                    title_en: "Calendar",
                    scope: "https://www.googleapis.com/auth/calendar",
                    operations: CALENDAR_OPERATIONS,
                },
                Service {
                    name: "drive",
                    title_en: "Drive",
                    scope: "https://www.googleapis.com/auth/drive",
                    operations: &[],
                },
                Service {
                    name: "sheets",
                    title_en: "Sheets",
                    scope: "https://www.googleapis.com/auth/spreadsheets",
                    operations: &[],
                },
                Service {
                    name: "docs",
                    title_en: "Docs",
                    scope: "https://www.googleapis.com/auth/documents",
                    operations: &[],
                },
                Service {
                    name: "contacts",
                    title_en: "Contacts",
                    scope: "https://www.googleapis.com/auth/contacts",
                    operations: &[],
                },
                Service {
                    name: "tasks",
                    title_en: "Tasks",
                    scope: "https://www.googleapis.com/auth/tasks",
                    operations: &[],
                },
            ],
            titles_ru: include_str!("guides/google-services.ru.txt"),
            credential: "the JSON of a Web application OAuth client from Google Cloud Console",
        }),
        // The dashboard draws `{redirect_uri}` as the entry's redirect URI with a copy button.
        guide: Some(Guide {
            en: include_str!("guides/google.en.txt"),
            ru: include_str!("guides/google.ru.txt"),
            links: &[
                &["https://console.cloud.google.com/projectcreate"],
                &["https://console.cloud.google.com/apis/library/browse?filter=category:gsuite"],
                &["https://console.developers.google.com/auth/branding"],
                &["https://console.developers.google.com/auth/audience"],
                &["https://console.developers.google.com/auth/scopes"],
                &["https://console.developers.google.com/auth/clients"],
                &[],
                &[],
            ],
        }),
    },
];

/// The connector named `name`.
pub fn find(name: &str) -> Option<&'static Connector> {
    CONNECTORS.iter().find(|c| c.name == name)
}

/// The exit status of `paseka-tg connector NAME` when the stash lacks the secret its check sends:
/// the connector is not connected.
pub const NOT_CONNECTED_EXIT: u8 = 4;

/// The exit status of `paseka-tg connector NAME` when the service did not answer usably, with
/// HTTP 429, a 5xx or a transport error: a later check may pass with the same secret.
pub const UNAVAILABLE_EXIT: u8 = 5;

/// The exit status of `paseka-tg connector NAME` when it cannot use the stash settings of its
/// config.
pub const CONFIG_EXIT: u8 = 3;

/// The exit status of `paseka-tg connector NAME` when the service refused an OAuth connector's
/// stored grant: the owner consents again.
pub const UNGRANTED_EXIT: u8 = 6;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cloudflare_token_is_told_by_its_prefix() {
        let Check::Header(Header {
            account: Some(tokens),
            ..
        }) = find("cloudflare").unwrap().check
        else {
            panic!("cloudflare checks account tokens");
        };
        assert_eq!(tokens.owner("cfat_synthetic0000"), TokenOwner::Account);
        assert_eq!(tokens.owner("cfut_synthetic0000"), TokenOwner::User);
        assert_eq!(tokens.owner("synthetic0000"), TokenOwner::Either);
        assert_eq!(
            tokens.path_of("0123abcd"),
            "/client/v4/accounts/0123abcd/tokens/verify"
        );
    }

    #[test]
    fn every_service_of_an_oauth_connector_has_its_russian_title() {
        for connector in CONNECTORS {
            if let Check::OAuth(oauth) = connector.check {
                for service in oauth.services {
                    assert!(oauth.title_ru(service.name).is_some(), "{}", service.name);
                }
            }
        }
    }

    #[test]
    fn a_service_title_is_russian_only_for_ru_and_english_without_a_translation() {
        let service = |name, title_en| Service {
            name,
            title_en,
            scope: "https://example.invalid/scope",
            operations: &[],
        };
        let oauth = OAuth {
            what: "the token refresh",
            authorize: "https://example.invalid/auth",
            token_path: "/token",
            grant: "EXAMPLE_TOKEN",
            services: &[],
            titles_ru: "mailbox = Yaschik\nmail = Pochta\n",
            credential: "a client",
        };
        let (mail, mailbox) = (service("mail", "Mail"), service("mailbox", "Mailbox"));
        assert_eq!(oauth.title(&mail, "ru"), "Pochta");
        assert_eq!(oauth.title(&mailbox, "ru"), "Yaschik");
        assert_eq!(oauth.title(&mail, "en"), "Mail");
        assert_eq!(oauth.title(&service("maps", "Maps"), "ru"), "Maps");
    }

    #[test]
    fn a_guide_gives_the_steps_of_the_asked_language_and_english_for_any_other() {
        let guide = Guide {
            en: "open\nsave",
            ru: "otkryt\nsohranit",
            links: &[&["https://example.invalid/"], &[]],
        };
        let texts = |lang| guide.steps(lang).map(|s| s.text).collect::<Vec<_>>();
        assert_eq!(texts("ru"), ["otkryt", "sohranit"]);
        assert_eq!(texts("en"), ["open", "save"]);
        assert_eq!(texts("de"), ["open", "save"]);
    }

    #[test]
    fn a_connector_checks_its_first_secret_at_its_first_host_without_the_https_port() {
        let connector = Connector {
            secrets: &["FIRST_KEY", "SECOND_KEY"],
            hosts: &["api.example.invalid:443", "other.example.invalid:443"],
            ..*find("github").unwrap()
        };
        assert_eq!(connector.secret(), "FIRST_KEY");
        assert_eq!(connector.host(), "api.example.invalid");
        let other_port = Connector {
            hosts: &["api.example.invalid:8443"],
            ..connector
        };
        assert_eq!(other_port.host(), "api.example.invalid:8443");
    }
}
