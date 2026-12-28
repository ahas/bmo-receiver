# bmo/speak

Say words aloud as a voice note in your own voice, your face speaking it, its words shown with the note. It goes out
at once, in the room `chat` names.

## Arguments

- `text` (required): the written words, what the room reads of the note: plain sentences, no markup, no list, no
  link. Write names and numbers as you would write them for the eye; the voice engine's mechanical conversion reads
  them for the ear.
- `spoken`: the words the voice says in place of `text`; default: none, said as the conversion makes them. In
  Korean or English, only where the conversion left a word it could not read (see "How the voice reads `text`"); in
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
- `about`: what the words are about, in a few words, saying so where they answer him. Needed where a live talk's
  own session answers the room, which is handed the words and decides when to tell them; ignored elsewhere.
- `urgent`: with `about`, `true` where waiting costs him; default: `false`.
- `asIs`: phrases of the words that stay in the language they are in, a translation that was asked for or a quoted
  original, each written exactly as the words hold it; default: none.
- `chat` (required): the room, by chat id, this round's own included.
- `replyTo`: the message the note replies to, by its number in the room, written as a string of
  digits; default: none.
- `via`: the road to send on; default: in this round's own room the road the round answers on, in any other room
  that room's own road.

## How the voice reads `text`

The engine converts `text` by code before it speaks, and no model reads it afterwards. The conversion puts in the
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

A Korean or English note sent with no `spoken` is said as the conversion made it, left words and all, so a line you
did not look at is never refused for them.

## A language other than Korean or English

The voice engine has reading rules for Korean and English alone. In any other language, name `language`; a Latin-script
line with none, German or French, is read as English.

- Where `text` holds no figures, item number, code, path or address, send `text` alone unless it takes a
  hesitation.
- Where it holds any, write the whole line in `spoken` as a speaker of that language says it, in that language's own
  letters, every such part written out in words. No conversion needs a look first.

    bmo use bmo/speak --json '{"chat": <chat id>, "language": "de", "text": "Job#12 ist fertig.",
      "spoken": "Job Nummer zwölf ist fertig."}'

A line that still holds such a part is refused when `speak` is called, and the sentence names each one. A language the
voice cannot sound is refused too.

## A voice held to a language

Where your voice messages are held to one language and `text` is in it, nothing changes. Where `text` is in another,
`spoken` is required: the whole line said in the voice language, which the voice says in place of `text` while the
room still reads `text`. It is not held against `text` by the engine's check, and needs no look at the
conversion first. In a voice language other than Korean or English, its figures and codes are written out as above;
`language` is left out, the voice language being named for you.

## A hesitation

Where you are truly thinking or thrown as you say a line, `spoken` may be the same words in the same order with only
a hesitation and its pause added, as said in the line's language. `text` never holds it. Do not repeat or break off
the first sound of a word, and write no sigh. Add none to a line holding figures, code, an address, a path or a word
the conversion may not read: a refused check delays the answer.

## How

1. Call it: `bmo use bmo/speak --json '{"chat": <chat id>, "text": "<the written words>",
   "spoken": "<the spoken words>", "laughs": [], "cries": [], "emotion": "<one of the set>"}'`; leave `spoken` out where the
   conversion left nothing and you do not hesitate, and add `language` for a language other than Korean or English.
2. The answer says the note went out, and under which message number. In a room whose own road is the record it comes as soon
   as the words stand: the sound joins the same message once made, and words that get no sound stay written. Do not
   send them again.
3. In a live talk the answer may say the words are held, because the person spoke before they sounded or said
   something you had not read. They are kept, not refused: decide as the answer says, with `bmo/held_line` or a new
   `speak`, and never send the same words again.

A sound that is not you speaking (another voice, a sample) is no voice note: it goes out as a file, with `bmo/file`.

## Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing went out.

| Refusal | What to do |
|---|---|
| `nothing was sent into the room <room>: these words came there that you had not read ...` | Answer them together with what you were saying, once. Where they have nothing to do with it, make the same call again unchanged. In a live talk `speak` is seldom refused this way: it is held, as above. |
| `a live talk in this room is answered by its own session ...` | Call again with `about`. |
| `the words do not hold ... as asIs names it` | Write each `asIs` phrase exactly as the words hold it, or drop it. |
| `the words do not hold ... as laughs names it`, `... as cries names it` | Write each word exactly as the words hold it, or drop it. |
| `... was reset after this round began ...` | End the round. Make no other call. |
| `... no reading rules, and the line holds what must be written out: ...` | Write the whole line in `spoken` as it sounds in that language, naming `language`, and call again. |
| `no engine of the voice <name> can sound the language <tag>` | Answer in writing, and say plainly that your voice does not speak that language. |
| `the spoken words hold ...`, `the spoken words do not say the written ...`, `the spoken words leave out the written word ...` | The engine's check refused your `spoken`; the sentence names the first word that failed. Write that word as the conversion says it or in the language's own letters, and call again. |
| `what is said aloud here is in <language>, and `text` is not ...` | Keep `text`, and give in `spoken` the words to say in that language. |
| `what is said aloud here is in <language>, and this is not ...` | Write `spoken` in that language. A translation that was asked for or a quoted original goes in `asIs`. |
| `what goes out here is written in <language> ...` | Write `text` in that language; `asIs` and backticks as above. |
| `the voice engine did not check the spoken words: ...` | Call again once; if it still fails, send no `spoken` or answer in writing. |
| `<emotion> is not an emotion an answer is said with; name one of ...` | Call again with one of the emotions it names, or with none. |
| `<agent> has no voice of its own ...`, `no voice engine is named ...` | Answer in writing, and say plainly that your voice is not available. |
| `the road <road> does not perform ...` | This road carries no voice note. Answer in writing, and say plainly that this road does not carry your voice. |
| `message <id> did not arrive whole: ...; it already stands in the room, so do not send the whole of it again` | Your words stand in the room, without the sound or unseen by a chat service. Do not repeat them. Say what did not arrive and why. |
| `this is a quiet round ...` | Send nothing into this room. Act on the instructions with your other tools, then say nothing. |
| `this send closes the session ...` | Send nothing into this room. Finish the work with your other tools, then say nothing. |
| `nothing was sent: no round of <agent> that can speak stands in the room <room> now ...` | Do not call again in this turn. End it, and say the words in your next round. |
| `ERROR: ...` | Answer in writing. |
