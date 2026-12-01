-- A room added from a chat service is kept with no mode, and a room added to be kept and never answered stands
-- denied on the listen list (`docs/wake.md`, 「Who reaches the session」).

CREATE TABLE denied_chats (
    chat_id bigint NOT NULL PRIMARY KEY
);

INSERT INTO denied_chats (chat_id)
SELECT chat_id FROM room_modes WHERE mode = 'record-only';

DELETE FROM allowed_chats WHERE chat_id IN (SELECT chat_id FROM denied_chats);

ALTER TABLE room_modes RENAME TO added_rooms;
ALTER TABLE added_rooms RENAME CONSTRAINT room_modes_pkey TO added_rooms_pkey;
ALTER TABLE added_rooms DROP COLUMN mode;
