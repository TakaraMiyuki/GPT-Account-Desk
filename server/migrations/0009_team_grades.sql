-- A team explicitly opts in once. Legacy credentials and ACLs never become grants.
CREATE TABLE grade_teams(
 team_id TEXT PRIMARY KEY REFERENCES teams(id),
 leader TEXT NOT NULL UNIQUE REFERENCES users(id),
 activated_at INTEGER NOT NULL
);
ALTER TABLE users ADD COLUMN grade INTEGER NOT NULL DEFAULT 0 CHECK(grade IN (0,2,3,4,6,7,8));
ALTER TABLE users ADD COLUMN contract_end INTEGER;
ALTER TABLE users ADD COLUMN badge INTEGER;
ALTER TABLE users ADD COLUMN request_grade INTEGER;
ALTER TABLE users ADD COLUMN request_resource INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX grade_single_leader ON users(team_id) WHERE grade=8;
CREATE UNIQUE INDEX grade_badge ON users(team_id,badge);
WITH numbered AS (SELECT id,row_number() OVER (PARTITION BY team_id ORDER BY created_at,rowid) AS n FROM users)
UPDATE users SET badge=(SELECT n FROM numbered WHERE numbered.id=users.id);
CREATE TRIGGER grade_new_member AFTER INSERT ON users BEGIN
 UPDATE users SET badge=1+coalesce((SELECT max(badge) FROM users WHERE team_id=NEW.team_id),0)
 WHERE id=NEW.id;
END;

CREATE TABLE grade_resources(
 id TEXT PRIMARY KEY, team_id TEXT NOT NULL REFERENCES grade_teams(team_id),
 fingerprint TEXT NOT NULL, label TEXT NOT NULL, plan TEXT NOT NULL, number INTEGER NOT NULL CHECK(number>0),
 steward TEXT REFERENCES users(id), pending INTEGER NOT NULL DEFAULT 0,
 holder TEXT REFERENCES users(id), issued_at INTEGER, unavailable INTEGER NOT NULL DEFAULT 0,
 archived INTEGER NOT NULL DEFAULT 0, version INTEGER NOT NULL DEFAULT 1,
 observed_at INTEGER, observed_by TEXT REFERENCES users(id), quota TEXT,
 UNIQUE(team_id,fingerprint), UNIQUE(team_id,number)
);
CREATE INDEX grade_holder ON grade_resources(team_id,holder);
CREATE TRIGGER grade_no_reissue BEFORE UPDATE OF holder ON grade_resources
 WHEN OLD.holder IS NOT NULL AND NEW.holder IS NOT OLD.holder
 BEGIN SELECT RAISE(ABORT,'immutable issuance'); END;
CREATE TABLE grade_sources(
 resource TEXT NOT NULL REFERENCES grade_resources(id), provider TEXT NOT NULL REFERENCES users(id),
 source_id TEXT NOT NULL, PRIMARY KEY(resource,provider,source_id)
);
CREATE TABLE grade_claims(
 resource TEXT NOT NULL REFERENCES grade_resources(id), applicant TEXT NOT NULL REFERENCES users(id),
 PRIMARY KEY(resource,applicant)
);
CREATE TABLE grade_performance(
 device TEXT PRIMARY KEY REFERENCES devices(id), micros INTEGER NOT NULL CHECK(micros>=0), reported_at INTEGER NOT NULL
);
