-- The person's account whose messenger account carried a line in, where a chat service read the room through that
-- person's own account rather than its own (`docs/receiver.md`, 「A room read through a person's account」). Null
-- for every line a service read through its own account. The index is what answers which rooms of an account a
-- service is asked to read, and whether it is asked to read one room.

ALTER TABLE messages ADD COLUMN reader_account bigint;

CREATE INDEX messages_reader ON messages (reader_account, via, chat_id);
