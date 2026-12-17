# Troubleshooting

## Userscript

Run `__idlarr()` in the browser console on the tracker site:

| Output | Cause |
| --- | --- |
| `logoutFound: false`, `candidates` non-empty | Heuristic missed logout control — set `auth_sel` in **Detect** |
| `candidates: []` | No logout link in DOM — confirm suggestion on dashboard or set `auth_sel` |
| `isAuthed: true`, nothing recorded | Local debounce or `401` token mismatch in console |
| `visiblePasswordFields: 1` | Single visible password field vetoed auth |
| `__idlarr is not defined` | Host not matched — check `host` and update the userscript |

## qBittorrent

- **Connection refused**: inside Docker, `localhost` is the `idlarr` container; use the qBittorrent service name or LAN IP.
- **403 Forbidden**: check WebUI credentials or subnet whitelist.
- **Not updating**: check **Discover** to verify the announce host matches `announce_urls` and `activity_mode` is `download`, `either`, or `both`.

## Database Restore

```sh
docker compose stop
cp data/backups/idlarr-YYYY-MM-DD.db data/idlarr.db
chmod 600 data/idlarr.db
docker compose start
```
