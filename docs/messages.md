# Messages in and out

What becomes of a message a chat service hands in (how it is archived, what each kind turns into, how many have
read it, how far an agent has read), what an agent can send back, how words anything else wants said reach the room's supervisor,
and when a room sees it typing.

## The archive

- **Every message a chat service hands in, in every chat, is stored** in the receiver's database together with its
  sender.
- **One decision settles whose every handed-over line is, by what is known of the line, never by the room's
  `identity` alone.** A room read through a person's own messenger account files the agent's avatar lines and that
  person's words under one and the same number (`docs/receiver.md`, 「A room read through a person's account」), so
  the number says nothing on its own. The decision runs in this order, and the whole receiver asks it in one place:
  - a line that came in on the record road — put in on the console, or by a program, for a person — is that
    person's, whatever it begins with and whatever the room's `identity` is; the name tag is read on lines a chat
    service hands over, never on these;
  - a line a chat service put in its own room, standing under no sender, is nobody's words;
  - a line a chat service read in the agent's avatar voice, `human-avatar`, is the agent's where it stands under a
    number the road files an agent's words under: the room's `identity`, or the number this service gave one of
    the platform's registered agents. No voice decides alone, because what a voice says is the service's own: one
    that hands over every line it reads through a person's account in the avatar voice (bmo-kakaotalk's
    `docs/kakao.md`, 「The avatar mode」) says nothing of who spoke, and the line's number says everything. A line
    under any other number is whoever's messenger numbered it, whatever voice it came in;
  - a line that stands under the room's `identity` — what the room's road answers as the number the agent's words
    are filed under there, the service's own account where it reads the room with one (`docs/receiver.md`,
    「Identity, and reaching the administrator」) is the agent's, its name tag among the registered agents' being its mark. Where the line was read through a person's own messenger account, that `identity` is the number the
    account it was read through speaks the room under: a line under it carrying neither the avatar voice nor a name
    tag stays the agent's only where this chat service filed one of the platform's registered agents under that
    number, or where the service speaks in the room with an account of its own, and is that person's every other
    time. Which accounts speak a room is the road's own answer for it, and where that answer names no voices, the
    service's declaration: a voice of the service's own, `bot-account` or `own-account`, standing active
    (`docs/receiver.md`, 「A room read through a person's account」). No list of people's numbers is asked here, and
    the receiver keeps none: a person whose number the deployment's owner, an account's record identity and the
    web unit's link of a sender to a user all know nothing of is a person in such a room like every other;
  - a line standing under any other number is the agent's where this chat service gave that number to one of the
    platform's registered agents — a room with several answerers files each under the number its own account has
    there, and only the voice the road itself speaks in stands under the room's `identity` — and otherwise a
    person's, whoever's messenger numbered it. One number stands under one user of one chat service in the record,
    so a person never wears an agent's number on a road they both speak in.
- **A line the decision judges the agent's is kept as its own send would be kept:** as the words of the agent whose
  name tag they begin with, the tag taken off, else of the agent the record already keeps on that line, else of the
  agent this chat service files its words under the line's number, else of the default answerer; under the name the
  agent's sends stand under (the deployment's sender name for the configured agent, every other agent's label) and
  in the voice the provider handed it over in, never under the name the platform shows that number by. The kept row
  carries its agent's name, and every reading that afterwards asks whose a kept line is reads that mark
  (`docs/wake.md`, 「Who reaches the session」), never a sender's number. So a read of the agent's own send that the
  provider did not take for its echo still stands as the agent's line, and like every word of the agent's own it
  wakes nobody. The lines the receiver says itself in a room, asked by nobody or fixed, are kept with the agent that
  says them: the default answerer's where a line names none.
- **Rows kept before the record marked whose a line is take the agent named under their number** as the receiver
  starts: an unnamed row under a number the record names exactly one agent under, which is none of the readings of
  a person (the deployment's owner, an account's record identity, a sender the web unit links, or any number while
  the web unit cannot be asked, which the pass asks again a minute later), under a name the agent's own rows there
  stand under, and which was not heard through a person's account. A named row is never touched, so the pass
  writes nothing once it has run.
- **A name tag is the chat service's mark, never the record's words.** An agent's words that go out in the owner's
  own account carry its name tag before them (`docs/receiver.md`, 「A room's chat providers」), so a reader of the
  room tells them from the owner's; the record keeps the words alone and the speaking agent beside them, and the
  console draws the agent's name and picture from that.
  - A send is kept with the words alone: where the words the agent wrote already begin with the tag its send
    carries, the tag is taken off them in the record, as the chat service puts it there once and never twice.
  - What goes on to the room's other chat services carries the speaking agent's tag as its `prefix` too: its words
    copied to another service and an act on its message carried there, so a service sending them in the owner's
    account marks them the same way.
  - An edit handed back of a line the decision keeps as an agent's is read the same way, so the record's words
    stay without the tag.
  - A line standing under the room's `identity` is read against every registered agent's name tag, compared as
    written, its emoji included: the longest one the line's typed words begin with, followed by white space (the
    line break a send puts there, or a space on lines kept from before it) or by nothing, names the agent, and it
    is taken off with the one white space character after it, from the typed words and from the message's words
    alike, a placeholder the service writes before the typed words left as it stands. A line beginning with no tag
    is taken as it stands, so a service that took the tag off itself is read the same way.
  - **The tag says which agent, never whether one:** it is read on a line standing under the number the agent's
    words go under in that room, and on no other. A tag typed by a member of a group, or by a stranger to the
    room, marks nothing and is kept as it was typed, and their line wakes on it as any other word does. A line
    that came in on the record road is never read against the tags at all.
  - The tags read are the registrations' as they stand at the hand-over: the agency's own name tag, else the
    policy's default made of the agent's label.
- **A line kept under the wrong speaker is filed again on the record alone** (`PUT
  /rooms/{roomId}/messages/{messageId}/speaker`, `docs/api.md`, 「Messages」): where the message stands under the
  named agent's own number in its room on the road it came by, the number `GET /rooms/{roomId}/own-number` reads
  off that road, it takes that agent's name, the agent and the voice the road answers the room by. Its sender, words,
  time and number stay as they are, nothing goes to a chat service, and the room's screens are told with
  `message.changed`. A message under any other sender is refused, so no person's words are filed as an agent's.
- **An answer of an agent's own is stored with how long the room waited for it**: the whole seconds from the arrival
  of the earliest message that answer answers to the moment the answer went out, both ends on the chat service's
  own clock; an answer that began no wait is stored without one.
- **A message handed over again under a number the room already keeps is that message, read again,** live or from
  the room's past alike. The provider's copy of a send the receiver carried to it is taken for the kept send and
  writes nothing (`docs/receiver.md`, 「A room's chat providers」); any other hand-over of a kept number writes the
  row again on these terms:
  - **What the receiver wrote of it stays:** how long the room waited for it and the round that answered it, its
    kind, its edit, deletion and pin on the record, its reactions, what was heard of it, its stored picture where
    the hand-over brings none, and its forwarded copy and judged note. A message edited or deleted on the record
    keeps the record's words.
  - **Whose words it holds stays where the hand-over names nobody:** a kept agent's line, the receiver's own send
    or one filed as the agent's, keeps its agent, the name its sends stand under and its voice, whatever the
    provider calls its sender. A hand-over the one decision judges the agent's files it as the agent's line, the
    agent named as above: by its name tag, else the kept one, else the agent this chat service numbers by the
    line's sender, else the default answerer; one it judges a person's names no agent.
- **Rows the record misfiled as an agent's are mended from the record alone** (`POST /rooms/{roomId}/line-mends`,
  `docs/api.md`, 「Messages」; the unit command's `room mend-lines`, `docs/boundary-api.md`). Two faults made
  them: a room read through a person's own account, where their number is the room's `identity`, and a chat
  service that reads every line of such an account in the agent's avatar voice, which let a member's line be kept
  as the agent's under the member's own number. The list each row is judged against is the shape of those faults,
  read off the row and the room as its road answers it now: a row kept in `human-reader`, the voice of a person's
  own words which no room is answered by, is its person's whoever wears the number; a row kept in the agent's
  avatar voice is the person's where its number says no agent speaks there, neither the room's `identity` nor a
  number this road files an agent's words under, and where that same number stands in the room's own record as
  somebody's line with no agent on it, the record's own witness that the number is a person's; and a row the
  record holds with no voice is a person's where its sender is one of the readings the receiver has of a person,
  the deployment's owner, an account's record identity or a sender the web unit links to a user. The receiver's
  own keeps stand: its fixed line, and an agent's send under the number that road filed that agent. A row the
  list reaches loses its agent and takes its person's name: the name the room's record last showed that sender by
  on a line of nobody's agent, else the name it holds for that sender, else the name the web unit's user of that
  sender carries. Every other row stands as it is, the avatar voice and the name tag among them, and every row
  whose sender the record, the deployment and the web unit together make nobody a person, an agent's own number
  among them. The pass says its whole list before it writes, `dryRun` writing nothing, and names the rows it took
  and the rooms they stand in. A line that carries a file the fault never kept is asked of the room's
  chat service by the number its delivery there was answered under, and what comes back is kept as a late file is
  (`docs/room-files.md`, 「Files filled in later」) and heard where it is a voice note, when the caller asks for
  files; the pass says what each row's road answered. A number that no longer stands as an agent's anywhere loses
  the agent's picture it had been made to wear.
  - **Where files are asked, the pass fills the rows the room holds nothing of**: a row with no words, no picture
    and no kept file, whose copy the room's road took and answered a number for, is asked of that road by that
    number alone, and again naming the second the row holds where that first ask gives nothing
    (`docs/room-files.md`, 「Files filled in later」), kept and heard as a mended line's file is, and recorded in
    `message_file_asks`. A row an earlier ask left with nothing stands in the list again, since a past ask proves
    only that the way it was asked fetched nothing, and the record of the ask is rewritten with what this pass
    fetched. The room is asked whole, and a dry run lists the rows without asking any of them.
  - **Where files are asked, the pass hears the room's voice notes that were never heard**: the rows saying
    their hearing failed, whose recording still stands in the message-file store (`docs/room-files.md`, 「Message
    files」). Each is handed to the listening tool again the way a live note is (「Every kind of message」), and the
    pass says which it heard, how long each ran, and why another could not be heard. A note with no recording
    kept, and one already heard, are nothing to take up. The room is asked whole: a room with nothing to mend is
    heard in the same pass, and a dry run lists the notes without hearing any of them.
  - **The rest is the provider's:** who sent it by number, when, its words, what it answers, the road it came by,
    the person's account whose messenger account heard it where the road read through one
    (`docs/receiver.md`, 「A room read through a person's account」), and its album.
- **An agent can scan the whole archive,** newest to oldest, with its `archive_scan` tool (`bmo archive scan` under
  it), or read one message by its number with its `id`.
- **A scan answers under the standing ceiling on what a verb returns**: the messages that fit, a long one cut in
  place, and the id to carry on from, while `--id` hands back the one message it names whole.

## A sender matched to the room's members

- **A message's sender is the person the room's member list names,** under the number the room's own road gives
  that person, so the face the console draws beside a message, the member sheet (`docs/api.md`, 「Rooms」) and the
  profile pictures (`docs/pictures.md`, 「Profile pictures」) name one person by one number.
- **A road can number one person twice:** words kept under a number the road gave when it read the room another
  way, and the same person in the room's member list under the number the road gives now. Such a sender holds no
  profile picture, since the road keeps its pictures under the number it gives now.
- **As the service starts, once the profile pictures are taken,** every room whose own road carried words from a
  sender that holds no picture has that road's member list asked once. Each such sender of the words that came on
  that road is compared by nickname, the name its words were archived under, with the names the list gives:
  - **one member of that nickname, with a number:** the sender's messages in that room, its mute there and its
    reactions there move to that member's number, in one write; the names the messages were archived under stay
    as they were;
  - **no member of that nickname:** nothing moves, since the person left the room or the list does not show them;
  - **two or more members of that nickname, or several nicknames of the sender naming different members:** nothing
    moves, and the log names the room and the nickname, since the name alone cannot say which person it is.
- **Never moved:** the owner's number and every number the room's road maps onto the owner, every number an
  agent's own words stand under, and a sender the member list already names. A room whose road lists no members,
  holds none of the room or does not answer is left as it stands and asked again at the next start.

## Secrets taken out

- **A message's words are read for secret-shaped runs before anything keeps or forwards them,** and each run is
  replaced by the marker `<redacted-secret>`: in the row the record keeps, in what is carried to the room's other
  providers, in what a turn is handed and in what the console's live events and pages read. So are the words of an
  edit, a file's caption, every string of the payload a chat service hands over beside a message and of the fields
  of a line it hands over as one, what the listening tool heard in a voice note, the new words a person's edit from the console
  carries, and the words and captions an account puts in a room from the console
  (`docs/receiver.md`, 「Words from the console」), the progress lines a working turn's picture carries
  (`docs/receiver.md`, 「The event stream」), and the thinking block that picture carries (「A working turn's
  thinking」 below).
- **The shapes are the base library `bmo-secret-shapes`'s** (bmo-chat's `docs/secret-shapes.md`), read in the order
  it lists them, each a regular expression with a name; where a shape names a part of its run `secret`, that part
  alone is replaced, so a `name=value` keeps its name and loses its value. The marker is the library's own,
  which the receiver takes as it stands. As it stands the library holds a platform's 64-character
  hexadecimal token; the provider keys written `sk-` and a run after it (OpenAI, OpenRouter, DeepSeek and
  Anthropic alike), GitHub's personal, OAuth and app tokens, Slack's tokens, an AWS access key id, a Google API key
  and a Hugging Face token; a JWT; a Telegram bot token; the session strings Telethon and Pyrogram write, a run of
  three hundred or more base64 letters; a PEM private key block, to its end or to the end of the words where it has
  none; the password in a link's user part, `scheme://user:password@host`; the credentials after `Authorization:
  Basic` and the token after `Bearer`, twenty or more characters; and a name ending in `key`, `token`, `secret`,
  `password`, `passwd`, `sig` or `signature`, in any case, set with `=` or `:` to a value of twelve or more
  characters, which takes a signed link's signature (`sig`, `Signature`, `X-Amz-Signature`, `X-Goog-Signature`)
  and its session token (`X-Amz-Security-Token`) as it takes an `access_token` or an `api_key`. Each is narrow
  enough that an ordinary sentence in any script, and a commit's forty-character hash, stand as they were written.
- **A shape may name the runs it spares,** each a regular expression of its own: a run of the shape that lies
  wholly inside a run of one it spares stands, and every other shape still reads it.
- **The session string spares an http(s) link.** A run of three hundred or more base64 letters inside a link is the
  link's own: a redirect target written in base64 (a price site's bridge to a shop), an ad click's path, a page's
  saved search. It stands, and the link opens where the record and the console show it. Every other shape still
  reads the link, so a value set by a secret's name, a signed link's signature, a JWT, a 64-character hexadecimal
  run, a provider key, a password in the user part and every narrower shape is taken out of a link as it is out
  of a sentence.
- **A link's `key` parameter is taken out as any named value is,** whatever the link: a service's API key goes by
  that name as often as a news article's or a shared page's id does, and the words alone cannot tell them apart.
- **The named value spares a console secret-request link,** which carries no secret but names one: a link to the
  console's page of a room, `…/rooms/<room>?…`, whose `secret` query parameter is a secret's file name (letters,
  digits, dots, dashes, underscores and percent-encoded characters), with nothing beside it but the `kind`,
  `fields`, `for` and `user` parameters. The console reads the file name and the fields off the link, so the link
  stands whole. A link carrying any other parameter is no such link, and a key, token or password value written in
  a link's query or as `KEY=VALUE` anywhere else is taken out.
- **The value is kept nowhere and handed to no one:** no row, no copy carried to a provider, no turn and no log
  line carries it. Every row the record writes holds its words and its transcript as the shapes leave them, an
  agent's own answer among them, though what an agent sends is its own words and goes out as it wrote them. For a
  message a chat service handed over, the journal says how many runs it lost, by its room and number, and nothing
  of its words.
- **The marker is no word to the wake** (`docs/wake.md`, 「The names and the window」).
- **A message of the owner's that holds the marker reaches a turn with a note** beside it: a secret was taken out
  before the message was kept or passed on, the agent is never shown it, and the agent tells the owner so in its
  own words, with where a secret goes instead: `bmo-secret put <name>`, a command on the operations machine that
  reads the value from a hidden prompt, or the console's secret store, 「비밀 보관함」. The note is read off the
  marker the row holds, so a row `redact-kept` cleaned carries it as well.
- **A row kept without this reading is cleaned by `bmo-receiver redact-kept`** (`docs/boundary-api.md`, 「The
  service and its commands」), which reads the same shapes over the record's rows in place.

## Every kind of message

- **What a message is, the chat service says.** A message arrives as the chat protocol's `ChatMessage`: its words,
  and for every kind that is not plain words (a location, a contact, a poll, a sticker, a video, a voice note, a
  document, someone joining or leaving, a pin, a title change) the short bracketed placeholder its chat service
  writes for it, carrying what a reader could act on, plus the caption when there is one. It is archived and
  routed like any message. A message whose only words are a thing it carried reaches the session with that thing's
  note beside its empty words (`docs/room-files.md`, 「Who a file wakes」; `docs/pictures.md`, 「Pictures
  received」), never as a line with nothing in it.
- **Anything forwarded is prefixed with who it came from,** as the chat service hands it over.
- **A voice note is heard before it reaches the turn.** Once its recording stands, the receiver hands the saved
  file to the listening tool (`ear/listen`, through the tool host) and keeps what was heard, how long it ran and whether
  it could be heard on the message's row. The turn reads it as a voice message with its length and its transcript;
  a recording that could not be heard is one line saying so, never silence. The console shows the transcript under
  the player. A voice note still being gathered is heard when its file comes. A row left saying its hearing failed
  is heard again when the room's lines are mended, the recording the store keeps asked of the same tool (「The
  archive」).
- **A signed-in person acts on a message from the console** as the agents do on the record: reacts, pins, edits
  and deletes their own, and sends a sticker of the record's set (`docs/api.md`, 「Messages」); a room's pinned
  messages are listed newest pin first. An edit or a delete of an agent's message goes to each chat service through
  the account that sent it, which alone may change it: the agent's own account where it holds one there, the
  service's own otherwise, whoever asked from the console.
- **An account forwards a message from the console** into another room: a copy kept there as the forwarding
  account's, a call naming no account refused, marked as forwarded with where it came from and who said it,
  carried out on that room's own road and waking nobody
  (`docs/api.md`, 「Sends」). A picture the message stores is kept again under the copy, so the copy shows and
  reads as a picture wherever the original does, and goes to the room's other providers as a picture with the
  message's words as its caption; a picture whose file is no longer there leaves the copy with the words alone.
- **An edit (`POST /edited`) changes the archived text in place and wakes nobody.**
- **A message kept in a room goes to each of the room's other chat providers** (`docs/receiver.md`, 「A room's
  chat providers」); a message read back from a room's past goes nowhere.

## What an agent can send back

- **Words go out only as a round's message.** The agent's words reach a room as the answer of its round there,
  written by its message turn and checked by its instruction stages (`docs/instruction.md`), with what the answer's marks ask of it:
  - a reply pinned to a message (`<<REPLY>>`);
  - an answer folded where its road's dialect folds (`<<FOLD>>`, `docs/wake.md` 「Folds」).
- **Each send is an entry of the send tool** (`docs/chat-mcp.md`), and some are a noun of the receiver's command
  line (docs/boundary-api.md, 「The unit command」). A send carries no words of its own. In the agent's own round
  it carries what holds none, into any room the agent answers, and anything asked from outside that round is
  handed to the room's supervisor (「Words handed to the room's supervisor」):
  - a photo, or several as one album, with no caption (`photo`; `bmo photo`);
  - a file from this machine, or several as one album, with no caption (`file`);
  - an emoji reaction (`react`; `bmo react`, allowed in restricted runs too);
  - one of its own stickers (`sticker`; `bmo sticker`, from the sticker set the deployment names, picked by
    feeling emoji, allowed in restricted runs too, archived like a received sticker);
  - a pinned message (`pin`; `bmo pin`, the owner's alone by the session's judgement);
  - a fair draw and its room line (`random_draw`; `bmo draw draw`, `docs/random-draw.md`).
- **A line, a spoken talk, a voice note and a caption are words.** `say` (`bmo room say`), a spoken talk
  (`bmo talk --voice`, the act `talk`), `voice`, and a `photo` or `file` naming a `caption` are each refused in the
  round's own room and handed everywhere else (「Words handed to the room's supervisor」).
- **The round's own answer goes out said aloud where the round asks it.** `speak` carries no words: in the agent's
  own round it marks the answer that round writes and its stages check to go out as a voice note in the agent's own
  voice, and it is refused anywhere else (`docs/voiced-notices.md`, 「An answer said aloud」).
- **A send asks the room's road first:** the road its caller's turn is read on (`via`) where that road answers in
  the room, the room's own otherwise; the agent whose turn it is, which sends only into a room it answers and only
  where its role gives sending; and whether the road performs the verb at all, as its chat service's capabilities
  declare. A refusal is the road's one sentence, and nothing is sent.
- **Every send goes through bmo-chat-client** to the chat service the room's road names (`POST /send`,
  `POST /media`), in the words' form the dialect of that chat service reads (`POST /dialect/read`).
- **A send that puts a message in the room is kept in the room's record as the words of the agent it went out
  as,** whichever road carried it, the road's own voice where no agent's turn asked it. It is kept once the road
  has answered, under the number the road gave the message (`docs/unified-bmo.md`, 「The cases」), the record's
  own number where the road is the record or gave none, filed under the number the room's road gave the agent
  where it numbered it and under who the agent is in the room otherwise, with the agent named. Its words are what
  the record keeps of a send: a line as it stands, a picture under its caption, a file, a sound and a voice note
  under the marks the policy keeps them with. It goes on to the room's other providers as every kept message
  does. A reaction, a pin, an edit or a delete puts no message in the room, and a send of which nothing went out
  keeps nothing.
- **On the record, a room's road of its own, the record keeps every act on its messages,** and the console is the
  reader: a reaction stands in the message's reactions under who put it there, one to a reactor, an empty emoji
  taking that reactor's off; a pin stands as the moment it was pinned, taken off by an unpin; an edit stands as the
  new words and the moment they changed; a delete keeps the message in its place in the room's line with its words
  cleared and the moment it went; a sticker is a message of its own, its kind `sticker`, its words the sticker's
  emoji, and its picture where the deployment holds one. Each tells the room's screens with `message.changed`, and
  each goes on to the room's other providers wherever the message stands under a number of the provider's own,
  as a kept message does (`docs/receiver.md`, 「A room's chat providers」). An act carried in a voice the provider
  refuses it in goes again in the voice the provider answers the room by, where that is another voice and the
  provider does not read the room in the owner's account alone. An act that does not go is never passed over
  without a word: each provider that holds no number for the message, that stands under no chat service, or that
  turns the act down in every voice it has for the room is named as not carried, in the service's log and — where
  the act came from the console — in the answer's `notCarried` (`docs/api.md`, 「Messages」). The record keeps such
  an act as it keeps any other, and the room's screens are told of it the same way.
- **A chat service's word of what happened to a message on its platform is kept the same way** (bmo-chat's
  `docs/contract.md`, 「The receiving side, as a provider sees it」): a reaction change stands in the message's
  reactions, each person it lists under their number, or under the provider's key where it names the account
  itself, taking the first emoji listed for them or none, and where the change is the message's whole set, every
  other reactor's taken off; a message deleted on the platform keeps its place and its words, marked with the
  moment it went, so the console can still open it. Each tells the room's screens with `message.changed`. A
  reaction change for a message the room does not hold is answered `not-found`, and a deletion passes over one.
- **Everyday conversation is answered with a sticker** (a greeting, a joke, small talk, a remark that only wants a
  nod) when one of the set fits, sending it and then skipping in the round's form so no words follow; words are for
  questions, errands and reports.

## A working turn's thinking

- **A working turn's thinking is shown in the turn's picture and never sent as a message.** The picture of a
  supervisor's turn working in the owner's private chat carries the last thinking block its run wrote, as
  `thinking` (`docs/receiver.md`, 「The event stream」): the block as it stands, in its own language and
  untranslated, its secret-shaped runs taken out as any message's are, cut at the policy's ceiling with an
  ellipsis marking the cut (`chat-round.toml`, `[thinking]`). A newer block takes its place, unless it holds one
  of the instruction pipeline's answer marks, which keeps it out of the picture (`docs/receiver.md`, 「The event
  stream」), and it goes with the picture when the turn ends: no room's record keeps it.
- **Only a turn in the owner's private chat carries it.** Thinking can quote private or other-room material and a
  group room holds other people, so the picture of a turn in any other room carries none.
- **A message of kind `thinking` is no part of a room's conversation.** Where a room's record holds one, the room
  is shown it and no turn is handed it: the room's recent messages as a turn, a situation note or a keepalive's
  touch reads them leave it out, it is none of the unread messages an agent's book is handed, and it never counts
  as the agent having answered what the room said. Nothing the receiver sends is of that kind.

## Words handed to the room's supervisor

Every message a room receives comes from that room's supervisor, the one that answers it, and every word of it is
the message of a round of that room, written by its message turn and checked by its instruction stages
(`docs/instruction.md`). No send puts words in a room: anything that wants something said there hands the words to
that room's supervisor, whose round there writes them as its message, its stages included.

- **A send is carried only in its supervisor's own round, and only where it holds no words.** `POST /sends`
  carries an act as asked where its asker names an agent, no job asks it, that agent has a round working at that
  moment in the room that set the send off (the asker's `by`, `chat:<room>`), and the act holds no words: a
  picture or a file with no caption, a reaction, a pin, a sticker or a fair draw. Those are carried in the round's
  own turn and every later question of its pipeline, where the send tool's entries and the shell verbs of
  that turn run, into that room or another room the agent answers.
- **Words asked in the round's own room are refused.** A line, a spoken talk, a voice note, or a picture or a file
  with a caption, asked in the agent's own round into the room that round answers, is refused `words-in-answer`
  (`docs/codes.md`, 「SendRefusal」), its sentence saying that the words go into the round's answer, which the instruction
  stages check before it goes out, and that `speak` has that answer itself go out as a voice note; nothing reaches the
  room. A progress line said while work runs is the same line, and is refused
  the same way.
- **Words asked into another room are handed there.** The same acts asked in the agent's own round into another
  room are handed to that room's supervisor as below, so a supervisor that wants words in another room asks for a
  round of that room carrying them, which writes and reviews them there.
- **A voice briefing turn is no round to send from.** The turn that writes a line's summary or full reading
  answers with the script alone, and a send its agent asks into that room meanwhile is refused `briefing-turn`
  (`docs/voiced-notices.md`, 「The summary of a notice turn」).
- **Nor is a quiet turn.** A turn no room's words opened that holds only agent-only rows refuses a send its agent
  asks into that room, `quiet-turn` (`docs/bmo-window.md`, 「Quiet instruction」).
- **Every other send is handed over, and nothing reaches the room on that call.** A command at a shell, a job's
  run, a worker, a runner, a unit's own process, a script or a turn's tool call that failed over to the shell asks
  the same route, and the receiver queues a quiet instruction marked as words handed to the supervisor and
  carrying what was asked as data: who handed it, the command or unit it came through where the asker names one
  (`from`), the room, the act and its arguments (the words, the pictures, the files, the voice note, the spoken
  talk, the reaction, the pin, the sticker or the draw) and the road it named. The rule the marker stands for
  stands in the room's block. The asker is answered with one line naming the agent it was handed to, and the
  instruction's number as `handed`.
- **Who it is handed to:** the asker's own agent where that agent answers the room (a supervisor's round in
  another room, its shell outside its round, a process of its own past its turn), and the room's voice otherwise
  (`docs/voiced-notices.md`, 「The rule」).
- **The supervisor says it as its round's message.** The instruction is an order of the sort `handed`, queued for
  the room the words are for and on the road the asker named; it opens a turn there and never rides. The
  supervisor writes the handed words into its round's answer, in its own words and voice, as its rule for handed
  lines says (the agency's chat manual): it relays them as they stand, rephrases them, folds them, pins them as a
  reply, or judges them not worth saying and skips in the round's form. The answer is the round's message and
  passes every instruction stage its round runs. A spoken talk and a voice note handed are said
  as words in that message. A picture or a file handed goes out through that same entry with no caption, and the
  caption's words are written into the message.
- **An answer wanted back is armed when the line goes out.** A line asked with `reply` from a round of another
  room (the asker's `by`) names that room as the one waiting. Once the round carrying the order sends its message,
  the room it went to is armed to relay its next answer to the waiting room as a quiet instruction (sort `relay`,
  `docs/bmo-window.md`, 「Quiet instruction」); a round that sends nothing arms nothing, and a waiting room that has
  already asked the most rooms one room may ask within the stretch arms no more.
- **A person's own words are not handed:** what a person puts in a room from the console, forwards there or does
  to a message is their own (`docs/receiver.md`, 「Words from the console」), and a line the receiver says as the service
  is the system's own (`docs/voiced-notices.md`, 「System notices」 and 「Lines that stay fixed」).

## Typing

- **The typing state is shown only while an answer is actually on its way to the room.**
- **Nothing reaches a room until the round's checks have let an answer through:** the run's words come back whole,
  not as they are written, and until the code's own checks are done the round may still end in silence, whether
  the run skipped or waited.
- **So every round shows typing from the moment an answer is let through,** one that read new messages and one
  that carries only a quiet instruction alike, through the send, and a round that ends without
  sending anything never shows it at all.
- **Nothing shows it** in a room whose turn the rest's gate holds back, before the provider has answered again
  after an outage, or while that room's compaction is in progress, and a turn of a console talk never moves a
  room's typing state.
- **A chat service's typing state fades after a few seconds,** so it is renewed every four while on, one renewal
  per room however often it is asked for, and it is off whenever a round has ended, answered or failed; a failure
  to send the state never touches the turn.
- **The console's stream tells the same moments** as the answerer's `typing` mark in the room, on when the room is
  first shown typing and off when it stops (`docs/receiver.md`, 「Typing and presence」).

## Read counts

- **Every message keeps how many people other than its sender have read it,** as each chat service of its room
  tells it on `POST /chat/read-changes` (bmo-chat's `docs/contract.md`, 「Read counts」). Each service turns its
  platform's own way into that one count, an unread count taken from the room's people among them, so nothing here
  reads a platform's way.
- **A service's newest count stands over its last,** kept beside the message by the service that told it; a message
  carried to a service is found by the number that service gave its copy, and one the room does not hold is passed
  over.
- **A message's count is every telling service's counted together,** and none where no service told one: a room
  whose services tell no reads leaves its messages with none, never nought. It is no message and no act: it wakes
  nobody, moves no read marker and stands in no turn, and a change of it is told on the stream as the message's
  `message.changed`.
- **The console colours its sent mark by it:** a message of this side that one person or more has read shows its
  mark read.

## Read marker

- **The receiver records, per chat, the id of the last message an agent has finished answering.**
- **The marker advances only when a conversation ends,** so a run killed mid-answer leaves its messages unread.
- **A round that failed leaves its words unread.** A round whose message no send put into the room is such a
  round (`docs/wake.md`, 「The room's queue and the round」). A round that failed for anything but a stop asked
  of it puts the marker back where it stood before the round, and the words it took, with those that came in while it
  worked, wait for the room's next round, whatever opens it — the failure order among them. They are that
  round's new messages, so its turn stands under them as the failed one did: its speakers, its reference, its
  reply and what the owner is owed. Only a failure the agency answered is counted on them, and words counted the
  round policy's `failure_limit` times are left read with the round that failed last, whose failure order still
  stands; a turn refused because the session is in another turn is no failure, since the round waits for that
  turn and sends its own again (`docs/bmo-window.md`, 「Rounds」). They are kept by the running service alone:
  after a restart the backlog finds them unread.
- **Words a replaced session left unanswered are the fresh session's.** Where the agent's one session is replaced
  or handed off, the words it never answered — given back by a failed round, buffered for a round still to come,
  or arrived while the handover held the agent's turn — go to the fresh session's first turn in their room as
  its new messages, right behind the handoff note, and the failures the old session counted on them are cleared
  (`docs/unified-bmo.md`, 「Replacing the session」).
- **It only ever moves forward in the room's line:** a conversation handed older words after newer ones still marks
  the newest it read.
- **The brain's read marks are another record:** one per agent and message, kept for its recollectors
  (`POST /read-marks/keep`), and never moved by a conversation.

## Backlog

- **On start-up the receiver reads the unread lines of every room it listens to:** the lines after the room's
  read mark, leaving out those the record keeps as an agent's line — every answerer of the room's, whichever
  number it stands under and whichever account carried it (`docs/messages.md`, 「The archive」) — and those of a
  muted sender. Which road reaches the room, and what that road's screen shows, is no part of it.
- **An agent is served from the first unread line that wakes it.** For each agent the room designates, the first
  of those lines that wakes it by the one rule a message is judged by (`docs/wake.md`), judged as the scan runs,
  and sent within the policy's while (`chat-round.toml`, `[backlog]`, `within_minutes`, six hours), opens its
  turn. The turn takes that line and every unread line after it, as a live round takes the words that came after
  the call that woke it, so the words a round cut by the restart held are handed again whole. A line older than
  the while wakes nothing, so a restart never answers a call gone cold, and the lines before the first waking one
  open no turn: they are read once a turn's read mark passes them.
- **The same scan runs as a rest lifts** (`docs/receiver.md`, 「What it carries」): no room is read past the words
  the rest held, and each agent is served from the first unread line that wakes it, sent since the rest first held
  a word however long ago that was, or within the policy's while where that reaches further back. A room whose
  agent kept answering on a road the rest did not close holds nothing unread, so it is not served again.
- **Rooms are served one at a time, in room order:** the next room waits until this room's turns have gone out
  and its read mark stands at the last line handed, or until the room holds nothing more to answer for any agent
  served.
- **The scan runs a few seconds after the chat services report ready,** so the messages a chat service held while
  the receiver was down are archived first and answered in the same pass. A message still waiting in its room's
  queue when the receiver stopped is one of them, since it was archived before it queued.
- **A chat already talking when the scan runs is not passed over** (most often the turn that says the agent is
  back, which reads no message as its own to answer): its unread messages are handed into that talk as new
  messages, and one the talk already holds is not taken twice.
- **A line the service itself put in the room is handed as the record holds it, and is nobody speaking.** The
  going-down notice a stop left (`docs/voiced-notices.md`, 「System notices」) stands after the read mark like any
  line, so it reaches the round after the restart as a new message; it gives the agent the room as it stands,
  and does not make that round one somebody spoke in (`docs/voiced-notices.md`, 「The summary of a notice
  turn」).
- **A chat with no marker yet is marked as read up to its newest message instead,** so old history is never
  replayed.
- **Messages already answered are ignored when a chat service hands them over again.**
