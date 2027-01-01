# Deploying Account Desk on Debian

Run build and installation commands from `server/`. The systemd example uses `/etc/account-desk-server/server.toml`. Pass that path with `--config` before `admin` when using the installed service.

## Upgrade and local administration

Version 0.3.0-dev.26 keeps protocol 2 and schema 24. Preserve the desktop's original `User-Agent` through every proxy. Both text and rich announcements require Account Desk v2.5.0 or later. Back up the binary, configuration and database before deployment. Check `/readyz` for dev.26 and schema 24. In an isolated space, verify that a v2.4.4 peer still synchronizes without receiving announcements and that upgrading the same peer restores history. Rolling back to dev.25 will resume summary delivery to older clients.

Version 0.3.0-dev.25 uses protocol 2 and schema 24. Back up the executable, configuration and database before upgrading. The migration imports each book's last encrypted announcement, preserving the original id and timestamp. Older overwritten announcements cannot be recovered by this migration. Allow the existing device-books route to accept 5 MiB requests. Plan storage for image uploads and retained revisions. Confirm dev.25 and schema 24 at /readyz, then test legacy text, rich posts, permissions, pinning, editing and withdrawal in a disposable space. Rollback requires the matching pre-upgrade database backup and binary. Preserve later writes before restoring.

Version 0.3.0-dev.24 retains protocol 2 and schema 23. Back up the executable, configuration and database before upgrading. Forward `X-Account-Desk-Heartbeat` along with the delta and distribution headers. Check `/readyz` for dev.24 and schema 23. In an isolated space, confirm that a K7 receives an announcement on a compact heartbeat and that a K2 still receives grant changes. An older proxy that strips the new header or a rollback to the dev.23 executable restores ordinary pull responses. No database conversion or re-pairing is required.

Version 0.3.0-dev.23 retains protocol 2 and schema 23. Back up the executable, configuration and database before upgrading. Verify that `/readyz` reports dev.23 and schema 23. In an isolated space, rename a K7 from a K8 and check that the new name appears on the K7 after its next heartbeat. Older servers omit `canRenameDevices`, so clients hide the action. To roll back, restore the dev.22 executable and retain the current schema 23 database.

Version 0.3.0-dev.22 retains protocol 2 and schema 23. Back up the dev.21 executable, configuration and database. After deployment verify that `/readyz` reports dev.22 and database version 23. In an isolated space, transfer two accounts to a second device, let it leave and sync twice. Both accounts should be idle with one return event each. Accounts previously reassigned to a primary stay there. To roll back to dev.21 on a healthy schema 23 database, restore the previous executable and retain the current database.

Version 0.3.0-dev.21 keeps protocol 2 and upgrades SQLite to schema 23. Back up the binary, configuration and database before upgrading. Verify that /readyz reports database version 23. New entries in the team workspace reuse the smallest free positive number within their team. Existing entries keep their numbers, including soft-deleted entries in the audit history. Use the remote ID to identify a record across deletion and number reuse. This migration does not change encrypted device-book records or personal numbers. Restore the matching database backup with the old binary if rollback is required.

Version 0.3.0-dev.20 keeps protocol 2 and requires schema 22. Back up the executable, configuration and entire SQLite database before the migration. Upgrade the server first, verify `/readyz`, then update all clients. Forward `X-Account-Desk-Distribution` and `X-Account-Desk-Delivery` as well as the existing delta and turn headers. Include book_grants, book_copies and book_devices.badge_only in backups. Upgrades from schema 20 or earlier retain full K6 sync. Schema 21 contract devices and invitations become K2 with grants preserved. New K2 grants are empty. Run `tools/team-pair-smoke.mjs` with `QA_DISTRIBUTION_ONLY=1` using local fixtures. A rollback to an earlier server can expose the full book to K2. Suspend external memberships before any such rollback.

Version 0.3.0-dev.18 keeps protocol 2 and schema 20 from dev.17. Back up the matching executable, configuration and database before upgrading. Verify /readyz reports dev.18 and database version 20. Run tools/team-pair-smoke.mjs with QA_DELTA_ONLY=1 against a local test build, then upgrade paired clients. Check that concurrent edits converge with two patches and that pairing after a withdrawal produces a checkpoint. Devices that have not advertised delta support keep their space in compatibility mode.

Use a single server process for the in-memory write queues. Stream request bodies to the upstream immediately and forward the four original X-Account-Desk headers (Delta, Samples, Turns and Turn). Avoid logging the ticket. Buffering uploads for more than 25 seconds can cause ticket expiry. Restarting clears outstanding reservations. Clients recover by pulling again and preparing a fresh upload.

Include book_deltas in every backup. The payload column alone may be older than the advertised version. To roll back, stop writes, preserve the complete upgraded database and restore the matching pre-upgrade database and executable. Restoring the earlier copy alone loses later writes. Reconcile those writes with a compatible client before switching back.

