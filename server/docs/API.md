# API v1

Base path: `/v1`. JSON fields are camelCase. Timestamps are Unix seconds.

## Authentication

```http
Authorization: Bearer acb_...
Accept: application/json
```

Missing/invalid/revoked token: `401`. Rate limit: 120 requests per token per minute (`429`).

## GET /v1/team

Protocol 2 supports both legacy teams and teams using grades. Check `workspace.gradesAvailable` for an upgrade offer and `workspace.grades === 1` for a team that has activated grades. In the latter case, use the filtered `workspace.members` and `workspace.resources` snapshot. The legacy directory, credential, observation and event endpoints are closed for that team. The stream sends change hints. Read the authorized snapshot again when it changes.

Send graded actions to `POST /v1/grades`. A successful action returns 204. Supply the current resource version for issue, number, availability, claim, assignment, withdrawal and archival. A 409 requires a fresh snapshot and review of the change. An owner must explicitly activate a team. Activation invalidates old invites and starts a separate empty directory. New members enter at K0. Invitations cannot outlive the issuer's contract, and renewing the contract does not extend an existing invitation.

The unauthenticated `GET /healthz` reports the build and protocol version. `GET /readyz` additionally reads the active SQLite schema as `databaseVersion` (9 in 0.2.0-dev.1). Neither endpoint indicates whether a specific team has activated grades.

Legacy team response example

```json
{
  "teamId": "…",
  "teamName": "My Team",
  "userId": "…",
  "userName": "Alice",
  "protocolVersion": 2,
  "role": "member",
  "capabilities": ["memberUsageV1", "secretBatchV1", "teamStreamV1", "teamInvitesV1"],
  "eventFloor": 0,
  "usage": [{"userId":"member-uuid","userName":"Alice","accountId":"remote-uuid","markedAt":1700000100}]
}
```

Older protocol v2 servers may omit these extensions. If `eventFloor` exceeds the saved cursor, refresh the account snapshot and advance the cursor past the pruned events. Event IDs are global. Gaps between IDs for one team are normal.

| Role | Access |
| --- | --- |
| viewer | Team metadata, usage, events, quota and own display name |
| operator | Viewer plus observations and own login marker |
| member | Operator plus shared accounts, credentials and deletion of own records |
| admin, owner | Member plus deletion of any record in the team |

Manage devices and roles using the local admin CLI. The original user UUID also identifies the first device. Additional devices share that member's usage marker and account ownership.

## Team invitations

With `teamInvitesV1`, owners and administrators can invite new members. The client combines the configured server URL, team UUID and returned random code into a single invitation for private delivery. It never includes the team encryption key or the inviter's device token.

- `POST /v1/invites` accepts `{"role":"member","hours":24,"maxUses":1}`. Allowed roles are viewer, operator and member. Lifetimes range from 1 to 168 hours, with 1 to 10 uses. The response includes id, code and expiresAt. Only the digest is stored. A team can hold 50 active invitations.
- `GET /v1/invites` lists active invitations without codes. `DELETE /v1/invites/{id}` revokes unused places. Disabling or demoting an inviter below administrator invalidates their outstanding invitations. Existing memberships remain.
- `POST /v1/join` is the public redemption endpoint. Send teamId, code, name and a fresh random UUIDv4 requestId in the JSON body. Treat the requestId as private. A successful response contains teamId and the new device token. The server atomically consumes one use and creates a member and a device. A retry with the same details within ten minutes can recover the same response while the invitation is unexpired and unrevoked and the device and member remain active. Use the device CLI for an existing member's second computer.

## PUT /v1/me/usage

Send `{"accountId":"remote-uuid"}` only after the user decides to sign in. The server resolves the member from the bearer token and replaces only their current selection. This operation returns 204 and also accepts `{"accountId":""}` to clear a previous selection without disclosing an excluded target. Multiple members may select the same account. A marker has no timeout and expresses intent, never authorization. Usage marks are retrieved with the team snapshot and do not change the account revision or write event history.

## POST /v1/accounts/secrets

With `secretBatchV1`, send a JSON array of 1–100 remote IDs. The response contains the requested live accounts in the authenticated team, including their available encrypted envelopes. Validate IDs and revisions against metadata before importing. The legacy bulk request remains available to authorized members.

## PATCH /v1/me

Updates the authenticated member's display name. The name is presentation-only and cannot be used for authorization or encryption identity.

```json
{ "name": "小明" }
```

