-- A pasted Compose file, and the service that answers visitors.
ALTER TABLE apps ADD COLUMN compose TEXT NOT NULL DEFAULT '';
ALTER TABLE apps ADD COLUMN service TEXT NOT NULL DEFAULT '';
-- Preview deployments are apps that belong to another app.
ALTER TABLE apps ADD COLUMN previews INTEGER NOT NULL DEFAULT 0;
ALTER TABLE apps ADD COLUMN parent_id TEXT REFERENCES apps(id) ON DELETE CASCADE;
ALTER TABLE apps ADD COLUMN pr INTEGER;

-- The DNS record hosty created at Cloudflare, as zone/record.
ALTER TABLE domains ADD COLUMN cf_record TEXT NOT NULL DEFAULT '';

ALTER TABLE users ADD COLUMN all_projects INTEGER NOT NULL DEFAULT 1;
CREATE TABLE user_projects (
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  PRIMARY KEY (user_id, project_id)
) WITHOUT ROWID;
-- projects is a JSON list of ids, or empty for all projects.
CREATE TABLE invites (
  token_hash TEXT PRIMARY KEY, email TEXT NOT NULL, role TEXT NOT NULL CHECK (role IN ('admin','deployer','viewer')),
  projects TEXT NOT NULL DEFAULT '', expires_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE databases (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  name TEXT NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  engine TEXT NOT NULL,
  version TEXT NOT NULL,
  password TEXT NOT NULL,
  docker_volume TEXT NOT NULL UNIQUE,
  container_id TEXT,
  desired TEXT NOT NULL DEFAULT 'running' CHECK (desired IN ('running','stopped')),
  -- 'creating', 'ready' or 'failed'
  state TEXT NOT NULL DEFAULT 'creating',
  error TEXT NOT NULL DEFAULT '',
  mem_limit_mb INTEGER,
  public_port INTEGER UNIQUE,
  created_at INTEGER NOT NULL
);

-- data is encrypted JSON.
CREATE TABLE backup_places (id TEXT PRIMARY KEY, name TEXT NOT NULL, data TEXT NOT NULL, created_at INTEGER NOT NULL);
-- kind: 'database' (target is its id), 'volume' (its Docker name) or 'server'.
-- place: id of a backup place, or empty for this server's disk.
CREATE TABLE backup_plans (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, target TEXT NOT NULL, place TEXT NOT NULL DEFAULT '',
  schedule TEXT NOT NULL, keep INTEGER NOT NULL, last_run INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
  UNIQUE (kind, target, place)
);
CREATE TABLE backups (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, target TEXT NOT NULL, name TEXT NOT NULL, engine TEXT NOT NULL DEFAULT '',
  place TEXT NOT NULL DEFAULT '', plan TEXT NOT NULL DEFAULT '', file TEXT NOT NULL, size INTEGER NOT NULL DEFAULT 0, sha256 TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('running','done','failed')), note TEXT NOT NULL DEFAULT '', error TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL, finished_at INTEGER
);
CREATE INDEX backups_target ON backups(kind, target, created_at DESC);

CREATE TABLE crons (
  id TEXT PRIMARY KEY, app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  schedule TEXT NOT NULL, command TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
  running INTEGER NOT NULL DEFAULT 0, last_run INTEGER NOT NULL DEFAULT 0, last_code INTEGER, last_output TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);

-- data is encrypted JSON. events is a comma-separated list.
CREATE TABLE channels (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, data TEXT NOT NULL, events TEXT NOT NULL, created_at INTEGER NOT NULL
);

-- Analytics. hour and day are Unix times. No addresses are stored: seen holds
-- hashes whose salt is thrown away every day.
CREATE TABLE stats_hour (
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE, hour INTEGER NOT NULL,
  visitors INTEGER NOT NULL, views INTEGER NOT NULL, requests INTEGER NOT NULL, bots INTEGER NOT NULL,
  bytes INTEGER NOT NULL, s2 INTEGER NOT NULL, s3 INTEGER NOT NULL, s4 INTEGER NOT NULL, s5 INTEGER NOT NULL,
  latency TEXT NOT NULL, PRIMARY KEY (app_id, hour)
) WITHOUT ROWID;
CREATE TABLE stats_top (
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE, day INTEGER NOT NULL, kind TEXT NOT NULL, value TEXT NOT NULL,
  count INTEGER NOT NULL, ms INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (app_id, day, kind, value)
) WITHOUT ROWID;
CREATE TABLE stats_seen (day INTEGER NOT NULL, app_id TEXT NOT NULL, hash INTEGER NOT NULL, PRIMARY KEY (day, app_id, hash)) WITHOUT ROWID;

-- One-minute samples. target is 'server', an app or a database.
CREATE TABLE metrics (
  target TEXT NOT NULL, at INTEGER NOT NULL, cpu REAL NOT NULL, memory INTEGER NOT NULL, disk INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (target, at)
) WITHOUT ROWID;
