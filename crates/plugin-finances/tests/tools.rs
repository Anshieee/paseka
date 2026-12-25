//! The finances program on a scratch store with the package of this repository (ADR-0142,
//! ADR-0144): a chat record with its category and the month's totals, a question instead of a
//! guess, deposits and debts as balances, duplicates, rates, corrections, categories and the
//! views the tab draws. Fictional data only.

#![allow(missing_docs, clippy::unwrap_used, clippy::too_many_lines)]

use std::path::{Path, PathBuf};

use paseka_contracts::generated::c12::{
    Context, ContextLang, DatedValue, Op, RefusalCode, Request, RequestFace, RequestType, Response,
};
use paseka_plugin_finances::{handle, time};
use serde_json::{Map, Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("paseka-finances-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/finances")
}

/// 2026-01-15 09:00 UTC.
fn now() -> u64 {
    u64::try_from(time::days_from_civil(2026, 1, 15) * 86_400 + 9 * 3600).unwrap()
}

struct Store {
    dir: Scratch,
    lang: ContextLang,
    settings: Map<String, Value>,
    day: String,
    now: u64,
}

impl Store {
    fn new(tag: &str) -> Self {
        Self::with_lang(tag, ContextLang::Ru)
    }

    fn with_lang(tag: &str, lang: ContextLang) -> Self {
        let store = Self {
            dir: Scratch::new(tag),
            lang,
            settings: Map::new(),
            day: "2026-01-15".to_owned(),
            now: now(),
        };
        assert!(store.op(Op::Migrate).ok, "migrate");
        assert!(store.op(Op::Seed).ok, "seed");
        store
    }

    fn request(&self, op: Op, tool: Option<&str>, args: Value) -> Request {
        Request {
            r#type: RequestType::Request,
            id: "test".to_owned(),
            op,
            tool: tool.map(str::to_owned),
            args: match args {
                Value::Object(map) => Some(map),
                _ => None,
            },
            context: Context {
                day: self.day.clone(),
                now: self.now,
                tz: "Etc/UTC".to_owned(),
                utc_offset: 0,
                day_start: "02:00".to_owned(),
                lang: self.lang,
            },
            package: package().display().to_string(),
            store: self.dir.0.display().to_string(),
            settings: self.settings.clone(),
            dated: None,
            face: RequestFace::Agent,
            event: None,
            on_behalf_of: None,
            may_call: true,
            broker: None,
            secrets: None,
            subscribed: None,
        }
    }

    fn op(&self, op: Op) -> Response {
        handle(&self.request(op, None, json!({})))
    }

    fn call(&self, tool: &str, args: Value) -> Response {
        handle(&self.request(Op::Call, Some(tool), args))
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let r = self.call(tool, args);
        assert!(r.ok, "{tool}: {:?}", r.refusal);
        r.result.unwrap()
    }

    fn refused(&self, tool: &str, args: Value) -> (RefusalCode, String) {
        let r = self.call(tool, args);
        assert!(!r.ok, "{tool} was accepted: {:?}", r.result);
        let refusal = r.refusal.unwrap();
        (refusal.code, refusal.message)
    }

    /// The clock at 10:00 UTC of `day`.
    fn on(&mut self, day: &str) {
        let days = time::parse_date(day).unwrap();
        day.clone_into(&mut self.day);
        self.now = u64::try_from(days * 86_400 + 10 * 3600).unwrap();
    }

