-- What happens at the doors of the server: visits to the panel, sign-ins,
-- refused requests and SSH logins. The same thing from the same network within
-- an hour is one row with a count. net is the address, or its /64 for IPv6.
CREATE TABLE security_log (
  id INTEGER PRIMARY KEY, at INTEGER NOT NULL, last INTEGER NOT NULL, kind TEXT NOT NULL, level TEXT NOT NULL,
  ip TEXT NOT NULL, net TEXT NOT NULL, user TEXT NOT NULL, detail TEXT NOT NULL, agent TEXT NOT NULL, count INTEGER NOT NULL
);
CREATE INDEX security_log_kind ON security_log(kind, id);
CREATE INDEX security_log_net ON security_log(net, kind, last);
CREATE INDEX security_log_last ON security_log(last);

-- Where a session is used from, so that people can recognise and end them.
ALTER TABLE sessions ADD COLUMN ip TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN agent TEXT NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN last_seen INTEGER NOT NULL DEFAULT 0;
UPDATE sessions SET last_seen=unixepoch();
ALTER TABLE api_tokens ADD COLUMN last_ip TEXT NOT NULL DEFAULT '';

-- Whoever hears about the server also wants to hear about break-ins.
UPDATE channels SET events=events||',security' WHERE ','||events||',' LIKE '%,server,%';
