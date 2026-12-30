-- The messages that were lines of a talk of several, which go to other servers marked as such and count against no
-- supervisor's limit of messages (docs/messages.md, 「The talk of several」).
CREATE TABLE group_talk_lines (
  chat_id bigint NOT NULL,
  message_id bigint NOT NULL,
  seat bigint NOT NULL,
  more boolean NOT NULL,
  said_at bigint NOT NULL,
  PRIMARY KEY (chat_id, message_id)
);
