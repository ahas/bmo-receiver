-- What a live talk kept of a room, found by its talk or across the room in the order written.
CREATE INDEX messages_live ON messages (chat_id, kind, ((live::jsonb ->> 'talk')), rowid) WHERE live IS NOT NULL;
CREATE INDEX messages_live_room ON messages (chat_id, kind, rowid) WHERE live IS NOT NULL;
