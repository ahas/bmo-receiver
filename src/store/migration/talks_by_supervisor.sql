-- A live talk's records are kept by room and supervisor: each one an earlier release kept by its room alone takes
-- the supervisor the talk's own record names. A report whose room keeps no such record is left as it is.
UPDATE settings r SET key = r.key || ':' || (t.value::jsonb ->> 'agent')
FROM settings t
WHERE r.key ~ '^talk_report:-?[0-9]+$' AND t.key = 'live_talk:' || split_part(r.key, ':', 2)
  AND t.value LIKE '{%' AND t.value::jsonb ->> 'agent' <> '';

UPDATE settings SET key = key || ':' || (value::jsonb ->> 'agent')
WHERE key ~ '^live_talk:-?[0-9]+$' AND value LIKE '{%' AND value::jsonb ->> 'agent' <> '';
