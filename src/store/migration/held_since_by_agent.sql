INSERT INTO "settings" ("key", "value")
  SELECT DISTINCT 'rest_held_since:' || split_part("room"."key", ':', 3), "held"."value"
  FROM "settings" AS "room", "settings" AS "held"
  WHERE "held"."key" = 'rest_held_since' AND starts_with("room"."key", 'rest_room:')
  ON CONFLICT ("key") DO NOTHING;

DELETE FROM "settings" WHERE "key" = 'rest_held_since';
