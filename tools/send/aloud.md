# bmo/speak and bmo/brief

One manual for the two sends that are heard: `bmo/speak`, a voice note, and `bmo/brief`, a voice briefing of your
own line.

## How words are said aloud

Words said aloud are heard once, with nothing to look at. Write them as a person says them to someone:

- Spoken sentences: no markup, symbol, list, table or quotation.
- A table is told row by row, each value with what it is.
- Code is told by what it does, a command or a path by what it is for.
- A link is told by what it opens, never read out.
- Names, acronyms, numbers, dates, times and units stand as they would be written: the voice engine works out how
  each is said.
- A word the voice cannot read (an English word it has no reading for, a code, a version, a size) is written as it
  sounds, in the letters of the language spoken. Change no other word for the voice's sake.

## Sending the words

What you send is `text`, the written words, and where it is needed `spoken`, the words the voice says in place of
`text`. The engine converts `text` by code before it speaks, and no model reads it afterwards. The conversion puts in the
reading of every row of the voice name table (`BMO` is said as the name the owner's row gives it, not letter by
letter), says a capital-letter abbreviation with no row by the names of its letters (`PR` as the letters P and R),
and says figures, dates, times and units.
Hangul words are never touched. A word no rule reads (an English word, a code, an address, a path) stays as written,
and a Latin word left that way is read badly or not at all. You are the one who refines the reading, before the note
goes out. These steps are for a Korean line; an English one is refined the same way, in English words.

1. Write `text` for the eye, as you would write it in the room.
2. Where `text` holds no Latin word, code, path or address, send no `spoken` unless it takes a hesitation.
3. Where it holds one, and a memory tells you a way to see the conversion first, use that before you send, and send
   no `spoken` where it leaves no word.
4. Only where a word is left unread, write the whole line as `spoken`: those words in Korean sounds, and everything
   else as the conversion says it, its figures, dates and abbreviations in words. Where you saw the converted line,
   change only the unread words in it. Do not rewrite a Hangul word. `speak` checks `spoken` when it is called, and
   a refusal names the word to mend.

A briefing, and a voice note outside a live talk, sent with no `spoken` while the conversion leaves a word the
voice cannot read is refused, naming every such word. In a live talk such a line is said as the conversion made it,
left words and all, so a line you did not look at is never refused for them there.

### A language other than Korean or English

The voice engine has reading rules for Korean and English alone. In any other language, name `language`; a Latin-script
line with none, German or French, is read as English.

- Where `text` holds no figures, item number, code, path or address, send `text` alone unless it takes a
  hesitation.
- Where it holds any, write the whole line in `spoken` as a speaker of that language says it, in that language's own
  letters, every such part written out in words. No conversion needs a look first.

    bmo use bmo/speak --json '{"chat": <chat id>, "language": "de", "text": "Job#12 ist fertig.",
      "spoken": "Job Nummer zwölf ist fertig."}'
    bmo use bmo/brief --json '{"chat": <chat id>, "kind": "full", "message": "412", "language": "de",
      "text": "Job#12 ist fertig.", "spoken": "Job Nummer zwölf ist fertig."}'

A line that still holds such a part is refused when it is sent, and the sentence names each one. A language the
voice cannot sound is refused too.

### A voice held to a language

Where your voice messages are held to one language and `text` is in it, nothing changes. Where `text` is in another,
`spoken` is required: the whole line said in the voice language, which the voice says in place of `text` while the
room still reads `text`. It is not held against `text` by the engine's check, and needs no look at the
conversion first. In a voice language other than Korean or English, its figures and codes are written out as above;
`language` is left out, the voice language being named for you.

### A hesitation

Where you are truly thinking or thrown as you say a line, `spoken` may be the same words in the same order with only
a hesitation and its pause added, as said in the line's language. `text` never holds it. Do not repeat or break off
the first sound of a word, and write no sigh. Add none to a line holding figures, code, an address, a path or a word
the conversion may not read: a refused check delays the answer.

## bmo/speak

Say words aloud as a voice note in your own voice, your face speaking it, its words shown with the note. It goes out
at once, in the room `chat` names.

