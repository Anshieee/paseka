# Feedback: `/bug`, the summary and your approval

`paseka-feedback` (ADR-0127, ADR-0131, ADR-0134, ADR-0137) notices when the assistant let you down
and lets you tell the developers, on one rule: **nothing leaves your server without your yes to
the exact bytes.** The model cannot approve or send anything. It is on by default
(`[feedback]` in [`paseka.example.toml`](paseka.example.toml)); the install asks no question.

## What you can do in Telegram

| You send | What happens |
|---|---|
| `/bug [what went wrong]` | the assistant drafts a bug report of the last finished turn (or of the bot's message you reply with `/bug`) and shows it to you |
| a 👎 reaction on a bot message | marks that answer as bad; 👍 marks a good one |
| `/feedback` | shows the statistics waiting for your answer and the reports of failed paseka services |
| `/feedback send <hash>` | approves exactly the document with that hash and sends it to the developers' intake; repeat it after a failure |
| `/feedback no <hash>` | rejects it |
| `/insights [days]` | a local report: answers, slow turns, errors; it is not sent anywhere |

## The summary and the approval

When you send `/feedback`, and only if there is something to say, the bot shows a short summary of
the days since the last one you answered: how many answers, how many slow or failed, your 👎. It
contains numbers and classes only, no text of yours, no names, links or paths. You send
`/feedback send <hash>` to approve it, `/feedback no <hash>` to reject it; silence is no, and an
old summary expires after 7 days. A bug report, which does contain words, is approved on its own
and never goes with a summary.

When a paseka service fails, `/feedback` also offers an anonymous report of it: the paseka
version, the service, how it ended and an error class, with a short signature of the three.
Nothing of the service's journal, your host name or your data is in it. Each failure is offered
once per paseka version; one you declined, let expire or sent comes back only after an update.
It is sent and declined like any other document, by its hash, and goes only to the developers'
intake: with `feedback.endpoint = "off"` or `feedback.issue_link = true` no such report is made,
and none ever becomes a GitHub issue. If the server's event store cannot be read, `/feedback`
says so in one line and still shows the summary.

Approved documents go over one HTTPS POST to the project's intake (`feedback.endpoint`), readable
only by the developers, never to a public GitHub issue. If the intake is off or unreachable, the
bot gives you the file to forward by hand.

## Turning it down

- `feedback.share = "off"`: nothing is offered or sent; local insights still work.
- `feedback.collect = false`: nothing is collected either.
- `feedback.endpoint = "off"`: no upload; you get files to forward yourself.
