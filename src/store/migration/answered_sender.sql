-- Whose words alone an agent's line answered, by their sender number (docs/messages.md, 「What was said elsewhere」).
ALTER TABLE messages ADD COLUMN answered_sender bigint;
