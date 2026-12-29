-- A person's part and an agent's line of a live talk kept under one number, the agent's written over the person's
-- and then taken back: the agent's line moves to a number of its own and the part stands as the person's again.
-- The sender and the mark words are those of another part of the same talk; a line with none is left as it is.
CREATE TEMPORARY TABLE mixed_lines AS
SELECT m.rowid AS line, m.chat_id, m.message_id AS number, m.sender_name AS agent_shown,
  LEAST(0,
    (SELECT MIN(a.message_id) FROM messages a WHERE a.chat_id = m.chat_id),
    (SELECT k.lowest FROM message_number_marks k WHERE k.chat_id = m.chat_id)
  ) - ROW_NUMBER() OVER (PARTITION BY m.chat_id ORDER BY m.message_id DESC) AS moved,
  p.sender_id, p.sender_name, p.text,
  -- When it began: the silence after the part before it, else its recording's length before it ended.
  COALESCE(
    (SELECT (b.live::jsonb ->> 'endedAt')::bigint FROM messages b
     WHERE b.chat_id = m.chat_id AND b.live IS NOT NULL AND b.live::jsonb ->> 'talk' = m.live::jsonb ->> 'talk'
       AND (b.kind = 'live' AND b.agent_name IS NULL OR b.kind = 'live-taken-back' AND b.voice_state = 'heard')
       AND (b.live::jsonb ->> 'endedAt')::bigint < (m.live::jsonb ->> 'endedAt')::bigint
     ORDER BY 1 DESC LIMIT 1) + (m.live::jsonb ->> 'afterMs')::bigint,
    (m.live::jsonb ->> 'endedAt')::bigint - ROUND(m.voice_seconds * 1000)::bigint,
    m.sent_at
  ) AS said_at
FROM messages m
CROSS JOIN LATERAL (
  SELECT o.sender_id, o.sender_name, o.text FROM messages o
  WHERE o.chat_id = m.chat_id AND o.kind = 'live' AND o.agent_name IS NULL AND o.sender_id IS NOT NULL
    AND o.deleted_at IS NULL AND o.live IS NOT NULL AND o.live::jsonb ->> 'talk' = m.live::jsonb ->> 'talk'
  ORDER BY ABS(o.rowid - m.rowid), o.rowid LIMIT 1
) p
WHERE m.kind = 'live-taken-back' AND m.agent_name IS NOT NULL AND m.voice_state = 'heard'
  AND m.live::jsonb ->> 'talk' <> '';

INSERT INTO messages (chat_id, message_id, sender_id, sender_name, sent_at, text, reply_to_message_id, via,
  agent_name, voice, kind, deleted_at, round, answered_sender, answer_seconds)
SELECT m.chat_id, x.moved, m.sender_id, m.sender_name, m.sent_at, m.text, m.reply_to_message_id, m.via,
  m.agent_name, m.voice, m.kind, m.deleted_at, m.round, m.answered_sender, m.answer_seconds
FROM messages m JOIN mixed_lines x ON x.line = m.rowid;

UPDATE collected_items c SET message_id = x.moved FROM mixed_lines x
WHERE c.chat_id = x.chat_id AND c.message_id = x.number AND c.sender_name = x.agent_shown;

UPDATE live_talk_traces t SET message_id = x.moved FROM mixed_lines x
WHERE t.chat_id = x.chat_id AND t.message_id = x.number AND t.kind IN ('voice', 'taken-back');

-- A part kept without the hearing's number takes its row's, made negative, as every other such part has.
UPDATE messages m SET kind = 'live', sender_id = x.sender_id, sender_name = x.sender_name, text = x.text,
  sent_at = x.said_at, agent_name = NULL, voice = NULL, deleted_at = NULL, round = NULL, answered_sender = NULL,
  answer_seconds = NULL, reply_to_message_id = NULL,
  live = CASE WHEN m.live::jsonb ->> 'id' IS NULL
    THEN jsonb_set(m.live::jsonb, '{id}', to_jsonb(-m.rowid))::text ELSE m.live END
FROM mixed_lines x WHERE m.rowid = x.line;

INSERT INTO message_number_marks (chat_id, lowest)
SELECT chat_id, MIN(moved) FROM mixed_lines GROUP BY chat_id
ON CONFLICT (chat_id) DO UPDATE SET lowest = excluded.lowest;

DROP TABLE mixed_lines;
