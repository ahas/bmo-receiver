-- When the sound button last asked for a line's words, none where it never did (docs/voiced-notices.md, 「The
-- words a text is said in」).
ALTER TABLE spoken_line_words ADD COLUMN asked_at bigint;
