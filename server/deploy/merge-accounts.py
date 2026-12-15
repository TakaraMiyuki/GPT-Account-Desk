"""Offline only. Apply to a private schema-6 COPY after backing up the original.
Read an independently verified JSON object of old -> canonical remote UUIDs
from stdin. A label match is a consistency check, never evidence of identity.
"""
import json
import sqlite3
import sys
import time
import uuid
from pathlib import Path


def require(ok):
    if not ok:
        raise ValueError("verification failed")


def parse_pairs(items):
    pairs = dict(items)
    require(len(items) == len(pairs) == len(set(pairs.values())) > 0)
    require(not pairs.keys() & set(pairs.values()))
    for key in (*pairs.keys(), *pairs.values()):
        require(str(uuid.UUID(key)) == key)
    return pairs


def counts(db):
    return db.execute("""
        SELECT (SELECT count(*) FROM accounts WHERE deleted_at IS NULL),
               (SELECT count(*) FROM observations),
               (SELECT count(*) FROM member_usage),
               (SELECT count(*) FROM accounts WHERE secret_ciphertext IS NOT NULL)
    """).fetchone()


def merge(db, pairs):
    require(isinstance(pairs, dict) and pairs)
    db.execute("PRAGMA foreign_keys=ON")
    db.execute("BEGIN IMMEDIATE")
    require(db.execute("PRAGMA user_version").fetchone() == (6,))
    before = counts(db)
    now = int(time.time())
    team = None
    for old, target in pairs.items():
        row = db.execute("""
            SELECT a.team_id FROM accounts a JOIN accounts b ON b.team_id=a.team_id
            WHERE a.remote_id=? AND b.remote_id=? AND a.label=b.label
              AND a.deleted_at IS NULL AND b.deleted_at IS NULL
              AND a.identity_key IS NULL AND a.secret_ciphertext IS NULL
              AND a.secret_nonce IS NULL AND a.key_version IS NULL AND a.revision=0
              AND b.secret_nonce IS NOT NULL AND b.secret_ciphertext IS NOT NULL
              AND b.identity_key IS NOT NULL AND b.revision>0
              AND NOT EXISTS (SELECT 1 FROM accounts other
                WHERE other.merged_into=b.remote_id AND other.owner_user_id=a.owner_user_id)
        """, (old, target)).fetchone()
        require(row and team in (None, row[0]))
        team = row[0]
        db.execute("UPDATE observations SET account_id=? WHERE account_id=? AND team_id=?",
                   (target, old, team))
        db.execute("UPDATE member_usage SET account_id=? WHERE account_id=?", (target, old))
        db.execute("""UPDATE accounts SET merged_into=?, deleted_at=?, updated_at=?
                      WHERE remote_id=?""", (target, now, now, old))
        db.execute("""INSERT INTO admin_log(team_id, action, target, created_at)
                      VALUES (?, 'account.merged', ?, ?)""", (team, old, now))
        db.execute("""INSERT INTO events(team_id,kind,account_id,payload_json,created_at)
                      VALUES (?, 'account.merged', ?, ?, ?)""",
                   (team, target, json.dumps({"previousId": old}), now))
    after = counts(db)
    require(before[0] - after[0] == len(pairs) and before[1:] == after[1:])
    require(db.execute("PRAGMA foreign_key_check").fetchone() is None)
    require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)])
    db.commit()
    print(f"merged={len(pairs)} active={after[0]} observations={after[1]} marks={after[2]}")


if __name__ == "__main__":
    try:
        mapping = json.load(sys.stdin, object_pairs_hook=parse_pairs)
        with sqlite3.connect(Path(sys.argv[1]).resolve().as_uri() + "?mode=rw", uri=True) as conn:
            merge(conn, mapping)
    except Exception as exc:
        sys.exit(f"Merge aborted ({type(exc).__name__})")
