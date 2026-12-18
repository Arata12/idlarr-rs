# Setup & Environment

## Environment Variables

| Name | Default | Purpose |
| --- | --- | --- |
| `PUID` | `1001` | Container user ID (build arg) |
| `PORT` | `8080` | Internal HTTP port |
| `IDLARR_DB` | `/data/idlarr.db` | SQLite database path (WAL, 5 s busy timeout) |
| `IDLARR_CONFIG` | `/config/trackers.yml` | Tracker config YAML |
| `IDLARR_BACKUP_DIR` | `/data/backups` | Daily backup directory |
| `IDLARR_BACKUP_KEEP` | `14` | Backup retention in days (`0` disables) |
| `TZ` | `UTC` | Initial timezone |
| `STATUS_URL` | empty | Public base URL |
| `IDLARR_TOKEN` | generated | Fixed userscript token. Leave unset to allow rotation and reinstall after rotating |
| `IDLARR_TRUST_PROXY` | off | Trust forwarded IPs for login limits (`1`, `true`, `yes`) only behind a proxy that overwrites client IP headers |
| `IDLARR_DEDUPE_HOURS` | `12` | Event dedupe window |
| `IDLARR_NOTIFY_URLS` | empty | Comma-separated notification URLs |
| `IDLARR_RESET_AUTH` | off | Set to `1` for one boot to clear UI login |

## Sign-in

Configure **None**, **Forms**, or **Basic** in **Settings → Sign-in**. To reset a forgotten password, start once with `IDLARR_RESET_AUTH=1`, then remove it and restart.

## Backups

Daily backups are written to `/data/backups/idlarr-YYYY-MM-DD.db` (`0600`). To restore, stop the container, copy the backup over `data/idlarr.db`, restore ownership and `0600` permissions, and start again.