- 1–40 characters after trimming; control characters are rejected.
- Duplicate display names are allowed.
- Returns the updated `TeamInfo`.
- The immutable user UUID, bearer token, account ownership, `canDelete`, and credential AAD are unchanged.

## POST /v1/accounts

```json
{
  "remoteId": "uuid",
  "label": "a***@example.com",
  "plan": "plus",
  "identityKey": "64-hex-hmac",
  "keyVersion": 1,
  "secret": {
    "nonce": "base64-12-bytes",
    "ciphertext": "base64-opaque-ciphertext"
  }
}
```

- `label` must be a masked label, 1–80 printable chars.
- `plan` 1–60 printable chars.
- `identityKey` is optional: 16–128 hex chars, unique per team among live accounts; the client emits 64 lowercase chars.
- `secret` is optional. It must be sent together with `keyVersion`; the server only validates the envelope shape (base64 nonce of 12 bytes, ciphertext ≤ 32 KiB) and stores it opaquely. It cannot decrypt it.
- An account created with a secret starts at `revision: 1`; otherwise `revision: 0`.
- Duplicate live `remoteId` or duplicate live `identityKey` → `409`. A tombstoned `remoteId` also returns `409` until retention or an administrator removes the record; tombstones are never auto-revived.
- `201` returns an `AccountView` without the secret.

## PATCH /v1/accounts/{remoteId}

```json
{
  "label": "b***@example.com",
  "plan": "pro",
  "baseRevision": 3,
  "identityKey": "64-hex-hmac",
  "keyVersion": 1,
  "secret": { "nonce": "…", "ciphertext": "…" }
}
```

At least one field. Members, admins and owners may update shared accounts. Concurrent secret writes require `baseRevision` and cannot decrease the key version. Deletion follows the role table above. `AccountView.canDelete` controls the delete action. `label`/`plan`/`identityKey` can be updated without credentials. A `secret` update requires `keyVersion` and `baseRevision`; if `baseRevision` does not equal the current revision the server returns `409` and leaves the stored value untouched. A successful secret update increments `revision`. `identityKey` cannot currently be cleared to null. Returns `AccountView` without the secret.

## GET /v1/accounts

```json
[
  {
    "remoteId": "uuid",
    "label": "a***@example.com",
    "plan": "plus",
    "owner": "Alice",
    "canDelete": true,
    "createdAt": 1700000000,
    "updatedAt": 1700000000,
    "revision": 3,
    "keyVersion": 1,
    "identityKey": "64-hex-hmac",
    "hasSecret": true,
    "secret": null,
    "latest": {
      "observedAt": 1700000100,
      "plan": "plus",
      "availability": "available",
      "state": "connected",
      "quota": {
        "windows": [{ "usedPercent": 42.0, "durationMinutes": 300, "resetsAt": 1700003600 }],
        "resetCards": 1,
        "nextCardExpiry": 1700007200,
        "cardExpiries": [1700007200],
        "status": "available"
      },
      "onlineVerifiedAt": 1700000100,
      "sourceUser": "Alice"
    }
  }
]
```

Add `?include=secret` to include the opaque `secret` envelope for every account that has one. Clients that do not have the team key should use the default response.

`latest` is `null` until an observation arrives. The latest row is chosen by `observedAt` (ties by insertion order).

## POST /v1/observations

```json
{
  "observations": [
    {
      "accountId": "uuid",
      "observedAt": 1700000100,
      "plan": "plus",
      "availability": "available",
      "state": "connected",
      "quota": { "...": "same shape as above" },
      "onlineVerifiedAt": 1700000100
    }
  ]
}
```

- 1–500 observations per batch.
- `observedAt` must be positive and no more than 5 minutes in the future.
- `availability`: `unchecked | available | unavailable`.
- `state`: `connected | reauth | unreachable | identityMismatch`.
- An `unreachable` report with neither quota nor verification time is kept only as an initial fallback. It cannot replace a check or generate repeated events. Older fallback rows are ignored when a check exists.
- `quota.status`: `available | limitReached | workspaceLimited | unknown`.
- Unknown fields are rejected (including any accidental credential field).
- Returns `{ "accepted": n }` counting newly stored rows. For each member, account and observation timestamp, the service skips consecutive duplicates and exact replays of the most recent batch sequence. A status change from available to unavailable and back to available records both transitions, even at the same timestamp.

## GET /v1/events?since={id}&limit={n}

Returns up to 500 events with `id > since`. Event kinds:

- `account.created` — payload is an `AccountView`
- `account.updated` — payload is `{ remoteId, label, plan, updatedAt }`
- `account.deleted` — payload is `{ remoteId }`
- `observation.updated` — payload is `{ accountId, observation }`

## GET /v1/stream

`text/event-stream`. Send `Last-Event-ID` or `?since=` to resume from the durable event log in pages of 200. Each page rechecks the device and membership. A `snapshot.required` event indicates an expired cursor. Broadcasts wake the reader, with a five-second fallback for CLI updates or missed notifications. Heartbeat every 15 seconds. Use polling as a fallback if a proxy buffers SSE.

With `teamStreamV1`, changes to the current member selection and profile also send team-scoped `usage.changed` and `team.changed` hints. These carry an empty JSON object and no event ID. They never enter the event log or advance the replay cursor. Refresh `GET /v1/team` for a usage hint. Refresh the team and account snapshots on a profile hint and after connecting or reconnecting, as transient hints cannot be replayed.

## GET /healthz

Public, no auth, no database query. Intended for reverse proxies and uptime checks.

```json
{ "status": "ok", "version": "0.1.0", "protocolVersion": 2 }
```

## GET /readyz

Public, checks SQLite with `SELECT 1`. Returns `200` with the same shape, or `503` if the database is unavailable.

## Data retention

- Observations: latest + 7 days of history.
- Events: 30 days.
- Deleted accounts: tombstone for 30 days.
- A server-side cleanup runs on startup and every 6 hours.

## Personal device books, protocol 2

### Optional encrypted deltas (schema 20)

Starting with dev.18, clients send `X-Account-Desk-Turns: 1`. If a pull advertises both `writeTurns: true` and `deltaSync`, prepare each upload after building its encrypted body. Send `{"op":"prepareSync","version":V,"deltaCount":N}` with the same credentials and delta capability. This waits in the book's FIFO for up to 150 seconds. Check the returned book, device, version and count. A changed cursor comes with `writeTurn: null`. Discard the proposal, reload the local baseline, pull and merge again. This also applies when only the sample count changed.

For an unchanged cursor, immediately send the sync upload with `X-Account-Desk-Turn` set to the returned single-use UUID. The server binds it to the requesting device and allows 25 seconds for the headers to arrive. Body processing is bounded at 190 seconds. An expired ticket or stale write returns 409. Recheck access and the cursor at commit even when a turn was granted. Ordinary reads and heartbeats need no ticket. Servers without this capability keep the previous push flow.

After a stale preflight, a client can omit `X-Account-Desk-Turns` on the next layout pull to wait behind a writer already in the FIFO. The pull may resume from the last verified remote version and sample count within this operation. Always merge against the committed local baseline, check the fresh registry, and prepare a new turn for the rebuilt write.

Clients advertise `X-Account-Desk-Delta: 1` and use the extension only after receiving `deltaSync`. A sync request supplies the last committed book version and, for observation patches, the applied count in `X-Account-Desk-Samples`. The response contains a snapshot version and ordered triples of sequence, base version and ciphertext. A client behind the snapshot also receives the encrypted snapshot. A client at the tip receives no patch data. The registry and claims remain authoritative metadata.

Pushes supply `deltaCount` and either a complete `payload` or one encrypted `delta`. Account changes increment the version and reuse the existing registry if omitted. A snapshot from a capable writer atomically clears the chain. The server checks the version, patch count, permissions, and registry in one write transaction. On conflict or an uncertain acknowledgement, pull and merge again. The client authenticates the book, base, sequence and mode with `book-delta/1/{book}/{base}/{sequence}/{samples}`, then verifies the before and after digests for exact patches. Reject gaps or mismatched indexes.

Mixed spaces and unexpired invitations permit only `samples: true` patches for mergeable activity, quota and subscription observations. These advance the sequence without changing the snapshot version. A legacy snapshot write preserves the samples for upgraded readers, who merge them by identity and freshness. After five minutes a capable reader requests compaction. New pairings require an exact record chain to be compacted first. A downgraded reader receives a conflict until an upgraded peer compacts the chain. Both modes are bounded by 64 patches and 512 KiB of encoded ciphertext.

New device pairing codes are valid for 600 seconds from issuance or until the device contract ends, whichever comes first. The server returns the absolute Unix timestamp in `expires`. A successful join consumes the code. Cancelling or replacing it invalidates the previous code immediately. Existing invitations retain their original expiry.

