# bmo/held_line

In a live talk, decide on the lines of yours that are held: the person spoke before they sounded, so he has heard
none of them.

## Arguments

- `act` (required): `keep` lets them sound as they stand; `drop` takes them back, and nothing of them sounds.
- `chat`: the talk's room, by chat id; default: the room this round answers.

## How

1. Weigh what he said against the held lines.
2. Where it changes nothing, keep them: `bmo use bmo/held_line --json '{"act": "keep"}'`, and do not say their
   content again. Ending the round without a word keeps them too.
3. Where your answer is now different, call `bmo/speak` instead: the new line takes their place.
4. Where nothing is to be said, `bmo use bmo/held_line --json '{"act": "drop"}'`.

A `keep` answered with words you had not read leaves the lines held: decide again by those words.

## Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing changed.

| Refusal | What to do |
|---|---|
| `Only the round that answers a live talk decides on its held lines` | You are not answering the talk. Do nothing with them. |
