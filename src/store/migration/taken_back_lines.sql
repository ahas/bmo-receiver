-- The lines of a live talk taken back before the mark was kept: those a talk's trace names, and, from before the
-- traces, an agent's line on the record deleted with its words left, soon after a part was said in its room.
UPDATE messages AS m SET kind = 'live-taken-back'
WHERE m.deleted_at IS NOT NULL
  AND (
    EXISTS (
      SELECT 1 FROM live_talk_traces t
      WHERE t.chat_id = m.chat_id AND t.message_id = m.message_id AND t.kind = 'taken-back'
    )
    OR (
      m.kind IS NULL AND m.agent_name IS NOT NULL AND m.via = 'record' AND m.text <> ''
      AND m.deleted_at < COALESCE((SELECT MIN(opened_at) FROM live_talk_reviews), 9223372036854775807)
      AND EXISTS (
        SELECT 1 FROM messages p
        WHERE p.chat_id = m.chat_id AND p.kind = 'live'
          AND p.sent_at BETWEEN m.deleted_at - 30000 AND m.deleted_at
      )
    )
  );
