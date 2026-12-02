-- What did not go, file by file, beside the reason a message was not carried (docs/receiver.md, 「A room's chat
-- providers」): each entry the name the person wrote for the file, its size in bytes, and the largest it stands past
-- where the receiver knows that bound. Empty where the message carried no file or nothing of them is known.
ALTER TABLE "message_undelivered" ADD COLUMN "files" text NOT NULL DEFAULT '[]';