    fn count(&self, sql: &str) -> i64 {
        let conn = rusqlite::Connection::open(self.dir.0.join("store.sqlite")).unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

fn value(v: &Value, path: &str) -> Value {
    v.pointer(path).cloned().unwrap_or(Value::Null)
}

fn taxi() -> Value {
    json!({"words": "такси 12 евро", "amount": "12", "currency": "EUR", "category": "такси", "what": "такси"})
}

#[test]
fn migrate_is_forward_and_the_categories_are_seeded_once_in_the_language() {
    let store = Store::new("migrate");
    assert_eq!(
        store.op(Op::Migrate).result,
        Some(json!({"from": 2, "to": 2}))
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM salary_ask"), 0);
    assert_eq!(store.count("SELECT COUNT(*) FROM category"), 12);
    assert_eq!(
        store.op(Op::Seed).result,
        Some(json!({"categories_added": 0}))
    );
    let list = store.ok("finances_category", json!({}));
    assert_eq!(value(&list, "/categories/0/kind"), json!("expense"));
    assert!(list.to_string().contains("\"транспорт\""), "{list}");
    let en = Store::with_lang("migrate-en", ContextLang::En);
    let list = en.ok("finances_category", json!({}));
    assert!(list.to_string().contains("\"transport\""), "{list}");
}

#[test]
fn taxi_12_euro_is_a_record_with_its_category_and_the_month_totals() {
    let store = Store::new("taxi");
    let r = store.call("finances_log", taxi());
    assert!(r.ok, "{:?}", r.refusal);
    assert!(r.events.is_none(), "{:?}", r.events);
    let logged = r.result.unwrap();
    assert_eq!(value(&logged, "/logged/category"), json!("транспорт"));
    assert_eq!(value(&logged, "/logged/kind"), json!("expense"));
    assert_eq!(value(&logged, "/logged/amount"), json!("12.00"));
    assert_eq!(value(&logged, "/logged/amount_minor"), json!(1200));
    assert_eq!(value(&logged, "/logged/currency"), json!("EUR"));
    assert_eq!(value(&logged, "/logged/words"), json!("такси 12 евро"));
    assert_eq!(value(&logged, "/logged/day"), json!("2026-01-15"));
    assert_eq!(
        value(&logged, "/logged/detail"),
        json!("12 EUR · транспорт")
    );
    assert_eq!(value(&logged, "/month/expenses/value"), json!(12));
    assert_eq!(value(&logged, "/month/expenses/unit"), json!("EUR"));
    assert_eq!(value(&logged, "/month/expenses/note"), json!("январь 2026"));

    store.ok(
        "finances_log",
        json!({"words": "кофе 3,50", "amount": "3,50", "currency": "eur", "category": "еда вне дома"}),
    );
    let month = store.ok("finances_month", json!({"day": "2026-01-15"}));
    // 12.00 + 3.50 = 15.50, shown whole: 16; exact per currency for the agent.
    assert_eq!(value(&month, "/expenses/value"), json!(16));
    assert_eq!(value(&month, "/exact/expenses/EUR"), json!("15.50"));
    assert_eq!(value(&month, "/income/value"), json!(0));
    assert_eq!(value(&month, "/records").as_array().map(Vec::len), Some(2));
    assert_eq!(value(&month, "/by_category/0/name"), json!("транспорт"));
    assert_eq!(
        value(&month, "/by_category/0/detail"),
        json!("12 EUR · 77 %")
    );
    let by = store.ok("finances_by_category", json!({"month": "2026-01"}));
    assert_eq!(value(&by, "/items/0/share"), json!(0.774));
    assert_eq!(value(&by, "/items/1/name"), json!("еда вне дома"));
    // Another month has nothing.
    let december = store.ok("finances_month", json!({"month": "2025-12"}));
    assert_eq!(value(&december, "/expenses/value"), json!(0));
    assert_eq!(value(&december, "/records"), json!([]));
}

#[test]
fn a_missing_amount_or_currency_is_a_question_never_a_guess() {
    let store = Store::new("question");
    let asked = store.ok(
        "finances_log",
        json!({"words": "такси", "category": "транспорт"}),
    );
    assert_eq!(value(&asked, "/logged"), Value::Null);
    assert_eq!(
        value(&asked, "/asked/question"),
        json!("Сколько и в какой валюте: «такси»?")
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 0);
    let open = store.ok("finances_waiting", json!({}));
    let id = value(&open, "/open/0/id");
    assert_eq!(value(&open, "/open/0/holds_record"), json!(true));
    // An answer without an amount keeps the question open.
    let (code, _) = store.refused(
        "finances_waiting",
        json!({"answer": {"id": id, "text": "не помню"}}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let answered = store.ok(
        "finances_waiting",
        json!({"answer": {"id": id, "text": "12 евро"}}),
    );
    assert_eq!(value(&answered, "/answered/applied"), json!(true));
    assert_eq!(value(&answered, "/answered/logged/amount"), json!("12.00"));
    assert_eq!(value(&answered, "/answered/logged/currency"), json!("EUR"));
    assert_eq!(value(&answered, "/answered/logged/words"), json!("такси"));
    assert_eq!(value(&answered, "/open"), json!([]));
    let (code, _) = store.refused(
        "finances_waiting",
        json!({"answer": {"id": id, "text": "15 евро"}}),
    );
    assert_eq!(code, RefusalCode::Conflict);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 1);

    // An amount without a currency offers the currencies, the main one first.
    let asked = store.ok(
        "finances_log",
        json!({"words": "обед 15", "amount": "15", "category": "еда вне дома"}),
    );
    assert_eq!(
        value(&asked, "/asked/question"),
        json!("В какой валюте 15: «обед 15»?")
    );
    assert_eq!(value(&asked, "/asked/options/0"), json!("15 EUR"));
    let id = value(&asked, "/asked/id");
    let (code, _) = store.refused(
        "finances_waiting",
        json!({"answer": {"id": id, "option": "15 GBP"}}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let answered = store.ok(
        "finances_waiting",
        json!({"answer": {"id": id, "option": "15 EUR"}}),
    );
    assert_eq!(
        value(&answered, "/answered/logged/amount_minor"),
        json!(1500)
    );
    assert_eq!(
        value(&answered, "/answered/month/expenses/value"),
        json!(27)
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 2);
    // A question the agent asks itself is answered and changes nothing.
    let mine = store.ok(
        "finances_waiting",
        json!({"ask": {"question": "Это была личная трата?", "options": ["да", "нет"]}}),
    );
    let id = value(&mine, "/asked");
    let answered = store.ok(
        "finances_waiting",
        json!({"answer": {"id": id, "option": "да"}}),
    );
    assert_eq!(value(&answered, "/answered/applied"), json!(false));
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 2);
}

#[test]
fn deposits_and_debts_are_balances_never_expenses() {
    let store = Store::new("balances");
    store.ok(
        "finances_log",
        json!({"words": "350 залог за электричество", "kind": "deposit", "amount": "350",
               "currency": "EUR", "counterparty": "Электросеть"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "занял у Ани 700 евро", "kind": "debt", "amount": "700",
               "currency": "EUR", "counterparty": "Аня"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "перевёл сестре 50", "kind": "transfer", "amount": "50", "currency": "EUR"}),
    );
    let month = store.ok("finances_month", json!({}));
    assert_eq!(value(&month, "/expenses/value"), json!(0));
    assert_eq!(value(&month, "/income/value"), json!(0));
    assert_eq!(value(&month, "/owed_to_me/value"), json!(350));
    assert_eq!(value(&month, "/i_owe/value"), json!(700));
    assert_eq!(value(&month, "/records").as_array().map(Vec::len), Some(3));
    assert_eq!(value(&month, "/by_category"), json!([]));

    // A deposit or a debt names its counterparty; a return is never more than what is open.
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "залог 100", "kind": "deposit", "amount": "100", "currency": "EUR"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let (code, message) = store.refused(
        "finances_log",
        json!({"words": "вернул Ане 800", "kind": "debt_back", "amount": "800",
               "currency": "EUR", "counterparty": "аня"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    assert!(message.contains("700 EUR"), "{message}");
    store.ok(
        "finances_log",
        json!({"words": "вернул Ане 700", "kind": "debt_back", "amount": "700",
               "currency": "EUR", "counterparty": "аня"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "вернули 100 залога", "kind": "deposit_back", "amount": "100",
               "currency": "EUR", "counterparty": "электросеть"}),
    );
    let balances = store.ok("finances_balances", json!({}));
    assert_eq!(value(&balances, "/i_owe/value"), json!(0));
    assert_eq!(value(&balances, "/owed_to_me/value"), json!(250));
    assert_eq!(value(&balances, "/items").as_array().map(Vec::len), Some(1));
    assert_eq!(value(&balances, "/items/0/name"), json!("Электросеть"));
    assert_eq!(value(&balances, "/items/0/amount"), json!("250.00"));
    let month = store.ok("finances_month", json!({}));
    assert_eq!(value(&month, "/expenses/value"), json!(0));
    // A direction is for a debt only.
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "x", "amount": "1", "currency": "EUR", "category": "прочее",
               "direction": "lent"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
}

#[test]
fn a_duplicate_is_refused_and_force_logs_it() {
    let store = Store::new("duplicate");
    store.ok("finances_log", taxi());
    let (code, message) = store.refused("finances_log", taxi());
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(message.contains("force"), "{message}");
    let mut again = taxi();
    again["force"] = json!(true);
    store.ok("finances_log", again);
    // A receipt with the same number and amount is refused even later in the day.
    let receipt = json!({"words": "чек", "amount": "17.77", "currency": "EUR",
                         "category": "продукты", "origin": "receipt", "source_ref": "R-1001",
                         "counterparty": "Маркет",
                         "at": "08:00",
                         "items": [{"name": "бананы", "quantity": "0.625", "amount": "1.18"}]});
    let first = store.ok("finances_log", receipt.clone());
    assert_eq!(value(&first, "/logged/items/0/price"), json!("1.18"));
    let mut later = receipt;
    later["at"] = json!("08:45");
    let (code, _) = store.refused("finances_log", later);
    assert_eq!(code, RefusalCode::Duplicate);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 3);
}

#[test]
fn amounts_are_exact_decimals_in_their_currency() {
    let store = Store::new("amounts");
    for bad in [
        json!("12.345"),
        json!("-5"),
        json!("0"),
        json!("1 200"),
        json!(true),
    ] {
        let (code, _) = store.refused(
            "finances_log",
            json!({"words": "x", "amount": bad, "currency": "EUR", "category": "прочее"}),
        );
        assert_eq!(code, RefusalCode::Invalid, "{bad}");
    }
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "x", "amount": "5", "currency": "EURO", "category": "прочее"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let logged = store.ok(
        "finances_log",
        json!({"words": "x", "amount": 12.5, "currency": "EUR", "category": "прочее"}),
    );
    assert_eq!(value(&logged, "/logged/amount_minor"), json!(1250));
    let yen = store.ok(
        "finances_log",
        json!({"words": "y", "amount": "1000", "currency": "JPY", "category": "прочее"}),
    );
    assert_eq!(value(&yen, "/logged/amount"), json!("1000"));
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "y", "amount": "10.5", "currency": "JPY", "category": "прочее"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    // An expense names a category of the owner's.
    let (code, message) = store.refused(
        "finances_log",
        json!({"words": "z", "amount": "1", "currency": "EUR", "category": "покер"}),
    );
    assert_eq!(code, RefusalCode::NotFound);
    assert!(message.contains("транспорт"), "{message}");
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "z", "amount": "1", "currency": "EUR"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
}

#[test]
fn another_currency_converts_only_at_a_stored_rate() {
    let mut store = Store::new("rates");
    store.ok("finances_log", taxi());
    let tax = store.ok(
        "finances_log",
        json!({"words": "налог 3500 динаров", "amount": "3500", "currency": "RSD",
               "category": "налоги"}),
    );
    assert_eq!(value(&tax, "/logged/in_main"), Value::Null);
    assert_eq!(
        value(&tax, "/logged/detail"),
        json!("3\u{a0}500 RSD (без курса) · налоги")
    );
    // Without a rate the total is the converted part and names what it left out.
    let month = store.ok("finances_month", json!({}));
    assert_eq!(value(&month, "/expenses/value"), json!(12));
    assert_eq!(
        value(&month, "/expenses/note"),
        json!("январь 2026 · без курса: 3\u{a0}500 RSD")
    );
    assert_eq!(
        value(&month, "/rates_missing"),
        json!([{"currency": "RSD", "day": "2026-01-15"}])
    );
    assert_eq!(value(&month, "/exact/expenses/RSD"), json!("3500.00"));
    let (code, _) = store.refused(
        "finances_rate",
        json!({"set": [{"currency": "EUR", "day": "2026-01-14", "per_eur": "1", "source": "ECB"}]}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let (code, _) = store.refused(
        "finances_rate",
        json!({"set": [{"currency": "RSD", "day": "2026-01-16", "per_eur": "117.1708", "source": "NBS"}]}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    // The rate of an earlier working day within a week counts.
    let stored = store.ok(
        "finances_rate",
        json!({"set": [{"currency": "RSD", "day": "2026-01-13", "per_eur": "117.1708", "source": "NBS"}]}),
    );
    assert_eq!(value(&stored, "/rates_missing"), json!([]));
    let month = store.ok("finances_month", json!({}));
    // 3500 RSD / 117.1708 = 29.87 EUR; with 12.00 EUR, 41.87: shown 42.
    assert_eq!(value(&month, "/expenses/value"), json!(42));
    assert_eq!(value(&month, "/expenses/note"), json!("январь 2026"));
    assert_eq!(
        value(&month, "/records/1/detail"),
        json!("3\u{a0}500 RSD ≈ 30 EUR · налоги")
    );
    // The main currency is a setting: the same records in RSD.
    store
        .settings
        .insert("main_currency".to_owned(), json!("RSD"));
    let month = store.ok("finances_month", json!({}));
    // 12 EUR = 1406.05 RSD; with 3500.00 RSD, 4906.05: shown 4906.
    assert_eq!(value(&month, "/expenses/value"), json!(4906));
    assert_eq!(value(&month, "/expenses/unit"), json!("RSD"));
    assert_eq!(value(&month, "/main_currency"), json!("RSD"));
    // A rate older than a week does not count.
    store.settings.clear();
    let old = store.ok(
        "finances_log",
        json!({"words": "старый налог", "amount": "100", "currency": "RSD",
               "category": "налоги", "at": "2026-01-02 10:00"}),
    );
    assert_eq!(value(&old, "/logged/in_main"), Value::Null);
}

#[test]
fn a_correction_keeps_the_previous_version_and_a_delete_leaves_the_totals() {
    let store = Store::new("correct");
    let logged = store.ok("finances_log", taxi());
    let id = value(&logged, "/logged/id");
    let (code, _) = store.refused(
        "finances_correct",
        json!({"id": id, "reason": " ", "amount": "13"}),
    );
    assert_eq!(code, RefusalCode::Invalid);
    let r = store.call(
        "finances_correct",
        json!({"id": id, "reason": "владелец: такси стоило 13", "amount": "13"}),
    );
    assert!(r.ok, "{:?}", r.refusal);
    assert!(r.events.is_none(), "{:?}", r.events);
    let fixed = r.result.unwrap();
    assert_eq!(value(&fixed, "/record/amount"), json!("13.00"));
    assert_eq!(value(&fixed, "/record/category"), json!("транспорт"));
    assert_eq!(value(&fixed, "/record/revision"), json!(2));
    assert_eq!(value(&fixed, "/month/expenses/value"), json!(13));
    assert_eq!(store.count("SELECT COUNT(*) FROM txn_revision"), 1);
    let gone = store.ok(
        "finances_correct",
        json!({"id": id, "reason": "записано дважды", "delete": true}),
    );
    assert_eq!(value(&gone, "/deleted"), id);
    assert_eq!(value(&gone, "/month/expenses/value"), json!(0));
    let (code, _) = store.refused(
        "finances_correct",
        json!({"id": id, "reason": "ещё раз", "amount": "14"}),
    );
    assert_eq!(code, RefusalCode::NotFound);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn_revision"), 2);
}

#[test]
fn categories_are_the_owners() {
    let store = Store::new("categories");
    store.ok(
        "finances_category",
        json!({"add": {"name": "Покер", "kind": "income", "aliases": ["катран"]}}),
    );
    let (code, _) = store.refused("finances_category", json!({"add": {"name": "покер"}}));
    assert_eq!(code, RefusalCode::Duplicate);
    let won = store.ok(
        "finances_log",
        json!({"words": "265 плюс в катране", "kind": "income", "amount": "265",
               "currency": "EUR", "category": "катран"}),
    );
    assert_eq!(value(&won, "/logged/category"), json!("Покер"));
    assert_eq!(value(&won, "/month/income/value"), json!(265));
    // An income category is not an expense one.
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "x", "amount": "1", "currency": "EUR", "category": "покер"}),
    );
    assert_eq!(code, RefusalCode::NotFound);
    store.ok(
        "finances_category",
        json!({"rename": {"name": "покер", "to": "Игры"}}),
    );
    let month = store.ok("finances_month", json!({}));
    assert_eq!(value(&month, "/records/0/category"), json!("Игры"));
    store.ok("finances_category", json!({"archive": "прочее"}));
    let (code, _) = store.refused(
        "finances_log",
        json!({"words": "x", "amount": "1", "currency": "EUR", "category": "прочее"}),
    );
    assert_eq!(code, RefusalCode::NotFound);
}

#[test]
fn the_views_answer_what_the_tab_draws() {
    let store = Store::new("views");
    store.ok("finances_log", taxi());
    store.ok(
        "finances_log",
        json!({"words": "продукты вчера 20", "amount": "20", "currency": "EUR",
               "category": "продукты", "at": "2026-01-14 18:00"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "аптека в декабре", "amount": "8", "currency": "EUR",
               "category": "аптека", "at": "2025-12-20 12:00"}),
    );
    let period = store.ok("finances_period", json!({"to": "2026-01-15", "days": 30}));
    assert_eq!(value(&period, "/days").as_array().map(Vec::len), Some(30));
    assert_eq!(value(&period, "/metrics"), json!(["Расходы, EUR"]));
    assert_eq!(value(&period, "/days/29/day"), json!("2026-01-15"));
    assert_eq!(value(&period, "/days/29/totals/Расходы, EUR"), json!(12));
    assert_eq!(value(&period, "/days/28/totals/Расходы, EUR"), json!(20));
    assert_eq!(value(&period, "/days/0/totals/Расходы, EUR"), json!(0));
    assert_eq!(value(&period, "/sums/Расходы, EUR"), json!(40));
    let months = store.ok("finances_months", json!({"to": "2026-01-15", "months": 3}));
    assert_eq!(value(&months, "/days").as_array().map(Vec::len), Some(3));
    assert_eq!(value(&months, "/days/2/day"), json!("январь 2026"));
    assert_eq!(value(&months, "/days/1/month"), json!("2025-12"));
    assert_eq!(
        value(&months, "/metrics"),
        json!(["продукты", "транспорт", "здоровье", "Всего"])
    );
    assert_eq!(value(&months, "/days/1/totals/здоровье"), json!(8));
    assert_eq!(value(&months, "/days/2/totals/Всего"), json!(32));
    assert_eq!(value(&months, "/sums/Всего"), json!(40));
    let day = store.ok("finances_day", json!({"day": "2026-01-14"}));
    assert_eq!(value(&day, "/expenses/value"), json!(20));
    assert_eq!(value(&day, "/records/0/words"), json!("продукты вчера 20"));
    let (code, _) = store.refused("finances_period", json!({"days": 0}));
    assert_eq!(code, RefusalCode::Invalid);

    // Every tool a view names is a tool of the package, and the evening tool is a read one.
    let tools: Value = serde_json::from_str(
        &std::fs::read_to_string(package().join("schema/tools.json")).unwrap(),
    )
    .unwrap();
    for view in ["views/web.json", "views/card.json"] {
        let spec: Value =
            serde_json::from_str(&std::fs::read_to_string(package().join(view)).unwrap()).unwrap();
        for comp in spec["components"].as_array().unwrap() {
            for key in ["tool", "write_tool"] {
                if let Some(tool) = comp[key].as_str() {
                    assert!(tools.get(tool).is_some(), "{view}: {tool}");
                }
            }
        }
    }
    let manifest = std::fs::read_to_string(package().join("plugin.toml")).unwrap();
    for name in tools.as_object().unwrap().keys() {
        assert!(manifest.contains(&format!("name = \"{name}\"")), "{name}");
    }
}

fn payday_plan(store: &mut Store) {
    for (key, value) in [
        ("salary_day", "27"),
        ("salary_currency", "EUR"),
        ("salary_usual", "4500"),
        ("salary_time", "10:00"),
    ] {
        store.settings.insert(key.to_owned(), json!(value));
    }
}

#[test]
fn without_a_salary_plan_nothing_is_asked() {
    let mut store = Store::new("salary-off");
    store.on("2026-01-27");
    let r = store.ok("finances_salary", json!({}));
    assert_eq!(value(&r, "/ask"), json!(false));
    assert_eq!(value(&r, "/why"), json!("no_plan"));
    store.settings.insert("salary_day".to_owned(), json!("31"));
    let r = store.ok("finances_salary", json!({}));
    assert_eq!(value(&r, "/why"), json!("no_plan"));
    assert_eq!(store.count("SELECT COUNT(*) FROM waiting"), 0);
}

/// ADR-0150: on the planned day the question is asked, unanswered it is asked again on the next
/// day, three times at most; no amount is ever stored without the owner's answer, and the next
/// month asks anew without last month's amount.
#[test]
fn the_salary_is_asked_on_its_day_at_most_three_times_and_never_guessed() {
    let mut store = Store::new("salary-ask");
    payday_plan(&mut store);
    store.on("2026-01-26");
    let r = store.ok("finances_salary", json!({}));
    assert_eq!(value(&r, "/ask"), json!(false), "{r}");
    assert_eq!(value(&r, "/why"), json!("not_due"));
    assert_eq!(value(&r, "/planned_day"), json!("2025-12-27"));

    store.on("2026-01-27");
    let first = store.ok("finances_salary", json!({}));
    assert_eq!(value(&first, "/ask"), json!(true), "{first}");
    assert_eq!(value(&first, "/asks"), json!(1));
    assert_eq!(value(&first, "/month"), json!("2026-01"));
    let question = value(&first, "/question").as_str().unwrap().to_owned();
    assert!(question.starts_with("Пришла зарплата?"), "{question}");
    assert!(question.contains("около 4500 EUR"), "{question}");
    let id = value(&first, "/question_id");
    let open = store.ok("finances_waiting", json!({}));
    assert_eq!(value(&open, "/open/0/id"), id);
    assert_eq!(value(&open, "/open/0/holds_record"), json!(true));
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 0);

    store.on("2026-01-28");
    let second = store.ok("finances_salary", json!({}));
    assert_eq!(value(&second, "/ask"), json!(true));
    assert_eq!(value(&second, "/asks"), json!(2));
    assert_eq!(
        value(&second, "/question_id"),
        id,
        "the same question again"
    );
    store.on("2026-01-29");
    assert_eq!(
        value(&store.ok("finances_salary", json!({})), "/asks"),
        json!(3)
    );
    store.on("2026-01-30");
    let fourth = store.ok("finances_salary", json!({}));
    assert_eq!(value(&fourth, "/ask"), json!(false));
    assert_eq!(value(&fourth, "/why"), json!("asked_enough"));
    assert_eq!(store.count("SELECT COUNT(*) FROM waiting"), 1);
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn"),
        0,
        "nothing guessed"
    );

    // A reply that names no amount, or two numbers, logs nothing; the question stays open.
    for text in ["ещё не пришла", "4 500 евро"] {
        let (code, _) = store.refused(
            "finances_waiting",
            json!({"answer": {"id": id, "text": text}}),
        );
        assert_eq!(code, RefusalCode::Invalid, "{text}");
    }
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 0);
    let answered = store.ok(
        "finances_waiting",
        json!({"answer": {"id": id, "text": "пришла 4480 евро, 28-го"}}),
    );
    assert_eq!(
        value(&answered, "/answered/applied"),
        json!(true),
        "{answered}"
    );
    assert_eq!(value(&answered, "/answered/logged/kind"), json!("income"));
    assert_eq!(
        value(&answered, "/answered/logged/amount"),
        json!("4480.00")
    );
    assert_eq!(value(&answered, "/answered/logged/currency"), json!("EUR"));
    assert_eq!(
        value(&answered, "/answered/logged/category"),
        json!("зарплата")
    );
    assert_eq!(
        value(&answered, "/answered/logged/day"),
        json!("2026-01-28")
    );
    assert_eq!(
        value(&answered, "/answered/logged/words"),
        json!("пришла 4480 евро, 28-го")
    );
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn WHERE origin = 'salary'"),
        1
    );
    assert_eq!(
        value(&answered, "/answered/month/income/value"),
        json!(4480)
    );
    let after = store.ok("finances_salary", json!({}));
    assert_eq!(value(&after, "/why"), json!("logged"));

    // The next month asks anew; last month's amount is not carried over.
    store.on("2026-02-27");
    let next = store.ok("finances_salary", json!({}));
    assert_eq!(value(&next, "/ask"), json!(true), "{next}");
    assert_eq!(value(&next, "/month"), json!("2026-02"));
    assert_eq!(value(&next, "/asks"), json!(1));
    assert_ne!(value(&next, "/question_id"), id);
    assert!(!next.to_string().contains("4480"), "{next}");
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 1);
    // Amount and day as fields: today when no day is named.
    let answered = store.ok(
        "finances_waiting",
        json!({"answer": {"id": value(&next, "/question_id"), "amount": "4500", "currency": "EUR"}}),
    );
    assert_eq!(
        value(&answered, "/answered/logged/day"),
        json!("2026-02-27")
    );
    assert_eq!(
        value(&answered, "/answered/logged/amount"),
        json!("4500.00")
    );
}

#[test]
fn a_salary_logged_in_the_chat_silences_its_question() {
    let mut store = Store::new("salary-chat");
    payday_plan(&mut store);
    store.on("2026-03-27");
    let asked = store.ok("finances_salary", json!({}));
    let id = value(&asked, "/question_id");
    store.on("2026-03-28");
    store.ok(
        "finances_log",
        json!({"words": "пришла зп 4500 евро", "kind": "income", "amount": "4500", "currency": "EUR", "category": "зп"}),
    );
    let r = store.ok("finances_salary", json!({}));
    assert_eq!(value(&r, "/ask"), json!(false), "{r}");
    assert_eq!(value(&r, "/why"), json!("logged"));
    assert_eq!(value(&r, "/logged/amount"), json!("4500.00"));
    let open = store.ok("finances_waiting", json!({}));
    assert_eq!(value(&open, "/open"), json!([]), "its question is closed");
    let (code, _) = store.refused(
        "finances_waiting",
        json!({"answer": {"id": id, "text": "4500"}}),
    );
    assert_eq!(code, RefusalCode::Conflict);
    // status only reads.
    let status = store.ok("finances_salary", json!({"status": true}));
    assert_eq!(value(&status, "/plan/day"), json!(27));
    assert_eq!(value(&status, "/plan/usual"), json!("4500"));
}

fn receipt() -> Value {
    json!({"words": "[фото чека]", "origin": "receipt", "amount": "7.15", "currency": "EUR",
           "category": "продукты", "counterparty": "Маркет Лилия", "source_ref": "0042",
           "photo_ref": "img_r1", "at": "2026-01-14 18:05",
           "items": [{"name": "Молоко 1л", "quantity": "2", "amount": "2.58"},
                     {"name": "Хлеб", "quantity": 1, "amount": "1.39"},
                     {"name": "Сыр", "quantity": "0.320", "amount": 3.68},
                     {"name": "Скидка по карте", "amount": "-0.50"}]})
}

fn order() -> Value {
    json!({"words": "пусть привезут поесть", "origin": "order", "amount": "18.40",
           "currency": "EUR", "category": "еда вне дома", "counterparty": "Wolt · Fictional Bowl",
           "source_ref": "W-77", "at": "2026-01-14 13:40",
           "items": [{"name": "Poke bowl", "quantity": "1", "amount": "15.90"},
                     {"name": "Доставка", "amount": "1.99"},
                     {"name": "Сервисный сбор", "amount": "0.51"}]})
}

#[test]
fn a_receipt_photo_is_one_record_with_its_lines_and_never_twice() {
    let store = Store::new("receipt");
    let logged = store.ok("finances_log", receipt());
    assert_eq!(value(&logged, "/logged/origin"), json!("receipt"));
    assert_eq!(value(&logged, "/logged/amount"), json!("7.15"));
    assert_eq!(value(&logged, "/logged/day"), json!("2026-01-14"));
    assert_eq!(
        value(&logged, "/logged/detail"),
        json!("7 EUR · продукты · Маркет Лилия · чек №0042")
    );
    assert_eq!(
        value(&logged, "/logged/items").as_array().map(Vec::len),
        Some(4)
    );
    assert_eq!(value(&logged, "/logged/items/2/price"), json!("3.68"));
    assert_eq!(value(&logged, "/logged/items/3/price"), json!("-0.50"));
    assert_eq!(value(&logged, "/lines_check"), Value::Null, "{logged}");
    assert_eq!(store.count("SELECT COUNT(*) FROM txn_item"), 4);

    // The same photo, the same number with the same total: one record. The very same receipt
    // sent again is the same photo, never a purchase to attach it to.
    let (code, message) = store.refused("finances_log", receipt());
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(message.contains("same photo"), "{message}");
    assert!(!message.contains("finances_correct"), "{message}");
    let mut photo = receipt();
    photo["source_ref"] = json!("9999");
    photo["amount"] = json!("71.50");
    let (code, message) = store.refused("finances_log", photo);
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(message.contains("same photo"), "{message}");
    let mut number = receipt();
    number["photo_ref"] = json!("img_r1_retake");
    number["at"] = json!("2026-01-15 08:00");
    let (code, message) = store.refused("finances_log", number);
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(message.contains("receipt number"), "{message}");
    // Another shop printing the same short number and total is another receipt.
    let mut other = receipt();
    other["photo_ref"] = json!("img_r9");
    other["counterparty"] = json!("Пекарня Клён");
    other["at"] = json!("2026-01-15 08:30");
    store.ok("finances_log", other);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 2);

    // A receipt carries its shop, its lines and its number or photo.
    for (field, says) in [
        ("counterparty", "shop"),
        ("items", "lines"),
        ("source_ref+photo_ref", "number"),
    ] {
        let mut r = receipt();
        for f in field.split('+') {
            r.as_object_mut().unwrap().remove(f);
        }
        let (code, message) = store.refused("finances_log", r);
        assert_eq!(code, RefusalCode::Invalid, "{field}");
        assert!(message.contains(says), "{field}: {message}");
    }

    // Lines that do not add up to the total are stored as printed and reported.
    let mut misread = receipt();
    misread["source_ref"] = json!("0043");
    misread["photo_ref"] = json!("img_r2");
    misread["at"] = json!("2026-01-13 12:00");
    misread["items"][2]["amount"] = json!("8.68");
    let logged = store.ok("finances_log", misread);
    assert_eq!(value(&logged, "/lines_check/lines_sum"), json!("12.15"));
    assert_eq!(value(&logged, "/lines_check/difference"), json!("-5.00"));
    assert_eq!(value(&logged, "/logged/amount"), json!("7.15"));
    // A total that is not read is a question, as from the chat: nothing stored.
    let mut unread = receipt();
    unread.as_object_mut().unwrap().remove("amount");
    unread["source_ref"] = json!("0044");
    unread["photo_ref"] = json!("img_r3");
    let asked = store.ok("finances_log", unread);
    assert_eq!(value(&asked, "/logged"), Value::Null);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 3);
}

#[test]
fn a_receipt_of_a_purchase_named_in_the_chat_attaches_to_it() {
    let store = Store::new("receipt-attach");
    let chat = store.ok(
        "finances_log",
        json!({"words": "продукты 7.15 евро", "amount": "7.15", "currency": "EUR",
               "category": "продукты", "at": "2026-01-14 20:30"}),
    );
    let id = value(&chat, "/logged/id");
    let (code, message) = store.refused("finances_log", receipt());
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(
        message.contains(&format!("finances_correct on record {id}")),
        "{message}"
    );
    let r = receipt();
    let attached = store.ok(
        "finances_correct",
        json!({"id": id, "reason": "чек этой покупки", "origin": "receipt",
               "source_ref": r["source_ref"], "photo_ref": r["photo_ref"],
               "counterparty": r["counterparty"], "items": r["items"]}),
    );
    assert_eq!(value(&attached, "/record/origin"), json!("receipt"));
    assert_eq!(
        value(&attached, "/record/words"),
        json!("продукты 7.15 евро")
    );
    assert_eq!(
        value(&attached, "/record/items").as_array().map(Vec::len),
        Some(4)
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 1);
    assert_eq!(store.count("SELECT COUNT(*) FROM txn_revision"), 1);
    // The receipt sent again after that is the same photo.
    let (code, _) = store.refused("finances_log", receipt());
    assert_eq!(code, RefusalCode::Duplicate);
    let month = store.ok("finances_month", json!({"month": "2026-01"}));
    assert_eq!(value(&month, "/exact/expenses/EUR"), json!("7.15"));

    // Named in the chat minutes after the receipt's time: still that purchase, attach it.
    let near = Store::new("receipt-attach-near");
    let chat = near.ok(
        "finances_log",
        json!({"words": "продукты 7.15", "amount": "7.15", "currency": "EUR",
               "category": "продукты", "at": "2026-01-14 18:08"}),
    );
    let id = value(&chat, "/logged/id");
    let (code, message) = near.refused("finances_log", receipt());
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(
        message.contains(&format!("finances_correct on record {id}")),
        "{message}"
    );
}

#[test]
fn an_order_of_the_assistant_is_logged_once_with_its_lines() {
    let store = Store::new("order");
    let mut no_id = order();
    no_id.as_object_mut().unwrap().remove("source_ref");
    let (code, message) = store.refused("finances_log", no_id);
    assert_eq!(code, RefusalCode::Invalid);
    assert!(message.contains("order or ride id"), "{message}");
    let mut no_service = order();
    no_service.as_object_mut().unwrap().remove("counterparty");
    let (code, _) = store.refused("finances_log", no_service);
    assert_eq!(code, RefusalCode::Invalid);

    let logged = store.ok("finances_log", order());
    assert_eq!(value(&logged, "/logged/origin"), json!("order"));
    assert_eq!(value(&logged, "/logged/source_ref"), json!("W-77"));
    assert_eq!(
        value(&logged, "/logged/detail"),
        json!("18 EUR · еда вне дома · Wolt · Fictional Bowl · заказ секретаря")
    );
    assert_eq!(
        value(&logged, "/logged/items").as_array().map(Vec::len),
        Some(3)
    );
    assert_eq!(value(&logged, "/lines_check"), Value::Null);
    // A later turn that sees the order delivered again logs nothing.
    let mut later = order();
    later["at"] = json!("2026-01-15 08:00");
    let (code, message) = store.refused("finances_log", later);
    assert_eq!(code, RefusalCode::Duplicate);
    assert!(message.contains("order id"), "{message}");
    // A ride is an order too; the month sums both.
    store.ok(
        "finances_log",
        json!({"words": "вызови такси до аэропорта", "origin": "order", "amount": "11.20",
               "currency": "EUR", "category": "транспорт", "counterparty": "Bolt",
               "source_ref": "R-9", "at": "2026-01-14 22:15",
               "items": [{"name": "Центр → аэропорт", "amount": "11.20"}]}),
    );
    let month = store.ok("finances_month", json!({"month": "2026-01"}));
    assert_eq!(value(&month, "/exact/expenses/EUR"), json!("29.60"));
    let en = Store::with_lang("order-en", ContextLang::En);
    let logged = en.ok(
        "finances_log",
        json!({"words": "get me a taxi", "origin": "order", "amount": "9", "currency": "EUR",
               "category": "transport", "counterparty": "Bolt", "source_ref": "R-1"}),
    );
    assert_eq!(
        value(&logged, "/logged/detail"),
        json!("9 EUR · transport · Bolt · assistant's order")
    );
}

#[test]
fn the_capture_gold_of_receipts_and_orders_replays() {
    let gold: Value = serde_json::from_str(
        &std::fs::read_to_string(package().join("evals/capture/capture.json")).unwrap(),
    )
    .unwrap();
    let store = Store::new("capture-replay");
    let mut stored = 0;
    let mut replayed = 0;
    for case in gold["cases"].as_array().unwrap() {
        if case["replay"] != json!(true) {
            continue;
        }
        replayed += 1;
        let id = case["id"].as_str().unwrap();
        let g = &case["gold"];
        assert_eq!(g["tool"], json!("finances_log"), "{id}");
        if let Some(photo) = case["photo"].as_str() {
            assert!(
                package().join("evals/capture").join(photo).is_file(),
                "{id}: {photo}"
            );
        }
        let r = store.call("finances_log", g["args"].clone());
        if g["stored"] == json!(true) {
            assert!(r.ok, "{id}: {:?}", r.refusal);
            let result = r.result.unwrap();
            assert_eq!(
                value(&result, "/logged/items").as_array().map(Vec::len),
                g["args"]["items"].as_array().map(Vec::len),
                "{id}"
            );
            assert_eq!(
                value(&result, "/lines_check"),
                Value::Null,
                "{id}: the gold adds up"
            );
            stored += 1;
        } else {
            assert_eq!(g["refused"], json!("duplicate"), "{id}");
            assert!(!r.ok, "{id} was stored twice");
            assert_eq!(r.refusal.unwrap().code, RefusalCode::Duplicate, "{id}");
        }
    }
    assert!(replayed >= 5, "{replayed}");
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), stored);
}