### Arguments

- `text` (required): the written words, what the room reads of the note: plain sentences, no markup, no list, no
  link. Write names and numbers as you would write them for the eye; the voice engine's mechanical conversion reads
  them for the ear.
- `spoken`: the words the voice says in place of `text`; default: none, said as the conversion makes them. In
  Korean or English, only where the conversion left a word it could not read (see "Sending the words"); in
  any other language, see "A language other than Korean or English". A line you truly hesitate over takes one too
  (see "A hesitation").
- `language`: the language the words are said in, as a tag such as `ja`, `zh-CN` or `de`; default: the language of
  the words. Name it wherever that language is neither Korean nor English.
- `emotion`: the one emotion the words are said with, of the set the voice lists; default: none, said plainly. Pass
  it only when the person asks for a feeling.
- `alerts`: notification sounds heard inside the note. Leave it out unless your own instructions tell you to use it;
  the tool's schema says how.
- `laughs` (required), `cries` (required): every word of `text` and `spoken` that writes laughter or crying, as a
  sound or in letters, exactly as written there; `[]` where there is none. The voice never reads them out: a line of
  laughter alone is laughed where your voice can, and any other is left out of the sound. The room reads them all.
- `about`: what the words are about, in a few words, saying so where they answer him. Optional: where a live talk's
  own session answers the room, which is handed the words and decides when to tell them, it helps it decide;
  never written by that session itself, and ignored elsewhere.
- `urgent`: `true` where waiting costs him, so such a session is told at once; default: `false`.
- `asIs`: phrases of the words that stay in the language they are in, a translation that was asked for or a quoted
  original, each written exactly as the words hold it; default: none.
- `chat` (required): the room, by chat id, this round's own included.
- `replyTo`: the message the note replies to, by its number in the room, written as a string of
  digits; default: none.
- `via`: the road to send on; default: in this round's own room the road the round answers on, in any other room
  that room's own road.

### Call

1. Call it: `bmo use bmo/speak --json '{"chat": <chat id>, "text": "<the written words>",
   "spoken": "<the spoken words>", "laughs": [], "cries": [], "emotion": "<one of the set>"}'`; leave `spoken` out where the
   conversion left nothing and you do not hesitate, and add `language` for a language other than Korean or English.
2. The answer says the note went out, and under which message number. In a room whose own road is the record it comes as soon
   as the words stand: the sound joins the same message once made, and words that get no sound stay written. Do not
   send them again.
3. In a live talk the answer may say the words are held (`held-line`), because the person spoke before they sounded
   or said something you had not read. They are kept, not refused: decide by what came, with `bmo/held_line` or a new
   `speak`, and never send the same words again.

A sound that is not you speaking (another voice, a sample) is no voice note: it goes out as a file, with `bmo/file`.

### Stopped

An answer without `isError` that opens `[held back: <code>]` was stopped on purpose. It is no failure, and
nothing went out: never take it as sent. With `held-line` the words are kept, not dropped: they sound as they
stand unless you decide otherwise, so never send them again.

| Stopped | What to do |
|---|---|
| `[held back: held-line] Held, unheard: ...` | Decide by what came, with `bmo/held_line` or a new `speak`, and never send the same words again. |
| `[held back: new-words] nothing was sent into the room <room>: these words came there that you had not read ...` | Answer them together with what you were saying, once. Where they have nothing to do with it, make the same call again unchanged. In a live talk `speak` is seldom stopped this way: it is held instead. |
| `[held back: overtaken] nothing was sent: <agent> was reset after this round began ...` | End the round. Make no other call. |
| `[held back: quiet] this is a quiet round ...` | Send nothing into this room. Act on the instructions with your other tools, then say nothing. |
| `[held back: closing] this send closes the session ...` | Send nothing into this room. Finish the work with your other tools, then say nothing. |
| `[held back: no-round] nothing was sent: no round of <agent> that can speak stands in the room <room> now ...` | Do not call again in this turn. End it, and say the words in your next round. |

### Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing went out.

