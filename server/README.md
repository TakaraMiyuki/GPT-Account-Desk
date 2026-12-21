# Account Desk Team Sync Server

Personal multi-device spaces use device protocol 2 starting with 0.3.0-dev.4. See [device workflows](../docs/DEVICE_SPACE.md) and [wire changes](docs/API.md#personal-device-books-protocol-2). Version 0.3.0-dev.5 adds optional encrypted device summaries in schema 0012 and accepts a claim that keeps the previous manager. Version 0.3.0-dev.6 adds multiple primary devices and temporary access suspension in schema 0013. Version 0.3.0-dev.7 adds interruption recovery for joins and exits in schema 0014. Version 0.3.0-dev.8 limits device names to 12 UTF-8 bytes and normalizes older labels in schema 0015. Version 0.3.0-dev.9 supports direct confirmation of local claims by permanent devices with no further schema changes. Version 0.3.0-dev.10 adds device colors in schema 0016 and allows idle ownership. Version 0.3.0-dev.11 advertises support for clearing claims without a database migration. Version 0.3.0-dev.12 protects SQLite write transactions against request cancellation during BEGIN IMMEDIATE. Version 0.3.0-dev.13 adds peer primary role changes, full K7 account administration and K6 administration of managed accounts. Protocol 2 and schema 0016 are unchanged. Back up the database and upgrade the server before the paired clients.

Account Desk supports graded teams through database migration 0009. After a backup and an upgrade, an existing owner can explicitly activate the new directory from the client. Activation invalidates previous invites and closes legacy APIs for that team. The new directory stores masked labels, matching fingerprints, grants, quota and per-device cumulative estimates. It does not accept sign-in material. See [rollout and access rules](../docs/TEAM_SYNC.md). Legacy endpoints described below apply only to teams that have not activated grades.

## Requirements

- Rust 1.100+
- SQLite (bundled through `sqlx`)
- For production: HTTPS reverse proxy (Caddy) and a non-root systemd service

## Quick start

Run these commands in `server/`. For a local test, set `database` to a writable path such as `./team.sqlite`. Replace `TEAM_UUID` with the ID printed by `team-create`.

```bash
cp deploy/server.toml.example server.toml
# edit server.toml, generate token_pepper with: openssl rand -hex 32

cargo run -- --config server.toml admin team-create --name "My Team"
cargo run -- --config server.toml admin token-create --team TEAM_UUID --name "Alice" --role owner
cargo run -- --config server.toml admin account-list --team TEAM_UUID
cargo run -- --config server.toml serve
```

The token is printed once. Store it in the Account Desk client; it is only stored as an HMAC on the server.

Health check: `curl http://127.0.0.1:8787/healthz`

## API (v1)

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/v1/team` | team and member identity, role, capabilities, current markers and event floor |
| PUT | `/v1/me/usage` | replace the caller's last login selection without excluding other members |
| POST | `/v1/accounts/secrets` | fetch selected encrypted revisions |
| PATCH | `/v1/me` | update the caller's display name |
| POST | `/v1/accounts` | create shared account metadata + optional encrypted bundle |
| PATCH | `/v1/accounts/{id}` | update metadata/identity/encrypted bundle (revision-checked) |
| GET | `/v1/accounts` | snapshot with latest observation; `?include=secret` adds ciphertext |
| DELETE | `/v1/accounts/{id}` | owner/admin tombstone |
| POST | `/v1/observations` | batch status/quota (latest wins) |
| GET | `/v1/events?since=` | polling fallback |
| GET | `/v1/stream` | SSE (`Last-Event-ID`, heartbeat) |
| GET | `/healthz` | health |

All authenticated requests use `Authorization: Bearer <token>`. Request bodies reject unknown fields; observations never contain credentials. See [docs/API.md](docs/API.md).

## Security model (Phase 3)

- The server sees masked labels, plan, connection state, quota, timestamps, and opaque credential ciphertext.
- It never sees `password`, `totp`, `notes`, full email, `user_id`, or local Codex profile data in plaintext. The team key used for AES-256-GCM is held only by clients and is never sent to the server.
- Members can maintain shared account metadata and credentials. Deletion requires the creator with member access or a team admin or owner. Observers and operators only see metadata and observations. See [role details](docs/API.md). Credential bundles use optimistic revision checks.
- Tokens are stored as HMAC-SHA256 with a server-side pepper.
- TLS is terminated by Caddy; the service binds `127.0.0.1:8787`.
- SQLite backups contain metadata and encrypted bundles; still encrypt them at rest.

## Operations

See [docs/DEPLOY.md](docs/DEPLOY.md) for upgrades, systemd, HTTPS options, encrypted backups and restore drills.

## Layout

```text
crates/protocol/   wire types shared contract (vendor a matching copy in the client)
crates/server/     Axum app, SQLite, auth, SSE, CLI
migrations/        schema
deploy/            systemd, Caddy, backup/deploy scripts
docs/              API and deployment notes
```
