# bmo/talk_report

In a live talk's own session, answer the person that you take on as your own what was asked of you there, then
call this so that your working session does it. The working session is told what was said and answered without
you; this is for what it must act on.

## Arguments

- `kind` (required): `ask` for work asked, `correction` for something set right, `cancel` for work called off.
- `content` (required): what it is to do, set right or call off, in words that stand on their own.
- `chat`: the talk's room, by chat id; default: the room this round answers.

## How

1. Answer the person, then call it: `bmo use bmo/talk_report --json '{"kind": "ask", "content": "<the work>"}'`.
2. Say that you will do it, set it right or stop it, never that it was handed over or passed on. Say nothing
   begun, done or stopped until a later line shows it.

## Refusals

An answer with `isError: true` is a refusal; its text says why, and nothing was handed over.

| Refusal | What to do |
|---|---|
| `Only a live talk's own session hands words over` | You are not the talk's session. Do the work yourself. |
| `The exchange with the working session is off, so nothing is passed to it` | Say that you cannot take it on by voice, and ask them to write it in this room. |
