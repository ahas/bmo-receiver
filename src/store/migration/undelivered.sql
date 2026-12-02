-- Why a message said on this side did not go to one of its room's chat services (docs/receiver.md, 「A room's chat
-- providers」). `provider` is empty where no road of the room carries words at all.
CREATE TABLE "message_undelivered" (
  "chat_id" bigint NOT NULL,
  "message_id" bigint NOT NULL,
  "provider" text NOT NULL,
  "reason" text NOT NULL,
  "code" text,
  "detail" text,
  "at" bigint NOT NULL,
  PRIMARY KEY ("chat_id", "message_id", "provider")
);
