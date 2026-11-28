# bmo/say

Hand words to another room. That room's own round takes them, writes them in its own words and reviews them as
its message; nothing you pass here reaches a room by itself. Words for the room this turn answers go into your
answer, never here: a call naming this room is refused (`isError` true), and the words belong in your message.

## How

- `bmo use bmo/say --json '{"chat": -1001, "text": "The build is done."}'` hands the words to room `-1001`.
- `reply: true` asks that room for an answer back; it comes to you as a wake in the room you asked from.
- `replyTo` makes it a reply to that message, by its number in the target room.
- `via` names another road where the target room is reached on more than one; leave it out otherwise.
- A refusal names what is wrong (a room this session does not answer, a road that does not reach it): correct that
  one thing and call again, or tell the room plainly what could not be sent.

## How your own message is written

These facts hold for the room you answer, and for the round that will write what you hand over:

- After a turn of the room's words, the receiver may ask you further questions in rounds of the same turn. Only the
  last round's answer is the message; every answer before it is notes, never sent.
- An answer opening with `<<SEND>>` is the message, in whatever round, and ends the turn there. `<<SKIP>>` anywhere
  in an answer ends it with nothing sent. `<<WAIT>>` as the first round's answer waits for more words.
- Once a message stands, a later round that shows it again is answered `<<KEEP>>` to keep it as it stands; under
  MORE FOR THIS TURN or ARRIVED MESSAGES an answer opening `<<APPEND>>` adds its words after it. An empty answer is
  no answer.
- Before a message speaks to or names a person, take what they are called from the turn's Reference block. Where it
  holds no form of address for them, read their name memories first: `brain_list` with the subject
  `{"type": "person", "key": "<their id>"}` and the type `name`, with no words. Call each by that form, one linked to
  this room before one linked to none, and never by a form they asked not to be called.
