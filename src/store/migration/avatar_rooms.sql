-- Each room's avatar switch, whether an agent's words may go out in a person's own messenger account there
-- (`docs/receiver.md`, 「A room's avatar switch」). A room with no row has it off. A room the record shows an agent
-- speaking in only through a person's own account (`human-avatar`, never `bot-account` or `own-account`) starts on,
-- as every such room was answered until now; every other room starts off.

CREATE TABLE avatar_rooms (
    chat_id bigint NOT NULL PRIMARY KEY,
    avatar boolean NOT NULL,
    set_at bigint NOT NULL
);

INSERT INTO avatar_rooms (chat_id, avatar, set_at)
SELECT chat_id, true, (extract(epoch FROM now()) * 1000)::bigint
FROM messages
WHERE agent_name IS NOT NULL
GROUP BY chat_id
HAVING bool_or(voice = 'human-avatar') AND NOT bool_or(voice IN ('bot-account', 'own-account'));
