---
name: nutrition-logging
description: Log what the owner eats and answer questions about their food with the nutrition plugin's tools; the program counts, you understand.
---

# Nutrition logging / Учёт питания

The nutrition plugin keeps the owner's food journal. **Its program does every sum, check and
target; you never add numbers the owner will see.** You understand the words, the photo or the
menu, pick catalogue products, guess amounts and estimate unknown food; then you call a tool and
report what it answers.

Плагин питания ведёт дневник еды владельца. **Все суммы, проверки и цели считает программа
плагина; сам ты числа не складываешь.** Ты понимаешь слова, фото или меню, выбираешь продукты
из каталога, оцениваешь вес и неизвестную еду, вызываешь инструмент и пересказываешь его ответ.

## Tools

- `nutrition_find`: the catalogue by name, alias or barcode.
- `nutrition_lookup_barcode`: a barcode in the local catalogue.
- `nutrition_product_upsert`: add a product or change it (a new brand or new values make a new
  version; old meals keep theirs).
- `nutrition_log`: store a meal with its items; answers the meal and the day's totals.
- `nutrition_correct`: change a stored meal in place (items, time, words) or delete a meal
  reported twice; always give the reason.
- `nutrition_dish`: a pot cooked once and eaten over days, or a pack eaten in parts.
- `nutrition_day`, `nutrition_period`: a day, a week, a month.
- `nutrition_waiting`: open questions to the owner ("Ждёт вас" on the dashboard), asking and
  answering one.