Version 0.3.0-dev.16 keeps protocol 2 and adds optional encrypted cluster layouts in schema 19. Back up the database and binary before upgrading. Verify `/readyz` reports dev.16 and schema 19. Use two isolated clients that support cluster sharing. Enable sharing on one, sync both, verify the second sees its groups, then disable sharing and verify the shared copy disappears after sync. Older clients do not request layouts. Rollback requires the matching pre-upgrade snapshot and executable. Preserve subsequent writes before restoring.

Version 0.3.0-dev.15 keeps protocol 2 and adds the latest encrypted announcement per device book in schema 18. Back up the database and binary before upgrading. Verify /readyz reports dev.15 and schema 18. Test with a separate fixture and two clients at v2.3.0 or later. Older clients ignore announcements. Rollback requires the matching pre-upgrade snapshot and binary. Preserve writes made after the upgrade before restoring.

Version 0.3.0-dev.14 keeps protocol 2 and migrates the database to schema 17 for 90-second monitor leases. Stop writes and back up the database, configuration and executable first. Verify /readyz reports dev.14 and schema 17. Pair two test clients running 2.3.0 or later and verify exclusive assignment and release. Update all clients for coordinated polling. Earlier clients continue polling independently. Rollback requires the pre-upgrade database and matching binary. Preserve any newer changes before restoring.

Version 0.3.0-dev.13 uses protocol 2 and schema 16. Back up the instance, upgrade the server and verify `/readyz` reports dev.13. Update all paired clients before demoting a primary. Older clients reject a demotion during sync. Verify two-way role changes with test devices, account management by K7, and the ownership boundary for K6. To roll back to dev.12, stop the service and restore the previous executable with the current healthy schema 16 database. Existing role and account changes persist.

For 0.3.0-dev.11 instances, deploy 0.3.0-dev.12 to prevent cancelled requests from leaving an open SQLite write transaction in the pool. This is a server-only update with no change to protocol 2 or schema 16. Pause writes, back up the matching database, configuration and executable, then replace the executable and restart the service. Verify version 0.3.0-dev.12 on /readyz and run paired-device syncs. Check the journal for recurring transaction depth errors or discarded connections. A healthy /readyz response alone does not test the write path. To roll back to dev.11 with a healthy schema 16 database, stop the service and restore the old executable while retaining the current data and configuration. The old binary remains vulnerable to request cancellation.

For earlier schemas, back up the database before deployment. Verify that `/readyz` reports database version 16. Rolling back to an earlier schema requires restoring the pre-upgrade snapshot before starting the old binary. Existing devices have no performance data until their updated client syncs.

Back up the database, configuration and matching executable before upgrading. Normal startup migrates the SQLite schema under one write transaction. The third migration moves active token hashes to the devices table. Reverting requires the matching pre-upgrade database and configuration. The backup command skips migration and checks SQLite integrity after copying.

```sh
account-desk-server admin diagnostics
account-desk-server admin audit --team TEAM_UUID
account-desk-server admin device-list --team TEAM_UUID
account-desk-server admin token-create --team TEAM_UUID --name Observer --role viewer
account-desk-server admin device-create --user USER_UUID --label Laptop
account-desk-server admin device-revoke --device DEVICE_UUID
account-desk-server admin member-role --user USER_UUID --role operator
```

The CLI prints a new bearer token once. Keep it outside version control. Use `device-revoke` for one installation and `token-revoke --user USER_UUID` to disable a member across devices. Existing members retain the `member` role after migration. See [API roles](API.md) for access levels.

The fourth migration adds a 30-day administrative log. The audit command shows the last 100 device additions and removals, role changes, member deactivations and shared record deletions. The service logs database size and growth every 15 minutes. Requests reaching two seconds, HTTP 429 and server failures produce warnings with route templates, status and latency.

`deploy/backup.sh` requires an age recipient and executable before making the SQLite copy. It publishes completed encrypted files and cleans up temporary files on failure. Test actual decryption in an isolated environment with a separate copy of the configuration. Check the restored database with `PRAGMA integrity_check`, compare expected row counts and run a client sync against the restored service before accepting the backup.

Migration 5 adds invitations. Existing members keep their roles. Use the local CLI to check the intended member ID with `admin device-list --team TEAM_UUID` and promote the designated owner with `admin member-role --user USER_UUID --role owner`. There is no automatic promotion. Owners and administrators can issue and revoke invitations from the team page.

## Network and build

Choose one HTTPS endpoint. [Tailscale Funnel](../deploy/tailscale-funnel.md) and [Cloudflare Tunnel](../deploy/cloudflare-tunnel.md) use outbound connections. [Caddy](../deploy/Caddyfile) is an alternative for a host with a public domain. Keep the service on the loopback interface.

Build on a Linux machine with Rust and musl tools installed.

```bash
rustup target add x86_64-unknown-linux-musl
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc
export CC_x86_64_unknown_linux_musl=musl-gcc
cargo build --release --target x86_64-unknown-linux-musl --locked
```

## Install