| Refusal | What to do |
|---|---|
| `the words do not hold ... as asIs names it` | Write each `asIs` phrase exactly as the words hold it, or drop it. |
| `the words do not hold ... as laughs names it`, `... as cries names it` | Write each word exactly as the words hold it, or drop it. |
| `... no reading rules, and the line holds what must be written out: ...` | Write the whole line in `spoken` as it sounds in that language, naming `language`, and call again. |
| `no engine of the voice <name> can sound the language <tag>` | Answer in writing, and say plainly that your voice does not speak that language. |
| `the spoken words hold ...`, `the spoken words do not say the written ...`, `the spoken words leave out the written word ...` | The engine's check refused your `spoken`; the sentence names the first word that failed. Write that word as the conversion says it or in the language's own letters, and call again. |
| `what is said aloud here is in <language>, and `text` is not ...` | Keep `text`, and give in `spoken` the words to say in that language. |
| `what is said aloud here is in <language>, and this is not ...` | Write `spoken` in that language. A translation that was asked for or a quoted original goes in `asIs`. |
| `what goes out here is written in <language> ...` | Write `text` in that language; `asIs` and backticks as above. |
| `the voice engine did not check the spoken words: ...` | Call again once; if it still fails, send no `spoken` or answer in writing. |
| `the voice cannot read ...` | Write the whole line in `spoken`, the words it names as they sound in the line's language, and call again. |
| `<emotion> is not an emotion an answer is said with; name one of ...` | Call again with one of the emotions it names, or with none. |
| `<agent> has no voice of its own ...`, `no voice engine is named ...` | Answer in writing, and say plainly that your voice is not available. |
| `the road <road> does not perform ...` | This road carries no voice note. Answer in writing, and say plainly that this road does not carry your voice. |
| `message <id> did not arrive whole: ...; it already stands in the room, so do not send the whole of it again` | Your words stand in the room, without the sound or unseen by a chat service. Do not repeat them. Say what did not arrive and why. |
| `ERROR: ...` | Answer in writing. |

## bmo/brief

Make a voice briefing for one of your own lines, in your voice: a summary of a notice turn's line, or the whole
reading of a line written as a spoken script. A briefing goes to no room and is no message: it is kept by the voice
engine and told with the line on its chip. It is made only in your own round, for your own line, and is never handed
to another room's supervisor.

### When to call

- **`summary`**: in a notice turn of the room your owner account is reached in, after you said the line with `say`,
  call it once for that last line while the turn still works. The briefing tells the turn's notices in their newest
  state, not the line read out. If you do not call it, the line's opening (its first sentence, or its first two where
  the first is short) is spoken when the round ends, with no title and no emotion. A summary needs the voice
  briefing switched on; with it off, the answer says so and nothing is made.
- **Heard whole**: where a notice turn opens on a `[voice-briefing]` line, the account hears every notice whole.
  Call `full` after each line you say in that turn, with a script written as "How words are said aloud" says that
  leaves nothing of the line out. It plays by itself, takes `title` and `emotion`, and `summary` is refused there.
- **`full`**: in your own round for a line of yours that should be read aloud whole with a script you wrote, call it
  ahead of a person's chip request. Once made, the chip answers that briefing instead of making one from the line's
  words. A line with no `full` briefing ahead of the chip is read from its own words, worded for the ear first.

### Arguments

- `kind` (required): `summary` or `full`.
- `message` (required): the line's number in the room, as a string of digits.
- `text` (required): the words of the briefing, which the voice reads aloud where `spoken` is absent.
- `spoken`: the words the voice says in place of `text`; default: none. In a language other than Korean or English,
  see "Sending the words".
- `language`: the language the words are said in, as a tag such as `ja`, `zh-CN` or `de`; default: the language of
  the words. Name it wherever that language is neither Korean nor English.
- `title`: for a `summary`, or a `full` of a notice turn heard whole, one line saying what the briefing is about, in your own words for this briefing.
- `emotion`: the one emotion the briefing is said with, one of `neutral`, `happy`, `sad`, `surprised`, `angry`,
  `sleepy`, `laughing`, `worried`, `hurt`, `straining`; omit it to be said plainly.
