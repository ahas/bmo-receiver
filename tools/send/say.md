# bmo/say

Hand words to another room. That room's own round takes them, writes them in its own words and reviews them as its
message; nothing you pass here reaches a room by itself. Words for the room this turn answers go into your answer,
never here.

## Arguments

- `text` (required): the words.
- `chat`: the room, by chat id; default: the room this turn answers (refused from your own round there).
- `reply`: `true` asks that room for an answer back; it comes to you as a wake in the room you asked from;
  default: `false`.
- `replyTo`: the message the words reply to, by its number in the target room; default: none.
- `via`: the road to send on; default: that room's own road. Pass it only when the room is reached on more than one
  road.

## Example

    bmo use bmo/say --json '{"chat": <chat id>, "text": "The build is done.", "reply": true}'

## The answer

`Handed to <agent> to say in chat <room> in its own turn (order <id>); nothing went out on this call, so do not send
it again.` With `reply: true` a second line may say the answer will not be brought back, because this room has
asked other rooms for several answers in a short stretch; the words were still handed.

## Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing was handed.

| Refusal | What to do |
|---|---|
| `... was reset after this turn began ...` | End the turn. Make no other call. |
| `this call was made outside any room's turn ...` | Call again with `chat`. |
| `this round of <agent> answers the room ..., so words for it go into the round's answer ...` | Put the words in your answer. |
| `this is a voice briefing turn ...` | Answer with the script alone. Call nothing. |
| `this is a quiet turn ...` | Send nothing into this room. Act on the instructions with your other tools, then answer <<SKIP>>. |
| any other sentence (no supervisor answers that room, a road that does not reach it) | Correct `chat` or `via` and call again, or tell the room plainly what could not be sent. |
| `ERROR: invalid arguments: ...` | Fix the argument it names and call again. |
| `ERROR: ...` (the receiver did not answer, or its time passed) | It may still have been handed. Do not call again in this turn; say what you tried. |

## The chat line's answer format

This is not part of `say`: it is how the receiver reads a round's answer in a room, both in the room you answer and in
the round that writes what you hand over.

- After a turn of the room's words, the receiver may ask you further questions in rounds of the same turn. Only the
  last round's answer is the message; every answer before it is notes, never sent.
- An answer opening with `<<SEND>>` is the message, in whatever round, and ends the turn there. `<<SKIP>>` anywhere
  in an answer ends it with nothing sent. `<<WAIT>>` as the first round's answer waits for more words.
- Once a message is written, a later round that shows it again is answered `<<KEEP>>` to keep it unchanged; under
  MORE FOR THIS TURN or ARRIVED MESSAGES an answer opening `<<APPEND>>` adds its words after it. An empty answer is
  no answer.
- Before a message speaks to or names a person, take what they are called from the turn's Reference block. When it
  holds no form of address for them, read their name memories first:
  `bmo use bmo/brain_list --json '{"subject": {"type": "person", "key": "<their id>"}, "type": "name"}'`. Call each
  by that form, one linked to this room before one linked to none, and never by a form they asked not to be called.
