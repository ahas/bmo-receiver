# bmo/speak

Have this round's answer go out as a voice note in your own voice, your face speaking it, its words shown with the
note. It works only in your own round, for the room that round answers.

## Arguments

- `emotion`: the one emotion the answer is said with, of the set the room's block lists; default: none, said
  plainly. Pass it only when the person asks for a feeling.

## How

1. In that round, call it: `bmo use bmo/speak`, or `bmo use bmo/speak --json '{"emotion": "<one of the set>"}'`.
2. The answer is `Marked: the answer this round writes goes out as a voice note in your own voice ...`.
3. Then write your answer as you would say it aloud: plain sentences, no markup, no list, no link. Write names and
   numbers as you would write them; the voice unit works out how each word is said.
4. The answer is reviewed as every answer is, then goes out as the voice note.

A sound that is not you speaking (another voice, a sample) is made with `voice/generate` and sent with `bmo/file`.

## Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing was marked.

| Refusal | What to do |
|---|---|
| `... was reset after this turn began ...` | End the turn. Make no other call. |
| `speak says aloud the answer of a round of <agent> in the room that round answers ...` | You are not in your own round in that room. Words for another room go with `bmo/say`. |
| `<emotion> is not an emotion an answer is said with; name one of ...` | Call again with one of the emotions it names, or with none. |
| `<agent> has no voice of its own ...`, `no voice engine is named ...` | Answer in writing, and say plainly that your voice is not available. |
| `the road <road> does not perform ...` | This road carries no voice note. Answer in writing, and say plainly that this road does not carry your voice. |
| `this is a voice briefing turn ...` | Answer with the script alone. Call nothing. |
| `this is a quiet turn ...` | Send nothing into this room. Act on the instructions with your other tools, then answer <<SKIP>>. |
| `ERROR: ...` | Answer in writing. |

A turn marked VOICE BRIEFING or VOICE READING is not a voice note to send: answer with the script alone and call
nothing.
