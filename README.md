# idlarr-rs

[![tests](https://github.com/Arata12/idlarr-rs/actions/workflows/tests.yml/badge.svg)](https://github.com/Arata12/idlarr-rs/actions/workflows/tests.yml)
[![publish](https://github.com/Arata12/idlarr-rs/actions/workflows/publish.yml/badge.svg)](https://github.com/Arata12/idlarr-rs/actions/workflows/publish.yml)

Passive private-tracker inactivity watchdog written in Rust, originally inspired by [b00pb0p/idlarr](https://github.com/b00pb0p/idlarr).

Tracks logins from a browser userscript and downloads from qBittorrent WebUI. Never contacts trackers directly.

## Docker Compose

Multi-arch images (`linux/amd64`, `linux/arm64`) are published to GHCR:
- `ghcr.io/arata12/idlarr-rs:latest`
- `ghcr.io/arata12/idlarr-rs:edge`

```yaml
services:
  idlarr:
    image: ghcr.io/arata12/idlarr-rs:edge
    container_name: idlarr
    restart: unless-stopped
    ports:
      - "8099:8080"
    volumes:
      - ./data:/data
      - ./config:/config
    environment:
      TZ: "UTC"
      STATUS_URL: "http://localhost:8099"
```

```sh
mkdir -p data config
sudo chown 1001 data config
docker compose up -d
```

Or build locally:

```sh
mkdir -p data config
PUID=$(id -u) docker compose up -d --build
```

Open `http://localhost:8099` and add trackers from the UI, Prowlarr/Jackett import, or qBittorrent discovery.

## Activity Modes

| Mode | Governing deadline | Logged-out warning |
| --- | --- | --- |
| `login` | Last login + `inactivity_days` | Enabled |
| `download` | Last download + `download_days` (defaults to `inactivity_days`) | Disabled |
| `either` | Later deadline | Suppressed for 3 days after a download |
| `both` | Earlier deadline, including alerts on a single recorded clock | Enabled |

## qBittorrent

Configure in **Settings → qBittorrent**:

1. Set the WebUI URL and credentials, then click **Test**.
2. Click **Discover** to list announce hostnames from your torrents.
3. Import new trackers or link announce hosts to existing trackers.
4. Enable periodic sync or click **Sync now**.

## Notifications

Configure in **Settings → Notifications** or via `IDLARR_NOTIFY_URLS`:

| URL format | Target |
| --- | --- |
| `ntfy://TOPIC` | ntfy.sh |
| `ntfy://HOST/TOPIC`, `ntfys://HOST/TOPIC?token=TOKEN` | Self-hosted ntfy |
| `discord://WEBHOOK_ID/WEBHOOK_TOKEN` | Discord webhook |
| `tgram://BOT_TOKEN/CHAT_ID` | Telegram |
| `pover://USER_KEY@APP_TOKEN` | Pushover |
| `gotify://HOST/TOKEN`, `gotifys://HOST/TOKEN` | Gotify |
| `webhook://HOST/PATH`, `webhooks://HOST/PATH`, `http(s)://...` | JSON POST |
| `apprise://HOST/KEY`, `apprises://HOST/KEY` | Apprise API |

## Docs

- [Setup & environment](docs/setup.md)
- [Trackers & userscript](docs/trackers.md)
- [HTTP API](docs/api.md)
- [Troubleshooting](docs/troubleshooting.md)

## Development

```sh
cargo test --locked
cargo build --release --locked
```

[MIT License](LICENSE)