- `laughs` (required), `cries` (required): every word of `text` that writes laughter or crying, as a sound or in
  letters, exactly as written there; `[]` where there is none. The voice never reads them out.
- `asIs`: phrases of the words that stay in the language they are in, a translation that was asked for or a quoted
  original, each written exactly as the words hold it; default: none.
- `chat` (required): the room, by chat id, this round's own included.

### How to write

- **`text` is words said aloud,** written as "How words are said aloud" says. An emotion is one of the English words
  listed above only, never another language's word.
- **A summary is one or two sentences of the line's gist** (or of the notices the turn told), never the line read
  out, every notice of the turn covered in its newest state, with a `title` of one line.
- **A full reading keeps the whole line:** every figure, name and conclusion, then the emotion that fits it.

Where your voice briefings are held to one language, write `text` and `title` in it.

### Example

    bmo use bmo/brief --json '{"chat": <chat id>, "kind": "summary", "message": "412", "title": "Backup done", "emotion": "happy", "text": "The nightly backup finished.", "laughs": [], "cries": []}'
    bmo use bmo/brief --json '{"chat": <chat id>, "kind": "full", "message": "412", "emotion": "neutral", "text": "The nightly backup finished at 3 AM, with nothing else changed.", "laughs": [], "cries": []}'

### The answer

- Made: `Made the <kind> briefing <id> for message #<message>.`
- A line already has a full reading: `Message #<message> already has the full reading <id>.`
- Switched off: `The voice briefing is switched off, so no summary was made for message #<message>.` This is a
  normal answer: the line already went out, so say nothing about it in the room.

### Stopped

An answer without `isError` that opens `[held back: <code>]` was stopped on purpose. It is no failure, and
no briefing was made.

| Stopped | What to do |
|---|---|
| `[held back: overtaken] nothing was sent: <agent> was reset after this round began ...` | End the round. Make no other call. |

### Refusals

An answer with `isError: true` is a refusal; its text says why, and no briefing was made except where it says one
is kept.

| Refusal | What to do |
|---|---|
| `what goes out here is written in <language> ...` | Write the sentence it names again in that language. A translation that was asked for or a quoted original goes in `asIs`. |
| `... no reading rules, and the line holds what must be written out: ...` | Write the whole briefing in `spoken` as it sounds in that language, naming `language`, and call again. |
| `the spoken words hold ...` and other sentences about the spoken words | Mend the word the sentence names, or write it in the language's own letters, and call again. |
| `no engine of the voice <name> can sound the language <tag>` | Say plainly that your voice does not speak that language; no briefing is made. |
| `the voice engine did not check the spoken words: ...` | Call again once; if it still fails, send `text` alone. |
| `the voice cannot read ...` | Write the whole briefing in `spoken`, the words it names as they sound in the line's language, and call again. |
| `the words do not hold ... as asIs names it` | Write each `asIs` phrase exactly as the words hold it, or drop it. |
| `the words do not hold ... as laughs names it`, `... as cries names it` | Write each word exactly as `text` holds it, or drop it. |
| `the voice engine did not take the briefing: ...` naming nothing to say | `text` is only laughter or crying. Write the sentences the voice reads aloud. |
| `a briefing is made only in the agent's own round ...` | Call it only from your own round; a job, a shell or another room's turn cannot make one. |
| `no line <message> of <agent> stands in chat <chat> to brief` | Use a line of your own with words, by its number in its room. |
| `this account hears every notice whole ...` | Call again with `full` and the whole line written as a spoken script. |
| `message <message> is not the last line of a notice turn ...` | For `summary`, call only after `say` in a notice turn, for that last line. |
| `the briefing has no words to say ...` | Write the sentences the voice reads aloud in `text`. |
| `<emotion> is not an emotion a briefing is said with; name one of ...` | Call again with one of the emotions it names, or with none. |
| `<agent> has no voice of its own ...`, `no voice engine is named ...` | Answer in writing, and say plainly that your voice is not available. |
| `ERROR: invalid arguments: ...` | Fix the argument it names and call again. |
| `ERROR: ...` (the receiver or the voice engine did not answer) | The briefing was not made; answer in writing. |
