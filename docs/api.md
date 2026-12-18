# HTTP API

All endpoints use JSON unless noted. When sign-in is enabled, management routes require a session cookie or HTTP Basic auth.

## Read-only Monitoring

Send the API key from **Settings → API** via `X-Api-Key` or `?apikey=`.

| Route | Description |
| --- | --- |
| `GET /api/summary` | Counts, `worst`, `soonest_deadline`, `last_check`, `version` (with discreet redaction) |
| `GET /api/status` | Worst first, including `qbit_seeding_count` and `qbit_error_count`. API keys mask discreet rows |
| `GET /api/history/{id}?limit=5` | Recent `auth` and `download` events (`limit` 1–25) |

## qBittorrent

| Route | Description |
| --- | --- |
| `GET /api/qbit` | Current config (`url`, `username`, `has_password`, `enabled`, `sync_minutes`, `ignore_zero_downloaded`, `last_sync`) |
| `POST /api/qbit` | Save `url`, `username`, `password`, `clear_password`, `enabled`, `sync_minutes`, `ignore_zero_downloaded` (default `false`) |
| `POST /api/qbit/test` | Test settings without saving. Returns `ok`, `version`, `torrent_count`, `announce_count` |
| `GET /api/qbit/announces` | Hosts, counts, last download, linked tracker or `suggested_tracker_id` and `suggested_tracker_name` |
| `POST /api/qbit/import` | Import new trackers or link `announce_host` to `link_tracker_id` |
| `POST /api/qbit/sync` | Run an immediate sync |

## Management & Reporting

| Route | Description |
| --- | --- |
| `GET /` | Dashboard |
| `GET /healthz` | Public health check (`ok`, `version`, `trackers`) |
| `GET /idlarr.user.js` | Generated userscript (UI session or `?token=`) |
| `POST /ping` | Userscript ingest (`Authorization: Bearer <token>`, kinds: `auth`, `visit`, `blind`, `veto`) |
| `GET/POST /login`, `POST /logout` | Session login/logout |
| `GET/POST /api/auth` | Read or update UI sign-in (`none`, `forms`, `basic`) |
| `POST /api/apikey` | Regenerate read-only API key |
| `POST /api/token` | Rotate userscript token and return `token_rotated`, `script_url` (409 if set by environment) |
| `POST /api/tracker` | Add tracker |
| `DELETE /api/tracker/{id}` | Remove tracker |
| `POST /api/limit/{id}` | Update tracker fields |
| `POST /api/mark/{id}` | Record manual `auth` or `download` |
| `POST /api/unmark/{id}` | Undo latest manual mark. `{"all":true}` removes the latest login or download from any source |
| `POST /api/mute/{id}` | Mute/unmute tracker |
| `POST /api/blind/{id}` | Answer `yes` or `no` to `can't tell` prompt |
| `POST /api/import` | Preview or apply Prowlarr/Jackett import |
| `GET/POST /api/config` | Download or restore `trackers.yml` |
| `POST /api/settings` | Update `defaults` in `trackers.yml` |
| `POST /api/check` | Run daily check immediately |
| `GET/POST /api/notify` | List or add notification destinations |
| `POST/DELETE /api/notify/{id}` | Update or remove destination |
| `POST /api/notify/{id}/test` | Test one destination |
| `POST /api/test-notify` | Test all enabled destinations. Any failure returns 502 with masked details |
