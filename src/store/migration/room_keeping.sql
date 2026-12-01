-- The owner's choice whether the rooms that stand on no list are kept: one per chat service, and one per room over
-- its service's (`docs/receiver.md`, 「Keeping a room never added」). A service or a room with none keeps them.

CREATE TABLE service_keeping (
    service text NOT NULL PRIMARY KEY,
    keep boolean NOT NULL
);

CREATE TABLE room_keeping (
    chat_id bigint NOT NULL PRIMARY KEY,
    keep boolean NOT NULL
);