/// A fictional ledger in the assistant's format (ADR-0142 section 6): a bare amount in the
/// header's currency, an amount in RSD, a deposit without its counterparty, a category the owner
/// does not have, an amount that is not a number, a line out of the format, and summaries.
const LEDGER: &str = "# Деньги\n\
\n\
Формат: дата | тип | сумма € | категория | что | слова\n\
\n\
- 2026-01-10 | расход | 11 | транспорт | такси до клуба | «11 евро в ту сторону»\n\
- 2026-01-10 | доход | 200 | покер | выигрыш | «200 плюс»\n\
- 2026-01-11 | залог | 300 | жильё | залог за свет | «300 залог»\n\
- 2026-01-12 | расход | 3500 RSD | налоги Сербия | взнос | «3500 динаров»\n\
- 2026-01-12 | расход | остаток 50 € | Аня | остаток ей | «остальное ей»\n\
- 2026-01-13 | расход | 9.40 | продукты | магазин, 13:06, наличными | фото чека\n\
- 13.01: оплачен сервер — 20 € (сервер).\n\
\n\
## Итог\n\
- Расходы: 20.40 €.\n";

#[test]
fn the_ledger_is_previewed_and_written_once_only_with_the_digest_seen() {
    let store = Store::new("import");
    let bare = store.ok("finances_import", json!({"text": LEDGER}));
    assert_eq!(bare["written"], json!(false));
    let lines = |v: &Value, key: &str| -> Vec<u64> {
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["line"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(lines(&bare, "records"), vec![5, 10]);
    assert_eq!(lines(&bare, "unread"), vec![6, 7, 8, 9, 11]);
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn"),
        0,
        "a preview stores nothing"
    );

    let args = json!({
        "text": LEDGER,
        "categories": {"покер": "прочие доходы", "налоги Сербия": "налоги"},
        "fixes": {"7": {"counterparty": "Электросеть"}, "9": {"skip": true}},
    });
    let preview = store.ok("finances_import", args.clone());
    assert_eq!(lines(&preview, "records"), vec![5, 6, 7, 8, 10]);
    assert_eq!(lines(&preview, "unread"), vec![11]);
    assert_eq!(lines(&preview, "skipped"), vec![9]);
    let records = preview["records"].as_array().unwrap();
    assert_eq!(records[0]["currency"], json!("EUR"));
    assert_eq!(records[0]["currency_from_default"], json!(true));
    assert_eq!(records[0]["at"], json!("2026-01-10 12:00"));
    assert_eq!(records[2]["kind"], json!("deposit"));
    assert_eq!(records[2]["category"], Value::Null);
    assert_eq!(records[3]["currency"], json!("RSD"));
    assert_eq!(records[3]["category"], json!("налоги"));
    assert_eq!(records[4]["at"], json!("2026-01-13 13:06"));
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 0);

    let mut wrong = args.clone();
    wrong["confirm"] = json!(true);
    wrong["digest"] = json!("0000000000000000");
    let (code, _) = store.refused("finances_import", wrong);
    assert_eq!(code, RefusalCode::Conflict);
    let mut unconfirmed = args.clone();
    unconfirmed["confirm"] = json!(true);
    let (code, _) = store.refused("finances_import", unconfirmed);
    assert_eq!(
        code,
        RefusalCode::Conflict,
        "a write names the digest it was shown"
    );
    assert_eq!(store.count("SELECT COUNT(*) FROM txn"), 0);

    let mut confirmed = args.clone();
    confirmed["confirm"] = json!(true);
    confirmed["digest"] = preview["digest"].clone();
    let done = store.ok("finances_import", confirmed.clone());
    assert_eq!(done["written"], json!(true));
    assert_eq!(done["digest"], preview["digest"]);
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn WHERE origin = 'import'"),
        5
    );
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn WHERE origin = 'import' AND kind = 'expense'"),
        3
    );
    let balances = store.ok("finances_balances", json!({}));
    assert!(balances.to_string().contains("Электросеть"), "{balances}");

    let again = store.ok("finances_import", args);
    assert_eq!(lines(&again, "records"), Vec::<u64>::new());
    assert_eq!(lines(&again, "already_imported").len(), 5);
    let mut twice = confirmed;
    twice["digest"] = again["digest"].clone();
    store.ok("finances_import", twice);
    assert_eq!(
        store.count("SELECT COUNT(*) FROM txn"),
        5,
        "a line is imported once"
    );
}

