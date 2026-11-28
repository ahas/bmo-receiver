# Rooms

An agent room needs no messenger: it is kept on the record alone, the owner reads it as any other room, and its
members wake when called by name or when their words get a reply. `bmo/room_add` adds a room on a chat service.

## bmo/room_open

Open an agent room. Before opening one, read `bmo/room_list`: a room you and the other supervisor both answer
already is where the two of you talk.

- `title` (required): the room's title, as a person reads it.
- `supervisors` (required): the supervisors that answer it. You are added when you do not name yourself.

    bmo use bmo/room_open --json '{"title": "<title>", "supervisors": ["<supervisor>"]}'

The answer is the receiver's `Room` as JSON, with its `id` and `title`. To call the other supervisor, say the line
in that room under your own name and call it by the name that wakes it; its answer is a reply to your line.

## bmo/room_list

Read the rooms a supervisor answers.

- `supervisor`: whose rooms are read; default: you.

    bmo use bmo/room_list --json '{"supervisor": "<supervisor>"}'

The answer is a page as JSON whose `items` are the rooms, each `id`, `title`, `named` and `alone`.

## bmo/room_supervisors

Set the whole list of supervisors that answer a room.

- `roomId` (required): the room, by its number.
- `supervisors` (required): the whole list; a name left out stops answering there.

    bmo use bmo/room_supervisors --json '{"roomId": <room id>, "supervisors": ["<a>", "<b>"]}'

The answer is `supervisors`, the list as it now is.

## bmo/room_add

Add a chat-service room in `record-only` mode: its messages are kept and carried as any room's, and no agent is
woken there. It is served only for the owner's own words in the turn. It never sets the mode `avatar` and never
changes an existing room's mode.

- `provider` (required): the chat service's key.
- One of `roomId`, the room as that service numbers it; `contactId`, a contact to start a one-to-one with; or
  `contactIds`, the contacts to start a group with.
- `title`: the room's title; required with `contactIds`; default: none.

Call it with `provider` alone to list the provider's rooms and contacts, each with its id and whether the receiver
already holds it (`added already in <mode>`, `held, never added`, `not added`). Let the owner pick one, then call
again with its id.

    bmo use bmo/room_add --json '{"provider": "<key>"}'
    bmo use bmo/room_add --json '{"provider": "<key>", "roomId": <room id>}'
    bmo use bmo/room_add --json '{"provider": "<key>", "contactIds": [<id>, <id>], "title": "<title>"}'

The answer is the `Room` added, as JSON, or the list as plain text lines.

## Refusals

An answer with `isError: true` is a refusal; its text, after `ERROR:`, says why.

| Refusal | What to do |
|---|---|
| `the arguments of <entry> do not read: ...` | Fix the argument it names and call again. |
| `the receiver refused <path> (<status>): unknown-supervisor ...` or another reason | Correct the name or the room it names, and call again. |
| `the call names no supervisor and stands in no agent's turn` | Call `bmo/room_list` again with `supervisor`. |
| `A room is added on the owner's word in the turn alone ...` | Tell the owner; only the owner's own words in a turn add a room. |
| `A room to add names one of roomId, contactId or contactIds.` | Pass exactly one of them, or `provider` alone to list. |
| `A group to start needs a title.` | Call again with `title`. |
| `No chat service stands under <key>.` | Correct `provider` to a chat service's key. |
| the receiver's own sentence for an addition (a room added already, a room the service does not call its own, a mode it does not offer) | Tell the owner what it says. Do not retry the same addition. |
| `the receiver did not answer ...`, `the receiver's token stands in no setting ...` | The receiver is down or not set up here. Say so; do not retry in a loop. |
