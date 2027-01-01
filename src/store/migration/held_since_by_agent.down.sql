INSERT INTO "settings" ("key", "value")
  SELECT 'rest_held_since', "value" FROM "settings" WHERE starts_with("key", 'rest_held_since:')
  ORDER BY "value"::bigint LIMIT 1;

DELETE FROM "settings" WHERE starts_with("key", 'rest_held_since:');
