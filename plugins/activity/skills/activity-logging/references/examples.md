# Examples (fictional)

This owner writes Russian: his words and his kinds stay as he says them. Ask and answer in his
language.

| The owner says | The call |
|---|---|
| «сделал 30 отжиманий» | `activity_log {words: "сделал 30 отжиманий", kind: "отжимания", amount: "30"}` |
| «прошёл сегодня 8500 шагов» | `activity_log {words: …, kind: "шаги", amount: "8500"}` |
| «пробежал 5,2 км утром» | `activity_log {words: …, kind: "бег", amount: "5.2", at: "08:00"}` (a new kind: `unit: "km"`) |
| «20 приседаний» (no such kind) | `activity_log {…, kind: "приседания", amount: "20", unit: "count"}` → `asked`; ask "A new kind: squats, times?" |
| «да» (to that question) | `activity_waiting {answer: {id: "<asked.id>", text: "да"}}` |
| «цель 100 отжиманий в день» | `activity_goal_set {kind: "отжимания", period: "day", min: 100}` |
| «сколько я отжимался на этой неделе?» | `activity_period {week: true}`, read `sums` |
| «ещё 30 отжиманий» right after 30 | `activity_log` refuses `duplicate`; ask whether it was another set, then `force: true` |
