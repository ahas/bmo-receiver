-- The shared room made for one talk in a room with an outside messenger, bound to the room's number for the
-- talk's words and keys alone (docs/federation.md, 「A talk in a room with an outside messenger」).
CREATE TABLE group_talk_rooms (
  chat_id bigint PRIMARY KEY,
  room_id text NOT NULL UNIQUE,
  -- Whether this server started the talk, and so carries what was said where the outside room is not.
  maker boolean NOT NULL,
  made_at bigint NOT NULL
);
