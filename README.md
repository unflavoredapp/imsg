# imsgd

Linux iMessage backend and private Telegram bot.

`imsgd` keeps one local conversation store, exposes a localhost API, and lets a private Telegram bot send to an iMessage phone number, email, or group. Inbound iMessages come back to the same Telegram chat, and a reply goes to that same destination.

Every send, query, health check, and inbound event goes through a local [`imsg`](https://github.com/ehmo/imsg) CLI.

## What it does

- Send text, link previews, photos, and files
- Receive text, attachments, reactions, edits, unsends, typing, delivery, and read receipts
- Reply to a forwarded iMessage, including `/react`, `/edit`, and `/unsend`
- `/group` for a comma-separated set of handles
- `/history`, `/alias`, and `/aliases`
- `/allow` to add another Telegram user
- Setup watch alerts when `imsg doctor` is unhealthy or registration is within 14 days of expiry
- Local API requires `Authorization: Bearer <token>`
- `/` serves the iMsgAgent panel, and `/public/status` reports registration state without message contents

The bot ignores every Telegram user who is not on the allowlist.

## Setup

Install and register `imsg` with that project's own setup guide, then confirm the session:

```bash
imsg doctor
```

Start the backend:

```bash
cargo run
```

If `IMSGD_API_TOKEN` is unset, `imsgd` creates one in the state directory as `api_token`.

## Telegram bot

```bash
export TELEGRAM_BOT_TOKEN=...
export TELEGRAM_ALLOWED_USER_IDS=123456789,987654321
cargo run
```

Then open the bot and send `/start`. If the Apple Account is not connected, the welcome message includes a Connect Account button. After registration it shows the enabled checklist.

```text
/send +15551234567 On my way
/send alice@example.com On my way
/group alice@example.com,+15551234567 Hello both
/alias mom +15551234567
/history mom
```

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `IMSGD_BIND` | `127.0.0.1:8787` | API bind address |
| `IMSGD_STATE_DIR` | `./data` | Local conversation store |
| `IMSGD_API_TOKEN` | generated | Bearer token for the API |
| `TELEGRAM_BOT_TOKEN` | unset | Enables the Telegram bot |
| `TELEGRAM_ALLOWED_USER_IDS` | unset | Comma-separated Telegram user ids |
| `IMSG_BIN` | `imsg` | Path to the `imsg` CLI |
| `IMSG_STATE_DIR` | unset | Passed through to `imsg` |

Keep the state directory and any `imsg` state directory out of git.

## Tests

```bash
cargo test
```

## Scope

SMS fallback is out of scope: a number that is not on iMessage is rejected.
