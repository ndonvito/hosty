-- disk_used is measured every hour, in bytes. disk_warned: the owner knows.
ALTER TABLE apps ADD COLUMN disk_used INTEGER;
ALTER TABLE apps ADD COLUMN disk_warn_mb INTEGER;
ALTER TABLE apps ADD COLUMN disk_warned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE databases ADD COLUMN disk_used INTEGER;
ALTER TABLE databases ADD COLUMN disk_warn_mb INTEGER;
ALTER TABLE databases ADD COLUMN disk_warned INTEGER NOT NULL DEFAULT 0;
-- Who hears about outages also hears about these.
UPDATE channels SET events=events||',disk' WHERE ','||events||',' LIKE '%,down,%';