The `pair` and `cancel` responses give the issuer the invitation expiry, device metadata, registry and claims. Both `payload` and `deltaSync` are null. Older servers may include the full snapshot. In either case the issuer keeps its committed account version until the next sync. The `join` response still includes the account data permitted for the joining device.

`POST /v1/device-books` returns `protocol: 2` alongside the existing versioned encrypted payload, registry and claim directory. This is separate from the legacy team API. Deploy the server first and upgrade paired clients together. Schema 0011 stores the extended claims as JSON. Back up before rollout. Older readers may reject the new encrypted activity field.

From 0.3.0-dev.11, `clearClaims: true` tells clients that permanent devices may clear pending applications and approvals using `clearClaims`. The schema remains 0016.

From 0.3.0-dev.10, `idleManager: true` advertises the special `idle` manager sentinel. A `resolve.manager` value of `idle` unassigns the account from every device while preserving the original source device and team number. With `deviceRolesV2`, the current manager or any permanent device may set an account to `idle`. Any permanent device may assign an idle account to an active device. Idle stewards are preserved by device cleanup. Older clients fall back to the source or primary device when reading an idle claim.

From 0.3.0-dev.10, `deviceColor: true` indicates schema 0016. Device list entries include `color` as a lowercase `#rrggbb` string or `null`. Any active caller may send `{"op":"color","color":"#rrggbb"}` to set its own device color, or `{"op":"color","color":null}` to clear it. Invalid colors return `400`. The change is visible to every paired device in the next response; it does not change the encrypted account payload or advance the book version. Suspended and expired devices follow the usual 423/410 rules.

From 0.3.0-dev.9, `directClaim: true` allows a permanent device to send `resolve.direct: true` and a receipt UUID with the confirmed merge. The manager must be the caller or the current steward. This commits in one transaction without a preliminary request and preserves other pending approvals. Temporary devices must submit `claim` for review before confirming. Drafts and their cancellation stay on the device for all roles. On older protocol 2 servers permanent devices send `claim` immediately before the confirmed merge.

Version 0.3.0-dev.8 accepts device names of 1–12 UTF-8 bytes after trimming. Schema 0015 preserves compliant names and replaces overlong active names with `设备` and the badge number padded to at least two digits. If taken, the first free number in the book is used.

Version 0.3.0-dev.7 stores join and leave receipts for 24 hours. A retry of the same join by the original device with the original ticket returns the same device and wrapped key. Another device cannot reuse the ticket. After a successful leave, a retry from the same device returns the original success response. Receipts expire after 24 hours and are pruned on subsequent join or leave requests.

When a device leaves or is removed, its currently managed accounts become `idle` in the same transaction. Expired devices are reconciled on the next sync. Each released claim records one `return` event with the former device as `actor` and `idle` as `target`. This metadata change preserves the encrypted snapshot, account registry and book version. Suspension keeps ownership. A device downgraded to K2 remains a member and its accounts still transfer to a primary.

From 0.3.0-dev.6, `deviceAccess: true` indicates schema 0013. Each primary has one independent invitation. The optional `primary: true` on `pair` and `access` requires a null deadline. Before `deviceRolesV2`, a primary could only modify non-primary devices. Direct removal remains restricted to non-primary targets. At least one primary must remain when leaving. Primary and auxiliary devices may send `{"op":"suspend","id":"…","suspended":true}` for an active temporary device, or false to resume. The device list includes `suspended`. Suspended callers receive HTTP 423 with error code `suspended` except for voluntary leave. Expiry takes precedence. Restore access before changing a suspended device's grade or deadline.

From 0.3.0-dev.5, `devicePass` advertises schema 0012. The optional `sync.performance` envelope belongs to the calling device only. The server stores it independently of the account payload and returns it in the device list without advancing the book version. Associated data is `pass/1/{book}/{device}`. The encrypted report contains cumulative priced microdollars, priced and unpriced counts and seven local calendar days with daily totals and token counts. Missing reports are null.

When `retainManager` is true, a pending applicant may submit its receipt with the current steward as manager. The normal version, approval and active-device checks apply. The resulting `link` event carries the receipt, applicant and retained manager. This choice does not allow assigning an unrelated manager.

Version 0.3.0-dev.13 advertises `deviceRolesV2: true`. A primary may change the role of any other active, unsuspended device, including another primary. Demotion invalidates that issuer’s unused ticket in the same transaction. Self-adjustment is forbidden. A primary must remain when leaving. Devices sort by grade (K8, K7, K6, K2) and then ascending badge within a grade.

