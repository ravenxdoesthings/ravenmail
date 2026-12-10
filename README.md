# Ravenmail

A small, read-only Gmail reader that runs on a home server and shows up in your
browser. It polls Gmail over IMAP and sends **Web Push** notifications for new
mail, so Firefox on your desktop can notify you even when no Ravenmail tab is
open.

- No OAuth: it signs in with a Gmail **app password**.
- No sending. Reading only; it never marks mail as read (`BODY.PEEK`).
- Rust backend (axum, SQLite) serving a static Svelte frontend.
- Reached over [Tailscale](https://tailscale.com), which also provides the
  HTTPS that Web Push requires.

```
Gmail ──IMAP──▶ ravenmail-server ──Web Push──▶ Mozilla push service ──▶ Firefox
                     │  (SQLite cache)
                     └── HTTPS via `tailscale serve` ◀── browser (UI)
```

## Requirements

- A Linux box that is always on (the "server"), with Rust (cargo) and Node + yarn
  to build.
- A Google account with **2-Step Verification** on (needed to create an app
  password; Workspace admins can disable app passwords).
- A Tailscale account (the free personal plan is enough).
- Firefox on the machine that should receive notifications.

## 1. Gmail app password

Google Account → Security → 2-Step Verification → **App passwords**. Create one
named "ravenmail". You get 16 characters; spaces don't matter.

## 2. Configuration

Everything is configured with environment variables.

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `RAVENMAIL_IMAP_USER` | yes | | Your Gmail address |
| `RAVENMAIL_IMAP_PASSWORD` | yes | | The app password |
| `RAVENMAIL_UI_PASSWORD` | yes | | Password for the web UI login |
| `RAVENMAIL_LISTEN` | no | `127.0.0.1:8080` | Address to bind. Keep it on localhost when using `tailscale serve` |
| `RAVENMAIL_DB` | no | `ravenmail.db` | SQLite file (holds cache, sessions, VAPID keys, push subscriptions) |
| `RAVENMAIL_WEB_DIR` | no | `../web/build` | Built frontend to serve |
| `RAVENMAIL_POLL_SECS` | no | `60` | IMAP poll interval |
| `RAVENMAIL_COOKIE_SECURE` | no | `0` | Set to `1` when served over HTTPS (it should be) |
| `RAVENMAIL_VAPID_SUBJECT` | no | `mailto:ravenmail@example.com` | Contact claim sent to the push service. Deliberately not your Gmail address. Set it to something real if Mozilla rejects the default |
| `RAVENMAIL_IMAP_HOST` | no | `imap.gmail.com` | IMAP server |

The API has a single shared password and no rate limiting beyond a one-second
delay per failed login. **Do not expose it to the public internet.**

## 3. Tailscale (HTTPS and access)

Web Push only works in a secure context, and a browser on another machine counts
as insecure over plain HTTP. `tailscale serve` fixes that by terminating TLS with
a real certificate for your tailnet name, so Ravenmail itself can stay bound to
`127.0.0.1`.

**On the server (Arch/CachyOS):**

```sh
sudo pacman -S tailscale
sudo systemctl enable --now tailscaled
sudo tailscale up            # prints a login URL; open it and sign in
```

**On the Windows machine:** install Tailscale from
<https://tailscale.com/download> and sign in with the **same account**.

**Once, in the admin console** (<https://login.tailscale.com/admin/dns>):

1. Make sure **MagicDNS** is enabled.
2. Under **HTTPS Certificates**, click **Enable**.

Your server now has a name like `myserver.your-tailnet.ts.net` (see
`tailscale status`).

**Publish Ravenmail over HTTPS, inside your tailnet only:**

```sh
sudo tailscale serve --bg 8080
tailscale serve status       # shows the https://… URL it is serving
```

Open that URL from any device on your tailnet. To stop serving:
`sudo tailscale serve reset`.

Notes:

- Use `serve`, **never `funnel`**. Funnel publishes the service to the whole
  internet.
- The certificate's hostname is recorded in public Certificate Transparency logs,
  so the hostname becomes discoverable. The service is still only reachable from
  inside your tailnet.
- Always keep `RAVENMAIL_COOKIE_SECURE=1` when going through `tailscale serve`.

## 4. Build and run

```sh
# frontend
cd web && yarn install && yarn build && cd ..

# backend (from server/, so ../web/build resolves)
cd server
RAVENMAIL_IMAP_USER=you@gmail.com \
RAVENMAIL_IMAP_PASSWORD='xxxx xxxx xxxx xxxx' \
RAVENMAIL_UI_PASSWORD='something-long' \
RAVENMAIL_COOKIE_SECURE=1 \
cargo run --release
```

Tip: prefix the command with a space or use `read -s` to keep the password out of
your shell history. Then open the Tailscale URL from step 3.

For frontend development, run `yarn dev` in `web/` (port 5173, proxies `/api` to
`127.0.0.1:8080`) alongside the backend.

## 5. Enable notifications

1. Open the app in Firefox and sign in.
2. Click **Enable notifications** and allow the browser prompt.
3. Click **Test**. The line under the buttons says `Sent 1` on success, or
   `Sent 0, failed: …` with the reason.

Firefox must be running for pushes to arrive, though no Ravenmail tab needs to
be open. If Windows toasts don't appear (for example when the Windows
notification centre is misbehaving), set `alerts.useSystemBackend` to `false` in
`about:config` to use Firefox's own popups.

## 6. Run it on boot (systemd user service)

```sh
# install the binary and the frontend
cargo build --release --manifest-path server/Cargo.toml
install -Dm755 server/target/release/ravenmail-server ~/.local/bin/ravenmail-server
mkdir -p ~/.local/share/ravenmail && rm -rf ~/.local/share/ravenmail/web
cp -r web/build ~/.local/share/ravenmail/web

# secrets, readable only by you
install -dm700 ~/.config/ravenmail
install -m600 /dev/null ~/.config/ravenmail/env
$EDITOR ~/.config/ravenmail/env
```

`~/.config/ravenmail/env` contains plain `KEY=value` lines, with no `export` and
no quotes needed:

```
RAVENMAIL_IMAP_USER=you@gmail.com
RAVENMAIL_IMAP_PASSWORD=xxxxxxxxxxxxxxxx
RAVENMAIL_UI_PASSWORD=something-long
```

Then install and start the unit:

```sh
install -Dm644 deploy/ravenmail.service ~/.config/systemd/user/ravenmail.service
systemctl --user daemon-reload
systemctl --user enable --now ravenmail
loginctl enable-linger "$USER"      # start at boot even when not logged in
journalctl --user -u ravenmail -f   # logs
```

To update: rebuild, re-run the two `install`/`cp` steps above, then
`systemctl --user restart ravenmail`.

## How it works

- **Sync:** every `RAVENMAIL_POLL_SECS` it opens an IMAP session, lists INBOX
  UIDs newer than the last one seen and stores their headers in SQLite. The first
  run imports only the latest 200 messages and doesn't notify. If Gmail changes
  the mailbox's `UIDVALIDITY`, the cache is rebuilt.
- **Bodies** are fetched on demand when you open a message, then cached. HTML mail
  renders in a sandboxed iframe with no scripts, and remote images stay blocked
  until you ask for them.
- **Push:** the server creates a VAPID keypair on first run (stored in the DB).
  Each new unread message is sent to every saved browser subscription,
  encrypted end to end, so the push service sees only ciphertext. Payloads carry
  the sender and subject. Subscriptions that the push service reports as gone
  are deleted.
- **Auth:** one password, then a random 30-day session cookie
  (`HttpOnly`, `SameSite=Strict`) stored in SQLite.

## Back up / reset

Everything lives in the SQLite file. Deleting it regenerates the VAPID keys, so
re-click **Enable notifications** in each browser afterwards. Mail itself is never
modified or deleted by Ravenmail.
