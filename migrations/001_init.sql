CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE users (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL UNIQUE COLLATE NOCASE,
  password_hash TEXT NOT NULL,
  role TEXT NOT NULL CHECK (role IN ('admin','deployer','viewer')),
  totp_secret TEXT,
  totp_last_step INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL);

-- kind: 'github_app' or 'token'. data is encrypted JSON.
CREATE TABLE git_sources (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, host TEXT NOT NULL,
  data TEXT NOT NULL, created_at INTEGER NOT NULL
);

CREATE TABLE apps (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  name TEXT NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  source_kind TEXT NOT NULL CHECK (source_kind IN ('git','image')),
  repo_url TEXT NOT NULL DEFAULT '',
  source_id TEXT REFERENCES git_sources(id) ON DELETE SET NULL,
  branch TEXT NOT NULL DEFAULT '',
  image TEXT NOT NULL DEFAULT '',
  build_type TEXT NOT NULL DEFAULT 'auto' CHECK (build_type IN ('auto','dockerfile','railpack','static')),
  root_dir TEXT NOT NULL DEFAULT '',
  dockerfile TEXT NOT NULL DEFAULT 'Dockerfile',
  static_dir TEXT NOT NULL DEFAULT '',
  build_cmd TEXT NOT NULL DEFAULT '',
  start_cmd TEXT NOT NULL DEFAULT '',
  port INTEGER,
  health_path TEXT NOT NULL DEFAULT '',
  health_timeout INTEGER NOT NULL DEFAULT 90,
  auto_deploy INTEGER NOT NULL DEFAULT 1,
  watch_paths TEXT NOT NULL DEFAULT '',
  cpu_limit REAL,
  mem_limit_mb INTEGER,
  shield TEXT NOT NULL DEFAULT 'standard' CHECK (shield IN ('off','standard','strict')),
  strategy TEXT NOT NULL DEFAULT 'auto' CHECK (strategy IN ('auto','rolling','recreate')),
  webhook_secret TEXT NOT NULL,
  -- live state
  desired TEXT NOT NULL DEFAULT 'stopped' CHECK (desired IN ('running','stopped')),
  container_id TEXT,
  live_port INTEGER,
  live_deployment TEXT,
  created_at INTEGER NOT NULL
);

CREATE TABLE env_vars (
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  key TEXT NOT NULL, value TEXT NOT NULL,
  PRIMARY KEY (app_id, key)
) WITHOUT ROWID;

-- docker_name stays stable for the life of the volume, whatever happens to the app name.
CREATE TABLE volumes (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  docker_name TEXT NOT NULL UNIQUE,
  mount_path TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  UNIQUE (app_id, mount_path)
);

CREATE TABLE domains (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  host TEXT NOT NULL UNIQUE,
  https INTEGER NOT NULL DEFAULT 1,
  redirect_to TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);

CREATE TABLE certs (
  host TEXT PRIMARY KEY,
  cert_pem TEXT NOT NULL DEFAULT '',
  key_pem TEXT NOT NULL DEFAULT '',
  not_after INTEGER NOT NULL DEFAULT 0,
  error TEXT NOT NULL DEFAULT '',
  failures INTEGER NOT NULL DEFAULT 0,
  retry_at INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE deployments (
  id TEXT PRIMARY KEY,
  app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN ('queued','running','live','superseded','failed','canceled')),
  step TEXT NOT NULL DEFAULT '',
  reason TEXT NOT NULL,
  commit_sha TEXT NOT NULL DEFAULT '',
  commit_msg TEXT NOT NULL DEFAULT '',
  image TEXT NOT NULL DEFAULT '',
  rollback_of TEXT,
  snapshot TEXT NOT NULL DEFAULT '',
  error TEXT NOT NULL DEFAULT '',
  hint TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  finished_at INTEGER
);
CREATE INDEX deployments_app ON deployments(app_id, created_at DESC);
CREATE INDEX deployments_status ON deployments(status);

CREATE TABLE audit_log (
  id INTEGER PRIMARY KEY, at INTEGER NOT NULL, user TEXT NOT NULL, ip TEXT NOT NULL,
  action TEXT NOT NULL, target TEXT NOT NULL
);
