# Trackers & Userscript

## Configuration

Add trackers from **+ Add tracker**, **Settings → Import** (Prowlarr/Jackett), **Settings → qBittorrent**, or by editing `config/trackers.yml` (hot-reloaded). See [trackers.example.yml](../trackers.example.yml).

- `id`: unique lowercase identifier (`1–40` chars).
- `url` / `host`: site link and optional hostname override for the userscript.
- `announce_urls`: announce hostnames matched against qBittorrent torrents (passkeys stripped).
- `activity_mode`: `login`, `download`, `either`, or `both`.
- `inactivity_days`: `1–3650` days; `alert_at_pct`: `0.40–0.95`.
- `immune` / `snooze_until`: suppress alerts permanently or until a date (`YYYY-MM-DD`).
- `discreet` / `alias`: mask tracker name in notifications and `/api/summary`.

## Userscript

Install from **Settings → Userscript** after setting `STATUS_URL`. The script observes pages locally and reports `visit`, `auth`, `veto`, or `blind` to `/ping`.

If a site has no logout link in the DOM, set `auth_sel` to a CSS selector visible only when signed in, or confirm the suggestion shown on the dashboard.