```bash
id accountdesk >/dev/null 2>&1 || sudo useradd --system --user-group --home-dir /var/lib/account-desk-server --shell /usr/sbin/nologin accountdesk
sudo install -D -m 0755 target/x86_64-unknown-linux-musl/release/account-desk-server /opt/account-desk-server/account-desk-server
sudo install -d -o accountdesk -g accountdesk /var/lib/account-desk-server /var/log/account-desk-server
sudo install -d /etc/account-desk-server
sudo install -m 0644 deploy/account-desk-server.service /etc/systemd/system/
# Optional alternative to Cloudflare Tunnel: install Caddy with deploy/Caddyfile.
sudo install -m 0640 -o root -g accountdesk deploy/server.toml.example /etc/account-desk-server/server.toml
# edit database path + token_pepper (openssl rand -hex 32); never commit the pepper
sudo systemctl daemon-reload
sudo systemctl enable --now account-desk-server
# If using Caddy, reload it after configuring the domain.
```

Verify the service locally with `curl -fsS http://127.0.0.1:8787/readyz` before testing the chosen HTTPS endpoint.

## First team

```bash
sudo -u accountdesk /opt/account-desk-server/account-desk-server \
  --config /etc/account-desk-server/server.toml admin team-create --name "Team"
sudo -u accountdesk /opt/account-desk-server/account-desk-server \
  --config /etc/account-desk-server/server.toml admin token-create --team TEAM_UUID --name "Alice"
```

The token is printed once. Give it to the team member out of band.

## Backups

`deploy/backup.sh` uses the server's `admin db-backup` (SQLite `VACUUM INTO`), runs it as the service user, encrypts with `age`, and deletes the plaintext. Install it with `deploy/backup.env.example` (public recipient only), run it once, and verify the archive with the private key kept off-box.

```bash
sudo apt-get install -y age
age-keygen -o /root/account-desk-backup.agekey   # copy the private key off-box, then remove it
# /etc/account-desk-server/backup.env: ACCOUNT_DESK_BACKUP_AGE_RECIPIENT=age1...
sudo install -m 0755 deploy/backup.sh /usr/local/sbin/account-desk-backup
sudo sh -c '. /etc/account-desk-server/backup.env && /usr/local/sbin/account-desk-backup'
```

Cron example:

```cron
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
30 3 * * * root . /etc/account-desk-server/backup.env && /usr/local/sbin/account-desk-backup >> /var/log/account-desk-backup.log 2>&1
```

### Restore drill

On an isolated host, decrypt into an empty private directory and check the copy before testing it with matching configuration and binary. A running SQLite database can have a live WAL. Use the backup command for a consistent snapshot.

```bash
umask 077
work=$(mktemp -d)
age -d -i /path/to/backup.agekey -o "$work/team.sqlite" /path/to/team-YYYYMMDD-HHMMSS.sqlite.age
sqlite3 "$work/team.sqlite" 'PRAGMA integrity_check'
```

## Schema upgrades and local recovery

Starting with 0.2.0-dev.1, an upgrade of an existing on-disk database first takes the SQLite writer lock. A separate read-only connection copies the committed database, including WAL changes, into a private directory next to the database. The server checks SQLite integrity and the original schema version before applying migrations. A failed backup prevents migration. A fresh database and a restart on the same schema skip this step.

Look for `migration_snapshot_verified pre-v8-to-v9-<uuid>/snapshot.sqlite` in the service journal. Only `snapshot.sqlite` has passed verification. The directory is mode 0700 on Linux. Keep this local copy private and retain independent encrypted backups of the database and matching configuration. A local migration snapshot shares the live disk's failure risks.

The same migration guard applies to administrative commands that open an older database. Use `admin db-backup` for an explicit pre-upgrade copy that leaves the schema untouched. Test recovery on an isolated **copy** of the snapshot. Check the original schema version, integrity, team membership and a new upgrade before using a snapshot for rollback. Preserve any newer writes before reverting. Replacing the binary alone cannot downgrade a database.

For separate development instances, check the target unit, executable, configuration and database paths before deployment. The repository's default `deploy.sh` and backup job target the main service. Use the operator's development-specific paths and service controls instead.

## Health and limits

```bash
curl -fsS https://team.example.com/healthz
journalctl -u cloudflared -n 100 --no-pager
journalctl -u account-desk-server -n 100 --no-pager
systemctl status account-desk-server
```

- systemd `MemoryMax=256M` keeps a runaway service from taking down the 2 GB host.
- `/etc/systemd/journald.conf`: set `SystemMaxUse=200M` and restart journald.
- Add a cron/Uptime check for `/healthz` and disk usage.
- Set log and backup retention limits appropriate for the host.

## Rollback

1. Stop the service.
2. Restore the previous binary from `/opt/account-desk-server/account-desk-server.previous`.
3. If the schema changed, preserve the new database and its WAL files separately, then restore the matching pre-deploy database and configuration. For dev.12 to dev.11 on schema 16, keep the healthy live data.
4. Start and check `/healthz` + SSE.

Never roll back a database after a newer client wrote data without a verified backup.
