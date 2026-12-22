-- GitHub's own number for the repository. It stays the same when the repository
-- or its owner gets another name.
ALTER TABLE apps ADD COLUMN repo_id INTEGER;

-- A channel hears about all projects and the server, or only about some projects.
ALTER TABLE channels ADD COLUMN all_projects INTEGER NOT NULL DEFAULT 1;
CREATE TABLE channel_projects (
  channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  PRIMARY KEY (channel_id, project_id)
) WITHOUT ROWID;
-- Certificates were part of the server's messages before they got their own.
UPDATE channels SET events=events||',certificate' WHERE ','||events||',' LIKE '%,server,%';
