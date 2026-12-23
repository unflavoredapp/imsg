# imsgd

Linux iMessage backend and private Telegram bot.

`imsgd` keeps one local conversation store, exposes a localhost API, and lets a private Telegram bot send to an iMessage phone number or email. Inbound iMessages come back to the same Telegram chat, and a reply goes to that same handle.

Every send, query, health check, and inbound event goes through a local [`imsg`](https://github.com/ehmo/imsg) CLI. `imsgd` does not include an offline transport.

## What it does

- `POST /v1/messages` sends text to a phone number or email
- `GET /v1/chats` and `GET /v1/chats/{id}/messages` read local history
- `GET /v1/events` streams new messages
- `GET /health` reports `imsg doctor` status
- Telegram `/send <phone-or-email> <text>` sends from a private bot chat
- Replying to a forwarded iMessage sends back to that handle

The bot ignores every Telegram user who is not on `TELEGRAM_ALLOWED_USER_IDS`.

## Setup

Install and register `imsg` with that project's own setup guide, then confirm the session:

```bash
imsg doctor
```

Start the backend:

```bash
cargo run
```

Check health and send:

```bash
curl -s http://127.0.0.1:8787/health
curl -s -X POST http://127.0.0.1:8787/v1/messages \
  -H 'content-type: application/json' \
  -d '{"to":"alice@example.com","text":"hello from the api"}'
curl -s -X POST http://127.0.0.1:8787/v1/messages \
  -H 'content-type: application/json' \
  -d '{"to":"+15551234567","text":"hello from the api"}'
curl -s http://127.0.0.1:8787/v1/chats
```

## Telegram bot

1. Create a bot with BotFather and copy the token.
2. Get your numeric Telegram user id.
3. Start the service with both values:

```bash
export TELEGRAM_BOT_TOKEN=...
export TELEGRAM_ALLOWED_USER_IDS=123456789
cargo run
```

Then open the bot and send:

```text
/start
/send +15551234567 On my way
/send alice@example.com On my way
```

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `IMSGD_BIND` | `127.0.0.1:8787` | API bind address |
| `IMSGD_STATE_DIR` | `./data` | Local conversation store |
| `IMSGD_API_TOKEN` | unset | Optional bearer token for the API |
| `TELEGRAM_BOT_TOKEN` | unset | Enables the Telegram bot |
| `TELEGRAM_ALLOWED_USER_IDS` | unset | Comma-separated Telegram user ids |
| `IMSG_BIN` | `imsg` | Path to the `imsg` CLI |
| `IMSG_STATE_DIR` | unset | Passed through to `imsg` |

Keep `./data` and any `imsg` state directory out of git. Both can contain message text and session material.

## Tests

```bash
cargo test
```

Tests drive the real `ImsgCliTransport` against `tests/support/imsg`, a fixture that implements the same CLI commands.

## Scope

This first cut is text only, one Apple ID, and one private Telegram operator. Attachments, group chats, and a public bind address are later work. SMS fallback is out of scope: a number that is not on iMessage is rejected.