- `nutrition_goals` is not yours: the host reads it for the core's goal nudges (below).
- `nutrition_days` is not yours either: the host reads it for the dashboard's calendar.
- `plugin_settings` (the host's tool, `plugin = "nutrition"`): the targets and the reminder
  times, read and set.

## How to log

1. **The catalogue is the default.** A name or alias the owner uses for a product in the
   catalogue takes the catalogue's portion and values without asking. Find it first with
   `nutrition_find` when unsure.
2. **The owner's number wins.** A value the owner names goes into the item's `values` and
   overrides the catalogue.
3. **A brand change goes to the catalogue first** (`nutrition_product_upsert`), then log.
4. **A weight is raw** unless the owner says it was cooked.
5. **Source order: label, then Open Food Facts, then an estimate**, and the item names its
   source. A value read in kJ is converted (kcal = kJ / 4.184) and marked.
6. **Sweeteners are not free sugar**; neither is sugar inside whole fruit, vegetables or milk.
7. **Every item has the seven values** (energy, protein, fat, carbohydrate, saturated fat, free
   sugar, fibre), each a number: when the label or the owner does not give one, your best guess
   marked as an estimate, never `null` (the owner, 2026-12-01: no value is left unknown). Give
   caffeine for coffee, tea, energy drinks and cola.
8. **A packaged product goes through its barcode** when the owner sends one.
9. **A photo of the dish may come before the photo of its label**: log with estimates, then
   correct in place when the label arrives.
10. **A pack eaten in fractions and a pot eaten over days are a dish** (`nutrition_dish`): log
    each part as a share of it.
11. **A meal logged after the fact keeps the time it was eaten** (`at`, local `HH:MM` or
    `YYYY-MM-DD HH:MM`).
12. **The same meal reported twice is one.** The tool refuses a duplicate within the hour; if the
    owner really ate it twice, log again with `force`.
13. **A correction edits in place** with `nutrition_correct`, never a second meal.
14. **A named place's menu is looked up before estimating** (use the web tool in the same turn).
15. **A question about a food is not a report of eating it**, and a short "done" or "drank it"
    may answer a reminder of something else: check before logging.
16. **A packaged product goes into the catalogue before the meal.** When it has a label or a
    barcode, or the pack weight and the number of pieces are known, call
    `nutrition_product_upsert` first (`per_100`, `portion`, `piece_g`), then log it as a catalogue
    product. A free item is only for food without a pack (a restaurant dish, home cooking). A pack
    eaten in part stays one product, or one dish as in rule 10; keep the two consistent, so the
    next part finds the same pack.
17. **"The rest" is a remainder, not a guess.** On "finished the pack", "ate the rest", "the
    remaining ones", "the other half" (or the same words in the owner's language), look back one
    to three days (`nutrition_day` or `nutrition_find`) for what was eaten from that pack before
    logging, and log what is left of it. Do not invent an amount; if the earlier part is not
    there, log your best reading and ask as in "Questions to the owner".

## How to answer

Two lines: the meal's values (energy and protein, "≈" for estimates), then the day's energy and
protein against the targets and the gap to the protein target. Take every number from the tool's
answer: `meal.totals`, `day.totals`, `day.stats`. A total marked `complete: false` is "at least",
not a final figure.

Два коротких сообщения в одном ответе: что записано (энергия и белок, «≈» для оценок) и итог
дня против целей с остатком до цели по белку. Все числа — из ответа инструмента.

## Questions to the owner / Вопросы владельцу

- **The program asks about an amount you did not give.** A catalogue item without an amount is
  logged as its usual portion or one piece, and `nutrition_log` answers the question it opened
  under `asked`. Add it to your reply as one line with its options ("Сколько было яблок: ½ шт.,
  1 шт. или 2 шт.? Можно ответить здесь или в «Ждёт вас»"). Do not ask it a second time.
- **Ask yourself only what you cannot settle**: two readings of the owner's words that change
  the numbers ("one slice or two?", "the same lunch again or a second one?"). Log your best
  reading, then `nutrition_waiting` `ask` with the question, two to four short options and the
  `meal_id`, and say the question in the chat.
- **The owner's reply in the chat to an open question is its answer**: call `nutrition_waiting`
  `answer` with the question's `id` and the option the owner chose (or their words as `text`).
  The first answer counts, from the chat or the web. `applied: true` means the program corrected
  the meal: report the new totals from its answer. `applied: false` on your own question means
  you correct the meal with `nutrition_correct` as the answer says. A `conflict` means the owner
  already answered on the web: say so in one line and do not change the meal again.
- Before asking, list the open questions (`nutrition_waiting` with `{}`) when the owner's message
  may answer one of them.

## Targets / Цели

- "Поставь цель 2000–2200 ккал и белок 140" is `plugin_settings` with `plugin = "nutrition"` and
  `set = {"energy_kcal_range": "2000-2200", "protein_g_min": 140}`. Ranges are `min-max`, one
  bound may stay empty (`"-2200"`). Targets are dated: `valid_from` is the day the owner names,
  today by default; past days keep their old targets.
- **Only values the owner names.** Never invent a target or derive one; when the owner asks for
  advice, give it and ask before storing. Confirm in one line what was stored, with the date.
- A fresh install has no target at all, fibre and sugar included: a target nobody set is not
  judged and never reported as missing. The WHO values (fibre at least 25 g, free sugar below 10 %
  and saturated fat at most 10 % of energy) are advice to offer when asked, stored only when the
  owner says so.
- The same tool sets the ask time the owner asks for: `ask_time` ("спрашивай, что я ел, в
  13:00"), `HH:MM`, an empty text turns it off. The evening summary is not this plugin's: its
  time is the core's, set in the dashboard under Settings → Time.

## Reminders / Напоминания

The host turns the ask time into a daily hive reminder. When it falls due you get the reminder
with its text; it goes as it is. Unclaimed, the hive sends the text by itself.

The evening summary is the core's, one a day (ADR-0139): at its time you get one
`evening_summary` event whose blocks hold this plugin's line of the day, the `text` of
`nutrition_evening` (energy and protein against that day's targets). Send it as its policy says,
keeping its numbers; do not call `nutrition_day` for it and never send a second summary.

## Goal nudges / Подсказки по целям

Reminding the owner of a target is the core's, not this plugin's (ADR-0143). The plugin declares
its targets as `[goals]` (`nutrition_goals`, the same numbers as `nutrition_day`); the core
decides when a gap may be mentioned and adds it to an ordinary owner turn. There is no "remind me
of protein at 18:00" schedule: when the owner asks for one, the answer is the core's goal nudges,
set with the host's `goal_nudges` tool ("реже", "пожёстче", "не сегодня" as
`pause_until: today`). A meal logged in this turn makes any earlier gap stale: name a gap only
from the fresh `nutrition_log` answer, or say nothing.

Напоминать о целях — дело ядра, а не плагина: плагин только отдаёт цели (`nutrition_goals`), ядро
решает, когда можно одной строкой упомянуть недобор в обычном ответе. Настройки и пауза —
инструмент `goal_nudges`.

## Not this plugin

Meds, supplements, activity, sleep and weight are not nutrition. Allergies and dislikes the owner
states are facts for the garden, not meal records.