#[test]
fn an_imported_line_like_a_record_of_its_day_is_held_out() {
    let store = Store::new("import-dup");
    store.ok(
        "finances_log",
        json!({"words": "такси 11", "amount": "11", "currency": "EUR", "category": "такси",
               "at": "2026-01-10 21:40"}),
    );
    let preview = store.ok("finances_import", json!({"text": LEDGER}));
    let held = preview["possible_duplicates"].as_array().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0]["line"], json!(5));
    let forced = store.ok(
        "finances_import",
        json!({"text": LEDGER, "fixes": {"5": {"force": true}}}),
    );
    assert_eq!(forced["records"][0]["line"], json!(5));
}

/// The text of the one `notify` event of an evening tool's answer, whose result is empty; at most
/// 280 characters.
fn evening_text(response: &Response) -> String {
    assert!(response.ok, "{:?}", response.refusal);
    assert_eq!(response.result, Some(json!({})));
    let events = response.events.as_deref().unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].name, "notify");
    let text = events[0].payload["text"].as_str().unwrap().to_owned();
    assert!(text.chars().count() <= 280, "{text}");
    text
}

#[test]
fn the_evening_line_gives_the_days_expenses_and_open_questions() {
    let mut store = Store::with_lang("evening", ContextLang::En);
    store.ok(
        "finances_log",
        json!({"words": "taxi 37", "amount": "37", "currency": "EUR", "category": "transport"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "coffee 5", "amount": "5", "currency": "EUR", "category": "eating out"}),
    );
    store.ok(
        "finances_log",
        json!({"words": "refund 640", "kind": "income", "amount": "640", "currency": "EUR",
               "category": "other income"}),
    );
    for words in ["lunch", "parking"] {
        let asked = store.ok(
            "finances_log",
            json!({"words": words, "category": "transport"}),
        );
        assert_eq!(value(&asked, "/logged"), Value::Null);
    }
    store.ok(
        "finances_waiting",
        json!({"ask": {"question": "Was it a personal expense?", "options": ["yes", "no"]}}),
    );
    let day = store.ok("finances_day", json!({}));
    let numbers = [
        value(&day, "/expenses/value"),
        value(&day, "/income/value"),
        json!(value(&day, "/open").as_array().map(Vec::len)),
    ];
    assert_eq!(numbers, [json!(42), json!(640), json!(3)]);
    let mut texts = Vec::new();
    for lang in [ContextLang::En, ContextLang::Ru] {
        store.lang = lang;
        let text = evening_text(&store.call("finances_evening", json!({})));
        for number in &numbers {
            assert!(
                text.contains(&number.to_string()),
                "{lang:?}: {number} not in {text}"
            );
        }
        texts.push(text);
    }
    assert_eq!(
        texts[0],
        "Expenses: 42 EUR, income 640 EUR, open questions: 3"
    );
    let locale: Value =
        serde_json::from_slice(&std::fs::read(package().join("locale.json")).unwrap()).unwrap();
    let questions = locale["evening.open_questions"]["ru"].as_str().unwrap();
    assert!(
        texts[1].ends_with(&format!(", {questions}: 3")),
        "{}",
        texts[1]
    );
    assert_ne!(texts[1], texts[0]);
}

