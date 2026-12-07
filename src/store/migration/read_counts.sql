-- How many people other than its sender have read a message, as one chat service of its room told it last
-- (docs/messages.md, 「Read counts」).
CREATE TABLE "message_read_counts" (
  "chat_id" bigint NOT NULL,
  "message_id" bigint NOT NULL,
  "provider" text NOT NULL,
  "readers" bigint NOT NULL,
  "at" bigint NOT NULL,
  PRIMARY KEY ("chat_id", "message_id", "provider")
);
