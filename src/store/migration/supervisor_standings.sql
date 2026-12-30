-- Where each supervisor's account stood in a room on a chat service and when it left (`docs/wake.md`, 「Who reaches
-- the session」). It starts from the record: a supervisor whose newest line in a room went out in an account of its
-- own or of the service's stands there.

CREATE TABLE supervisor_standings (
    chat_id bigint NOT NULL,
    supervisor text NOT NULL,
    service text NOT NULL,
    stood_at bigint NOT NULL,
    left_at bigint,
    named boolean NOT NULL DEFAULT false,
    PRIMARY KEY (chat_id, supervisor, service)
);

INSERT INTO supervisor_standings (chat_id, supervisor, service, stood_at)
SELECT chat_id, agent_name, via, sent_at
FROM (
    SELECT DISTINCT ON (chat_id, agent_name, via) chat_id, agent_name, via, voice, sent_at
    FROM messages
    WHERE agent_name IS NOT NULL AND via IS NOT NULL
    ORDER BY chat_id, agent_name, via, sent_at DESC, message_id DESC
) newest
WHERE voice IN ('bot-account', 'own-account');
