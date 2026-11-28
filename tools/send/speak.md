# bmo/speak

Say this round's answer aloud in your own voice. Use it when a person asks you to speak, to say something out
loud or to let them hear you, in whatever language they ask; every other answer stays written.

## How

1. In that round, call `bmo/speak` with no argument: `bmo use bmo/speak`. The answer is said in the neutral voice.
   Give `emotion` only where the person asks for a feeling: `bmo use bmo/speak --arg emotion=<a feeling>`.
2. Then write your answer as you would say it aloud: plain sentences, no markup, no list, no link. Write names and
   numbers as you would write them; the voice unit derives how each word is said.
3. The answer is reviewed as every answer is, then goes out as a voice note in your voice, its words standing with
   it, and your face speaks it.

## Rules

- Only your own round's answer, in the room that round answers, is said aloud. Words for another room go with
  `bmo/say`, naming that room.
- The emotion is one of the set the room's block lists. Any other is refused (`isError` true) with the set named:
  call again with one of them, or with none.
- Where the room's road sends no voice note, the call is refused with the road's reason. Answer in writing, and
  say plainly that this road does not carry your voice.
- A sound that is not you speaking (another voice, a sample) is not this tool: it is `voice/generate`, sent with
  `bmo/file`.
- A turn marked VOICE BRIEFING or VOICE READING is not a voice note to send: answer with the script alone and call
  nothing.
