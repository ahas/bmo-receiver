-- What a line of a talk of several carries besides its seat, and the links guests join a talk by, of which only
-- the hash is kept (docs/messages.md, 「The talk of several」).
ALTER TABLE group_talk_lines ADD COLUMN invite bigint, ADD COLUMN guest text;

CREATE TABLE group_talk_links (
  id bigserial PRIMARY KEY,
  chat_id bigint NOT NULL,
  talk_id bigint NOT NULL,
  account bigint NOT NULL,
  hash text NOT NULL UNIQUE,
  made_at bigint NOT NULL,
  closed_at bigint
);
