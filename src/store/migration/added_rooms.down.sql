-- Every added room given its mode back: one denied on the listen list is kept record-only, every other answered
-- as the user.

ALTER TABLE added_rooms ADD COLUMN mode text NOT NULL DEFAULT 'avatar';
UPDATE added_rooms SET mode = 'record-only' WHERE chat_id IN (SELECT chat_id FROM denied_chats);
ALTER TABLE added_rooms ALTER COLUMN mode DROP DEFAULT;
ALTER TABLE added_rooms RENAME CONSTRAINT added_rooms_pkey TO room_modes_pkey;
ALTER TABLE added_rooms RENAME TO room_modes;

DROP TABLE denied_chats CASCADE;
