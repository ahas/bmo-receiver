-- A sound names the part it stands in by its number, so a part kept without one takes its row's, made negative.
UPDATE messages SET live = jsonb_set(live::jsonb, '{id}', to_jsonb(-rowid))::text
WHERE kind = 'live' AND live::jsonb ->> 'talk' <> '' AND live::jsonb ->> 'id' IS NULL;