Version 0.3.0-dev.20 advertises `externalDevices: true` and `distribution: true`. Send `external` on pair and access, including renewals. An external device (K2) must have a future deadline and cannot be primary. A non-external device with a deadline is K6. Only K7 and K8 receive the grant directory. Changing K2 to another role clears grants. A legacy request without the flag cannot promote K2.

K2 join and sync require `X-Account-Desk-Distribution: 1`. Legacy K2 callers receive 423 to park cached rows. K2 responses omit the full payload, delta stream, layouts, monitor leases and grant directory. The server restricts registry and claim data to `deliveries` and uses the separate encrypted `badgeOnly` report for peers. The optional heartbeat header `X-Account-Desk-Delivery` echoes the last verified `deliveryCursor`. A matching cursor permits a null deliveries field. An empty map revokes the entire subset.

K7 and K8 send `distribute` with target K2 device `id`, `version`, `sampleCount`, `expected` (previous wire IDs) and `copies` (desired wire IDs mapped to [keyed tag, ciphertext]). The transaction checks membership, deadline, registry, prior set and cursors. A suspended target can only lose grants. Each ciphertext is bound to its book and wire ID. A permanent client compares `copyTags` against its committed rows and sends `refreshCopies` with only changed copies and the same revision fields. Refresh cannot create grants. Keep the existing team key private. This limits server delivery and does not rotate keys or invalidate prior downloads.

Permanent devices (K8 and K7) can renumber, rebind, withdraw, transfer or release any unique account with no pending claims, including idle accounts. Temporary devices (K6) may do this only if the stored steward matches their authenticated device. They can upload new accounts and request approval for claims. External devices (K2) cannot write book records, claim or assign accounts. Renumbering and rebinding preserve stewardship and record the actor. The server checks each changed registry entry, including changes submitted together. `primaryAccountControl` remains available for earlier clients. If `deviceRolesV2` is absent, clients use legacy permissions.

When the server advertises `legacyManagers: true`, a permanent client can submit a metadata-only `sync` containing the current `version` and a `legacyManagers` map from wire account UUIDs to device UUIDs. The client derives the existing displayed manager from the decrypted snapshot after checking the registry. The server rejects stale versions, temporary callers and combined payload edits. It skips unknown accounts, inactive targets, duplicate email groups, pending applications and existing assignments (including idle). This fills gaps in older books without replacing the encrypted payload or incrementing its revision.

A claim refers to the keyed email tag of an existing registry entry. A private candidate remains local. `claim` adds a pending device, `retract` withdraws it, and `review` approves or rejects it. Approval alone never commits the candidate. The applicant submits a versioned `sync` with the encrypted payload, registry and `resolve` containing the group, retained ID, manager and optional random receipt UUID. The server checks the retained number, group cardinality, role and version in the same transaction. Only permanent devices can finish claims. The server rejects new duplicate groups after initial indexing. Existing duplicates require explicit consolidation. The claim directory retains up to 64 events per active group plus its current manager and retired IDs. Per-device last use remains inside the encrypted payload.

## Cooperative monitoring

Starting with 0.3.0-dev.14, device-book replies advertise `monitorLeases: true`. A participating client adds `monitor` to its regular sync pull. The object contains `candidates` (up to 4096 team-keyed 64-hex task tags) and an optional `active` tag from that set. Tags derive from the wire ID and the team key. This discloses the same task across offers, its device priority and participating devices. It does not send OAuth material, workspace IDs or plaintext account details.

The server returns `leases` keyed by tag with the assigned `device` and remaining `ttl` in seconds. The client counts from request start using a monotonic clock. Renew every 30 seconds. Allocation runs inside the SQLite write transaction and survives a service restart. Disabling monitoring sends an empty set, an absent monitor field leaves the previous offer untouched. A live lease drains before priority transfer or balancing. Only the holder dispatches automatic checks. Manual actions and private records remain independent. Scheduling does not advance the encrypted book revision.

### Device book announcements

Starting with dev.26, the server checks the desktop's existing `User-Agent: AccountDesk/<version>` on every request. Announcements require a valid semantic version of at least 2.5.0. Older, missing and unrecognized versions receive `announcements: false`, `announcement: null` and `announcementEpoch: null` during enrollment, sync and heartbeats. This applies to both text and rich posts. The server rejects `publishAnnouncement` and all `bulletin` operations from these clients with HTTP 400. Account synchronization continues. Upgrading a paired device restores access to the retained history. The version is self-reported and only selects feature compatibility. Device authentication, suspension, expiry and K8 permissions are checked separately.

