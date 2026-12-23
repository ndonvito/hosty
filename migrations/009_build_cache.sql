-- Counts how often the build cache was cleared, and which of these a build has seen.
ALTER TABLE apps ADD COLUMN cache_epoch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE apps ADD COLUMN cache_built INTEGER NOT NULL DEFAULT 0;
