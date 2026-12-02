-- What a chat service last listed, kept so a reading of a room or of a screen's page answers at once and the list
-- is read again beside it (`docs/receiver.md`, 「A listing is read beside the call」). `listing` names the kind of
-- list, the road it was read from and what it was read of: a room, or an account's page of rooms or contacts.
-- `listed_at` is 0 where the service never answered with a list, and `answer` is that list as it answered it.
-- `chat_id` is the room a room's listing was read of, and null where the listing was of an account's page, so a
-- room's removal takes the listings kept of it with the rest of its rows (`docs/receiver.md`, 「Removing a room's
-- registration」).
-- `failed_at` names the last ask that brought none. The `ask_*` columns hold what the service has said of the
-- listing since its last list: the first ask that brought nothing leaves its status, code and sentence there, and
-- the first refusal the service meant after it replaces them; a failure that says only that the service cannot
-- answer right now takes nothing over an answered refusal, so a refusal the service meant stands until a list
-- comes. `silent_since` is the first of those asks that brought nothing after the last list, the moment the service
-- went quiet on the listing, and 0 where every ask since the last list came back with one: the distance from it to
-- `failed_at` is how long the service has been quiet on the listing, so what is listed is taken back once the asks
-- have gone on bringing nothing across the policy's bound and stay taken back until a list comes in, while a list
-- nobody asked for is only old.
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
