# Worked examples (fictional)

This owner writes Russian and has the Russian category names: the owner's words, the names from
`finances_category` and the lines of a receipt stay as they are. The replies show only their content;
write them in the owner's language.

- "такси 12 евро" → `finances_log` `{"words": "такси 12 евро", "amount": "12", "currency": "EUR",
  "category": "транспорт", "what": "такси"}`; reply "Logged: taxi — 12 EUR (transport). The
  month's expenses: <month.expenses> EUR".
- "такси" → `finances_log` `{"words": "такси", "category": "транспорт"}`: nothing is stored, the
  answer has `asked`; reply with its question. The owner's "12 евро" → `finances_waiting`
  `{"answer": {"id": "<id>", "text": "12 евро"}}`.
- "заплатил 350 залог за электричество" → `finances_log` `{"words": "...", "kind": "deposit",
  "amount": "350", "currency": "EUR", "counterparty": "электросеть"}`; it is not an expense.
- "занял у Ани 200 евро" → `kind = "debt"`, `direction = "borrowed"`, `counterparty = "Аня"`;
  "вернул Ане 200" → `kind = "debt_back"` with the same counterparty.
- "налог 3500 динаров" → `amount = "3500"`, `currency = "RSD"`, `category = "налоги"`; when the answer
  lists `rates_missing` for RSD, fetch the NBS middle rate of that day and `finances_rate`.
- A receipt photo with no caption (a fictional shop, receipt 0042, 2026-01-14 18:05,
  total 7.15 EUR) → `finances_log` `{"words": "[фото чека]", "origin": "receipt", "amount": "7.15",
  "currency": "EUR", "category": "продукты", "counterparty": "Маркет Лилия", "source_ref": "0042",
  "photo_ref": "<archive id>", "at": "2026-01-14 18:05", "items": [{"name": "Молоко 1л",
  "quantity": "2", "amount": "2.58"}, {"name": "Хлеб", "quantity": "1", "amount": "1.39"},
  {"name": "Сыр", "quantity": "0.320", "amount": "3.68"}, {"name": "Скидка", "amount": "-0.50"}]}`;
  reply "Logged the receipt: <shop> — 7.15 EUR, 4 lines (groceries)". The same photo again → the
  tool refuses it as a duplicate; reply "This receipt is already logged".
- The owner said «продукты 7.15» at 18:10, then sends that receipt → the tool refuses it naming
  the chat record → `finances_correct` `{"id": <id>, "reason": "чек этой покупки", "origin":
  "receipt", "source_ref": "0042", "photo_ref": "<archive id>", "counterparty": "Маркет Лилия",
  "items": [...]}`.
- You ordered food on Wolt for the owner («пусть привезут поесть»); the order W-77 is delivered at
  13:40, charged 18.40 EUR → `finances_log` `{"words": "пусть привезут поесть", "origin":
  "order", "amount": "18.40", "currency": "EUR", "category": "еда вне дома", "counterparty":
  "Wolt · Fictional Bowl", "source_ref": "W-77", "at": "13:40", "items": [{"name": "Poke bowl",
  "quantity": "1", "amount": "15.90"}, {"name": "Доставка", "amount": "1.99"}, {"name": "Сервисный
  сбор", "amount": "0.51"}]}`. Placed but not yet delivered → nothing yet.
- A taxi you called, ride R-9 finished at 22:15 for 11.20 EUR → `origin = "order"`, `category =
  "транспорт"`, `counterparty = "Bolt"`, `source_ref = "R-9"`, `items = [{"name": "Центр →
  аэропорт", "amount": "11.20"}]`.
