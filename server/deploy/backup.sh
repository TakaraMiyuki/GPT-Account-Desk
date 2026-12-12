#!/usr/bin/env bash
set -euo pipefail
umask 077

APP=${ACCOUNT_DESK_SERVER_BIN:-/opt/account-desk-server/account-desk-server}
CONFIG=${ACCOUNT_DESK_SERVER_CONFIG:-/etc/account-desk-server/server.toml}
OUT=${ACCOUNT_DESK_BACKUP_DIR:-/var/backups/account-desk-server}
SERVER_USER=${ACCOUNT_DESK_SERVER_USER:-}
STAMP=$(date +%Y%m%d-%H%M%S)
FINAL="$OUT/team-$STAMP.sqlite.age"

if [ -z "${ACCOUNT_DESK_BACKUP_AGE_RECIPIENT:-}" ] || ! command -v age >/dev/null 2>&1; then
    echo "configure ACCOUNT_DESK_BACKUP_AGE_RECIPIENT and install age before backup" >&2
    exit 1
fi
if [ -e "$FINAL" ]; then
    echo "backup already exists" >&2
    exit 1
fi
mkdir -p "$OUT"
WORK=$(mktemp -d "$OUT/.team-backup.XXXXXXXX")
BASE="$WORK/team.sqlite"
trap 'rm -f -- "$BASE" "$BASE.age" "$BASE-journal" "$BASE-wal" "$BASE-shm"; rmdir -- "$WORK"' EXIT
trap 'exit 1' HUP INT TERM
if [ -n "$SERVER_USER" ]; then
    chown "$SERVER_USER:$SERVER_USER" "$OUT" 2>/dev/null || true
    chown "$SERVER_USER:$SERVER_USER" "$WORK"
    runuser -u "$SERVER_USER" -- "$APP" --config "$CONFIG" admin db-backup --out "$BASE"
else
    "$APP" --config "$CONFIG" admin db-backup --out "$BASE"
fi

age -r "$ACCOUNT_DESK_BACKUP_AGE_RECIPIENT" -o "$BASE.age" "$BASE"
test -s "$BASE.age"
ln -- "$BASE.age" "$FINAL"

find "$OUT" -maxdepth 1 -type f -name 'team-*.sqlite.age' -mtime +30 -delete
echo "backup complete: $FINAL"
