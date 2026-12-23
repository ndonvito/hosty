-- Whether visitors see a saved copy of the site while the app does not answer.
ALTER TABLE apps ADD COLUMN offline_copy INTEGER NOT NULL DEFAULT 1;
-- Addresses of deleted apps, so that visitors read that the site was removed.
CREATE TABLE gone_hosts (host TEXT PRIMARY KEY, https INTEGER NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
