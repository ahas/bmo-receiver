-- Each talk of several, its seats as they stand (docs/messages.md, 「The talk of several」). A room holds one open.
CREATE TABLE group_talks (
  id bigserial PRIMARY KEY,
  chat_id bigint NOT NULL,
  state text NOT NULL,
  opened_at bigint NOT NULL,
  ended_at bigint
);

CREATE UNIQUE INDEX group_talks_open ON group_talks (chat_id) WHERE ended_at IS NULL;
