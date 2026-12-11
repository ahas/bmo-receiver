-- The part of the answered message a reply quotes, where the sender chose it. A reply to the whole message, and
-- every message before this column, carries none.

ALTER TABLE messages ADD COLUMN quoted_passage text;
