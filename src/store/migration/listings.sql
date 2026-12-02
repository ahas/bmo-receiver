-- What a chat service last listed, kept so a reading of a room or of a screen's page answers at once and the list
-- is read again beside it (`docs/receiver.md`, 「A listing is read beside the call」). `listing` names the kind of
-- list, the road it was read from and what it was read of: a room, or an account's page of rooms or contacts.
-- `listed_at` is 0 where the service never answered with a list, and `answer` is that list as it answered it.
-- `chat_id` is the room a room's listing was read of, and null where the listing was of an account's page, so a
-- room's removal takes the listings kept of it with the rest of its rows (`docs/receiver.md`, 「Removing a room's
-- registration」).
-- `failed_at` names the last ask that brought none: where the service answered and refused, its status, its code
-- and its sentence stand in the `ask_*` columns, and where nothing came back, its reason stands there alone.
-- `silent_since` is the first of those asks that brought nothing after the last list, the moment the service went
-- quiet on the listing, and 0 where every ask since the last list came back with one: what is listed is taken back
-- once the service has been quiet for as long as the policy's bound, and a list nobody asked for is only old.
CREATE TABLE "chat_listings" (
  "listing" text NOT NULL PRIMARY KEY,
  "road" text NOT NULL,
  "chat_id" bigint,
  "answer" text,
  "listed_at" bigint NOT NULL,
  "failed_at" bigint NOT NULL,
  "silent_since" bigint NOT NULL,
  "ask_status" bigint,
  "ask_code" text,
  "ask_said" text
);