Protocol 2 clients check `announcements: true`. Only an active K8 can submit `{"op":"publishAnnouncement","ciphertext":"…"}` to `/v1/device-books`. The server checks the current role inside its write transaction. The latest announcement updates the compatibility envelope without changing the encrypted account payload or revision. Before schema 24 it replaced the previous announcement. Regular sync and enrollment responses include `announcement` (null or an object with `id`, `publisher`, `at` in Unix seconds and `ciphertext`). The server assigns the identifier, publisher device and timestamp. Clients use the existing team envelope with context `announcement/1/{book}/{publisher}`, up to 8192 bytes of UTF-8 text. The server limits the encoded envelope to 12 KiB. Dismissal is local to each paired device.

#### Announcement history (dev.25, schema 24)

A numeric `announcementEpoch` on enrollment, sync and heartbeat advertises history support. The counter changes on publish, edit, pin and withdrawal. Only the latest compatibility envelope travels with sync. Each legacy publish also appends one immutable history entry. Migration imports the last existing envelope once.

Send `{"op":"bulletin","action":{"kind":"list"}}` to the same authenticated endpoint. The current device and book are derived from the token on every request. An active member, including K2, may list and fetch images. All mutations require the current K8. Responses identify the book and device. List and mutation receipts include `epoch` and `latest`.

- `list` returns up to 16 entries in descending sequence order with `root`, `message`, optional encrypted `document`, `current` and `pinned`. Pass the returned `before` as the next cursor. Do not combine pages from different epochs.
- `upload` stages an encrypted image part with random UUID `id`, zero-based `part`, `parts` (1 or 2) and `ciphertext`. Each plaintext part is at most 2.5 MiB. The context is `announcement/image/1/{book}/{id}/{part}/{parts}`. The next upload in a book removes abandoned parts older than 24 hours. A book can stage 72 parts at a time.
- `post` sends a fresh revision UUID `id`, optional current revision `replace`, legacy `ciphertext`, encrypted `document` (96 KiB encoded maximum) and up to nine distinct image IDs in `images`. The document context is `announcement/2/{book}/{publisher}/{id}`. A revision can retain images belonging to the same root. Only complete uploads from the same publisher are newly attached. Access, version, media binding, history and latest envelope are committed together. Conflicts return 409. Check the list before retrying an uncertain write.
- `image` takes `root`, image `id` and `part`. With `cached:true` only the count is needed after authorization. Staged or withdrawn attachments are unavailable.
- `pin` uses the current revision `id` and a boolean `pinned`. `withdraw` takes that revision ID and removes all versions and their media. Withdrawing the latest message clears the compatibility envelope without notifying old clients of an older post.

### Subordinate device names

Starting with 0.3.0-dev.23, an active K8 can receive `canRenameDevices: true` and send `{"op":"renameDevice","id":"<device UUID>","expected":"<current name>","name":"<new name>"}` to `POST /v1/device-books`. The server checks both roles, the book and the expected name in the same transaction. Only K7 and unexpired K6 or K2 devices in that book are eligible. Names must be unique within the book and contain 1–12 UTF-8 bytes after trimming, without control characters. A stale name or a duplicate yields HTTP 409. Refresh the roster before retrying. The operation changes only the name and leaves the encrypted book revision unchanged. Reserve `rename` for the calling device, including on older servers.

### Presence-only pulls

Starting with 0.3.0-dev.24, K8, K7 and K6 can send `X-Account-Desk-Heartbeat: 1` with `X-Account-Desk-Delta: 1` on a `sync` pull to `POST /v1/device-books`. The body carries the known version and optionally `performance`, `badgeOnly` and `monitor`. Uploads, layout sync, management operations and K2 deliveries retain their ordinary responses. Older servers ignore the header. Without a `heartbeat` object, process the usual pull as a presence check.

The response keeps identity, device status, grants, permissions, announcement, leases and book version. It sets `payload`, `registry`, `claims`, `deltaSync` and `copyTags` to null. The `heartbeat` object contains `sampleCursor` (zero for account deltas), `checkpoint` (same condition as in a full pull) and `claimsHash` (lowercase hex SHA-256 of the compact UTF-8 JSON claims value with object keys recursively sorted). A changed cursor, version or digest, or a checkpoint request, signals the need for a normal sync. Never use this response to commit an account revision, update stored claims or acknowledge a write.
