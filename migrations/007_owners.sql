-- People who may delete a project and what is in it, besides admins.
CREATE TABLE project_owners (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  PRIMARY KEY (project_id, user_id)
) WITHOUT ROWID;
-- A JSON list of ids.
ALTER TABLE invites ADD COLUMN owns TEXT NOT NULL DEFAULT '[]';
-- What data belonged to when its app or database was deleted without it. key:
-- a Docker volume, a Compose project, or the id of an app with Compose files.
CREATE TABLE kept_data (key TEXT PRIMARY KEY, label TEXT NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
