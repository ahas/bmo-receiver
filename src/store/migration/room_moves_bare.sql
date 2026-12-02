-- Whether a moved room held nothing but its title (docs/receiver.md, 「A room given another number」).
ALTER TABLE room_moves ADD COLUMN bare boolean NOT NULL DEFAULT false;

-- A message either room had with a secret taken out stands with it taken out, as what the move kept of both does.
-- The few rows holding a marker are picked out first, so no row of the rest is read for each of them.
WITH marked AS MATERIALIZED (
  SELECT o.from_room, CAST(o.held->>'chat_id' AS bigint) AS chat_id, CAST(o.held->>'message_id' AS bigint) AS message_id,
    o.held->>'text' AS text
  FROM room_move_rows o WHERE o.of_table = 'messages' AND STRPOS(o.held->>'text', '<redacted-secret>') > 0
), masked AS MATERIALIZED (
  SELECT r.from_room, r.to_room, c.to_message, o.text
  FROM marked o
  JOIN room_moves r ON r.from_room = o.from_room AND r.from_room = o.chat_id
  JOIN room_move_messages c ON c.from_room = o.from_room AND c.from_message = o.message_id
  WHERE r.moved_at IS NOT NULL AND r.undone_at IS NULL
), standing AS (
  UPDATE messages m SET text = k.text FROM masked k
  WHERE m.chat_id = k.to_room AND m.message_id = k.to_message AND STRPOS(m.text, '<redacted-secret>') = 0
)
UPDATE room_move_rows n SET held = jsonb_set(n.held, '{text}', to_jsonb(k.text)) FROM masked k
WHERE n.from_room = k.from_room AND n.of_table = 'messages' AND CAST(n.held->>'chat_id' AS bigint) = k.to_room
  AND CAST(n.held->>'message_id' AS bigint) = k.to_message AND STRPOS(n.held->>'text', '<redacted-secret>') = 0;
