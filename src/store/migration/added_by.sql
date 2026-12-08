-- The account that added a room from a chat service, the one the console relay named as `Owner-Key` on the add,
-- which the relation store holds as an owner of the room (`docs/receiver.md`, 「Adding a room」). Null for a room
-- added before the adder was recorded, filled once at start with the account the web unit links to the deployment's
-- own sender, the one account rooms were added by until then.

ALTER TABLE added_rooms ADD COLUMN added_by bigint;
