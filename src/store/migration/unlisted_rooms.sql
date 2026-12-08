-- A room the console leaves off its room list, since it stands in another unit's screen (`docs/api.md`, 「Rooms」).
-- A room with no row is listed.

CREATE TABLE unlisted_rooms (
    chat_id bigint NOT NULL PRIMARY KEY,
    set_at bigint NOT NULL
);