#[test]
fn the_evening_writes_nothing_and_an_empty_day_still_has_its_line() {
    let store = Store::with_lang("evening-read", ContextLang::En);
    let counter = || std::fs::read(store.dir.0.join("store.sqlite")).unwrap()[24..28].to_vec();
    assert_eq!(
        evening_text(&store.call("finances_evening", json!({}))),
        "Expenses: 0 EUR"
    );
    store.ok(
        "finances_log",
        json!({"words": "taxi 37", "amount": "37", "currency": "EUR", "category": "transport"}),
    );
    let before = counter();
    let first = evening_text(&store.call("finances_evening", json!({})));
    let second = evening_text(&store.call("finances_evening", json!({})));
    assert_eq!(counter(), before);
    assert_eq!(first, second);
    assert_eq!(first, "Expenses: 37 EUR");
}

/// An expense of `amount` EUR in `category`, logged at the local `at`.
fn spent(at: &str, amount: &str, category: &str) -> Value {
    json!({"words": format!("{category} {amount}"), "amount": amount, "currency": "EUR",
           "category": category, "at": at})
}

/// The states of the `money` layer of a `finances_days` answer, in day order.
fn day_states(days: &Value) -> Vec<Value> {
    days["layers"][0]["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["state"].clone())
        .collect()
}

/// The goals of a layer's cells, in day order; `null` on a day without one.
fn day_goals(layer: &Value) -> Vec<Value> {
    layer["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["goal"].clone())
        .collect()
}

/// The value of the dated setting `key` from the day `from`.
fn dated(key: &str, from: &str, value: &str) -> DatedValue {
    DatedValue {
        key: key.to_owned(),
        valid_from: from.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn each_day_up_to_today_names_the_budget_it_had() {
    let store = Store::with_lang("days-goal", ContextLang::En);
    for day in ["2026-01-12", "2026-01-13", "2026-01-15"] {
        store.ok(
            "finances_log",
            spent(&format!("{day} 08:00"), "40", "groceries"),
        );
    }
    let mut request = store.request(
        Op::Call,
        Some("finances_days"),
        json!({"from": "2026-01-12", "to": "2026-01-16", "today": "2026-01-15"}),
    );
    request.dated = Some(vec![
        dated("daily_budget", "2026-01-13", "1250"),
        dated("daily_budget", "2026-01-14", "30.60"),
    ]);
    let response = handle(&request);
    assert!(response.ok, "{:?}", response.refusal);
    let days = response.result.unwrap();
    assert_eq!(
        day_states(&days),
        ["open", "met", "no_data", "open", "no_data"]
    );
    let lower = json!({"max": 31, "text": "≤31"});
    assert_eq!(
        day_goals(&days["layers"][0]),
        [
            Value::Null,
            json!({"max": 1250, "text": "≤1,250"}),
            lower.clone(),
            lower,
            Value::Null
        ]
    );
}

#[test]
fn the_days_judge_each_finished_days_expenses_against_the_budget_without_today() {
    let mut store = Store::with_lang("days-week", ContextLang::En);
    store
        .settings
        .insert("daily_budget".to_owned(), json!("50"));
    store.ok("finances_log", spent("2026-01-11 12:00", "20", "groceries"));
    store.ok(
        "finances_log",
        spent("2026-01-11 19:00", "10", "eating out"),
    );
    store.ok("finances_log", spent("2026-01-12 09:00", "450", "home"));
    store.ok(
        "finances_log",
        spent("2026-01-12 18:00", "23.80", "groceries"),
    );
    // Nothing on the 13th; only an income on the 14th, which is no spending.
    store.ok(
        "finances_log",
        json!({"words": "refund 640", "kind": "income", "amount": "640", "currency": "EUR",
               "category": "other income", "at": "2026-01-14 12:00"}),
    );
    // Today, the 15th, runs; the 16th is to come.
    store.ok(
        "finances_log",
        spent("2026-01-15 08:00", "120", "transport"),
    );
    let days = store.ok(
        "finances_days",
        json!({"from": "2026-01-11", "to": "2026-01-16", "today": "2026-01-15"}),
    );
    assert_eq!(
        (&days["from"], &days["to"]),
        (&json!("2026-01-11"), &json!("2026-01-16"))
    );
    let layers = days["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 1);
    assert_eq!(
        (&layers[0]["id"], &layers[0]["label"], &layers[0]["unit"]),
        (&json!("money"), &json!("Finances"), &json!("EUR"))
    );
    assert_eq!(
        day_states(&days),
        [
            json!("met"),
            json!("missed"),
            json!("no_data"),
            json!("no_data"),
            json!("open"),
            json!("no_data")
        ]
    );
    let cells = layers[0]["days"].as_array().unwrap();
    assert_eq!(
        cells[0],
        json!({"day": "2026-01-11", "state": "met", "value": 30, "text": "30",
               "goal": {"max": 50, "text": "≤50"}, "lines": ["groceries 20, eating out 10"]})
    );
    assert_eq!(cells[1]["value"], json!(474));
    assert_eq!(cells[1]["lines"], json!(["home 450, groceries 24"]));
    let goal = json!({"max": 50, "text": "≤50"});
    assert_eq!(
        cells[2],
        json!({"day": "2026-01-13", "state": "no_data", "goal": goal})
    );
    assert_eq!(
        cells[3],
        json!({"day": "2026-01-14", "state": "no_data", "goal": goal})
    );
    // Today is over the budget already, yet it runs: open, and out of the total.
    assert_eq!(cells[4]["value"], json!(120));
    assert_eq!(cells[5], json!({"day": "2026-01-16", "state": "no_data"}));
    // 30.00 and 473.80 EUR: 503.80, a mean of 251.90.
    assert_eq!(
        layers[0]["total"],
        json!({"sum": 504, "sum_text": "504", "average": 252, "average_text": "252",
               "met": 1, "judged": 2})
    );
    // The label in Russian is the package's locale.
    store.lang = ContextLang::Ru;
    let ru = store.ok(
        "finances_days",
        json!({"from": "2026-01-11", "to": "2026-01-11", "today": "2026-01-15"}),
    );
    let locale: Value =
        serde_json::from_slice(&std::fs::read(package().join("locale.json")).unwrap()).unwrap();
    assert_eq!(ru["layers"][0]["label"], locale["days.money.label"]["ru"]);
}

#[test]
fn a_day_without_a_budget_is_open_and_not_judged() {
    let store = Store::with_lang("days-open", ContextLang::En);
    store.ok("finances_log", spent("2026-01-14 12:00", "37", "transport"));
    let days = store.ok(
        "finances_days",
        json!({"from": "2026-01-14", "to": "2026-01-15", "today": "2026-01-15"}),
    );
    assert_eq!(day_states(&days), [json!("open"), json!("no_data")]);
    assert_eq!(day_goals(&days["layers"][0]), vec![Value::Null; 2]);
    assert_eq!(
        days["layers"][0]["total"],
        json!({"sum": 37, "sum_text": "37", "average": 37, "average_text": "37",
               "met": 0, "judged": 0})
    );
    // A range with no finished day has no sum and no average.
    let ahead = store.ok(
        "finances_days",
        json!({"from": "2026-01-16", "to": "2026-01-17", "today": "2026-01-15"}),
    );
    assert_eq!(ahead["layers"][0]["total"], json!({"met": 0, "judged": 0}));
}

#[test]
fn the_days_refuse_a_reversed_or_too_long_range_and_bad_dates() {
    let store = Store::with_lang("days-range", ContextLang::En);
    for args in [
        json!({"from": "2026-01-15", "to": "2026-01-14", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-02-12", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-01-32", "today": "2026-01-15"}),
        json!({"from": "2026-01-01", "to": "2026-01-02", "today": "15.01.2026"}),
        json!({"from": "2026-01-01", "to": "2026-01-02"}),
    ] {
        let (code, message) = store.refused("finances_days", args.clone());
        assert_eq!(code, RefusalCode::Invalid, "{args}: {message}");
    }
    // Exactly 42 days is a month grid of six weeks.
    let grid = store.ok(
        "finances_days",
        json!({"from": "2026-01-01", "to": "2026-02-11", "today": "2026-01-15"}),
    );
    assert_eq!(grid["layers"][0]["days"].as_array().unwrap().len(), 42);
}
