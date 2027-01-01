//! The routes that send into rooms and wake agents: sends, instructions, talks, handoffs, handovers, kept
//! lines, the voice briefing and notices.

use super::*;

pub(super) fn add(document: &mut Document) {
  add!(
    document,
    "GET",
    "/rooms/{roomId}/notices",
    "notices",
    "Notices",
    "The notices a room was voiced, by kind and span.",
    vec![
      path_parameter("roomId"),
      parameter("before", "integer", false),
      parameter("after", "integer", false),
      parameter("limit", "integer", false),
      parameter("kind", "string", false),
      parameter("from", "integer", false),
      parameter("to", "integer", false)
    ],
    None,
    vec![(200, json_answer::<Page<Notice>>(&mut document.generator))],
    vec!["unauthorized", "failed"]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/notices",
    "notice",
    "Notices",
    "A notice queued for the room's voice.",
    vec![path_parameter("roomId"), parameter("account", "integer", false)],
    Some(document.generator.subschema_for::<Value>()),
    vec![(201, json_answer::<Created>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "private-room", "upstream-failed", "failed"]
  );
  add!(
    document,
    "GET",
    "/rooms/{roomId}/send-verbs",
    "sendVerbs",
    "Sends",
    "The verbs of the road a send naming `via` goes out on in the room; one provider's own are its `can` on `GET /providers`.",
    vec![path_parameter("roomId"), parameter("via", "string", false)],
    None,
    vec![(200, json_answer::<SendVerbs>(&mut document.generator))],
    vec!["unauthorized", "conflict", "failed"]
  );
  add!(
    document,
    "POST",
    "/instructions",
    "queueInstruction",
    "Instructions",
    "An instruction queued for an agent's session in a room.",
    vec![],
    Some(document.generator.subschema_for::<InstructionRequest>()),
    vec![(201, json_answer::<Created>(&mut document.generator))],
    vec![
      "unauthorized",
      "bad-request",
      "private-room-missing",
      "supervisor-missing",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "GET",
    "/instructions/{instructionId}",
    "instruction",
    "Instructions",
    "How far the instruction named has gone.",
    vec![path_parameter("instructionId")],
    None,
    vec![(200, json_answer::<Instruction>(&mut document.generator))],
    vec!["unauthorized", "not-found", "failed"]
  );
  add!(
    document,
    "DELETE",
    "/instructions/{instructionId}",
    "withdrawInstruction",
    "Instructions",
    "The instruction not yet taken withdrawn.",
    vec![path_parameter("instructionId")],
    None,
    vec![(204, empty_answer())],
    vec!["unauthorized", "failed"]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/words",
    "accountWords",
    "Sends",
    "Words an account said in a room in the console, kept under the owner's sender for the owner's account and under the account's record identity for any other.",
    vec![path_parameter("roomId"), parameter("account", "integer", false)],
    Some(document.generator.subschema_for::<AccountWords>()),
    vec![(201, json_answer::<Created>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "conflict",
      "room-archived",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/word-files",
    "accountWordFiles",
    "Sends",
    "Files an account sent into a room in the console, as a form: the owner's files form with account and name in place of chatId.",
    vec![path_parameter("roomId"), parameter("account", "integer", false)],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "room-archived",
      "private-room",
      "too-large",
      "upstream-failed",
      "failed"
    ]
  );
  live_talks(document);
  add!(
    document,
    "GET",
    "/rooms/{roomId}/group-talks",
    "groupTalk",
    "Sends",
    "The room's open talk of several as groupTalk, or null and whether the account could open one as opens.",
    vec![path_parameter("roomId"), parameter("account", "integer", true)],
    None,
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "not-room-person", "upstream-failed", "failed"]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/group-talks",
    "startGroupTalk",
    "Sends",
    "A talk of several opened in the room, its body account and name, answered with the talk name the opener's parts are posted under, its seat and the talk.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "private-room",
      "upstream-failed",
      "failed",
      "not-room-person",
      "talk-standing",
      "talk-alone",
      "group-talk-open",
      "no-route",
      "room-archived"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/group-talks/{talkId}/seats",
    "joinGroupTalk",
    "Sends",
    "The account seated in the open talk, its body account and name, answered as the opening is.",
    vec![path_parameter("roomId"), path_parameter("talkId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "private-room",
      "upstream-failed",
      "failed",
      "not-room-person",
      "no-talk"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/group-talks/{talkId}/seats/{seatId}",
    "changeGroupSeat",
    "Sends",
    "A seat of the account's own muted, deafened, taken out or put back, its body account, muted, deafened and removed; with none of the last three, its web still there.",
    vec![path_parameter("roomId"), path_parameter("talkId"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "private-room",
      "upstream-failed",
      "failed",
      "not-room-person",
      "not-own-seat",
      "no-talk",
      "no-seat"
    ]
  );
  add!(
    document,
    "DELETE",
    "/rooms/{roomId}/group-talks/{talkId}/seats/{seatId}",
    "leaveGroupSeat",
    "Sends",
    "The account's own seat left, its body account, lost and chosen.",
    vec![path_parameter("roomId"), path_parameter("talkId"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "private-room",
      "upstream-failed",
      "failed",
      "not-own-seat",
      "no-talk",
      "no-seat"
    ]
  );
  add!(
    document,
    "GET",
    "/rooms/{roomId}/group-talks/{talkId}/seats/{seatId}/sound",
    "groupSeatSound",
    "Sends",
    "The websocket of a person's seat, by its own account named in the query: its microphone's frames sent, the other seats' heard (docs/api.md, 「The talk of several」).",
    vec![path_parameter("roomId"), path_parameter("talkId"), path_parameter("seatId")],
    None,
    vec![(101, empty_answer())],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "private-room",
      "upstream-failed",
      "failed",
      "not-room-person",
      "not-own-seat",
      "no-talk",
      "no-seat"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/group-talks/{talkId}/invites",
    "inviteToGroupTalk",
    "Sends",
    "The room's people asked into the talk by an account seated in it, its body account and address, answered with the invitation's messageId and, in a room with an outside messenger, the link posted there.",
    vec![path_parameter("roomId"), path_parameter("talkId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "private-room",
      "not-room-person",
      "not-seated",
      "no-talk",
      "address-required",
      "no-route",
      "room-archived"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/live-invites/{messageId}/seats",
    "acceptGroupInvite",
    "Sends",
    "The account seated by an invitation, its body account and name, answered as a talk's opening is.",
    vec![path_parameter("roomId"), path_parameter("messageId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "private-room",
      "not-room-person",
      "no-talk",
      "talk-standing",
      "talk-alone"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/group-talks/{talkId}/links",
    "makeTalkLink",
    "Sends",
    "A link guests join the talk by, its body account, answered with linkId and the token, told this once.",
    vec![path_parameter("roomId"), path_parameter("talkId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "private-room",
      "not-room-person",
      "not-seated",
      "no-talk"
    ]
  );
  add!(
    document,
    "DELETE",
    "/rooms/{roomId}/group-talks/{talkId}/links/{linkId}",
    "closeTalkLink",
    "Sends",
    "A link closed by the account that made it, its body account, its guests taken off their seats.",
    vec![path_parameter("roomId"), path_parameter("talkId"), path_parameter("linkId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "private-room",
      "no-link"
    ]
  );
  talk_links(document);
  add!(
    document,
    "POST",
    "/live-joins",
    "joinOtherServersTalk",
    "Sends",
    "A person of this server joined into another server's talk, its body account, code and name, answered as a talk's opening is with roomId.",
    vec![],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-move",
      "no-talk",
      "not-room-person",
      "talk-alone",
      "talk-standing"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/live-parts",
    "livePart",
    "Sends",
    "One part of a live talk, as a form of talk, part (the hearing stream's part event as JSON), passing, cut and the part's sound, kept and handed to the room's agents and answered with messageId, speaker and unknown.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "no-talk",
      "room-archived",
      "private-room",
      "unkept",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/live-sounds",
    "liveSound",
    "Sends",
    "One sound of a live talk that is no speech, as a form of talk, sound (the hearing stream's sound event as JSON) and the sound itself, kept in the room and answered with messageId.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "no-talk",
      "room-archived",
      "private-room",
      "unkept",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/live-sounds/{messageId}/spoken",
    "restoreLiveSound",
    "Sends",
    "A device's speech of a live talk said again as its account's words, its body account and service: the recording heard, kept as a part with the room woken and the sound taken out, answered with messageId, talk and voice.",
    vec![path_parameter("roomId"), path_parameter("messageId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "room-archived",
      "private-room",
      "not-own-sound",
      "no-sound",
      "no-recording",
      "no-words",
      "unkept",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/live-parts/{messageId}/claim",
    "claimLiveVoice",
    "Sends",
    "The voice that spoke a live talk's part saved as its speaker's, asked by the part's supervisor in its own round, its body asker and name.",
    vec![path_parameter("roomId"), path_parameter("messageId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "bad-request",
      "not-own-round",
      "not-their-part",
      "no-part",
      "unjudged",
      "not-saved",
      "failed"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/live-lines/{messageId}/voice-faults",
    "liveVoiceFault",
    "Sends",
    "A line of a live talk's agent whose sound broke, ran dry or was made up as it was played, its body talk, code (broken, dry or concealed) and gap (optional: atMs, gapMs, bytes, waitMs), kept once for each code, a gap once for each atMs, and answered with messageId.",
    vec![path_parameter("roomId"), path_parameter("messageId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-talk",
      "no-line",
      "private-room",
      "failed"
    ]
  );
  add!(
    document,
    "POST",
    "/sends",
    "send",
    "Sends",
    "A send carried as its asker in its own round, or handed to the room's supervisor, answered with its lines or its refusal.",
    vec![],
    Some(document.generator.subschema_for::<SendRequest>()),
    vec![(200, json_answer::<SendAnswer>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "failed"]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/messages/{messageId}/forwards",
    "forward",
    "Sends",
    "A message forwarded into another room, kept there as the forwarding account's, the owner's where the body names none, and marked as forwarded.",
    vec![
      path_parameter("roomId"),
      path_parameter("messageId"),
      parameter("account", "integer", false)
    ],
    Some(document.generator.subschema_for::<Forward>()),
    vec![(201, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "not-found",
      "conflict",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "POST",
    "/talks",
    "talk",
    "Talks",
    "A talk about a topic it names, answered in the room the topic names, else by the default answerer for the owner.",
    vec![],
    Some(document.generator.subschema_for::<Talk>()),
    vec![(200, json_answer::<TalkAnswer>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "conflict", "not-ready", "failed"]
  );
  add!(
    document,
    "POST",
    "/handoffs/{sessionId}",
    "handOff",
    "Handoffs",
    "A standing session, named as the agency names it, asked for its handoff file ahead of a fresh session, kept for that session's first round.",
    vec![name_parameter("sessionId")],
    Some(document.generator.subschema_for::<HandoffAsked>()),
    vec![(200, json_answer::<HandoffWritten>(&mut document.generator)), (204, empty_answer())],
    vec!["unauthorized", "bad-request", "upstream-failed", "stopping"]
  );
  add!(
    document,
    "POST",
    "/handovers/{agentName}",
    "handOver",
    "Handovers",
    "An agent's one session asked to hand over at its next round: it writes its handoff note and a fresh session opens on it.",
    vec![name_parameter("agentName")],
    Some(document.generator.subschema_for::<HandoverAsked>()),
    vec![(202, json_answer::<HandoverPending>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "not-found", "conflict", "upstream-failed"]
  );
  add!(
    document,
    "POST",
    "/lines/{agentName}",
    "keepLine",
    "Kept lines",
    "A fixed line another unit composes kept in the agent's owner's private room, in its record alone and sent to no chat service.",
    vec![name_parameter("agentName")],
    Some(document.generator.subschema_for::<KeptLineAsked>()),
    vec![(201, json_answer::<KeptLine>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "conflict", "private-room-missing", "upstream-failed"]
  );
  add!(
    document,
    "GET",
    "/voice-briefing",
    "voiceBriefing",
    "Voice briefing",
    "The voice briefing's two switches as they stand, and when the whole one was last switched off.",
    vec![],
    None,
    vec![(200, json_answer::<VoiceBriefing>(&mut document.generator))],
    vec!["unauthorized", "upstream-failed"]
  );
  add!(
    document,
    "PUT",
    "/voice-briefing",
    "switchVoiceBriefing",
    "Voice briefing",
    "One of the voice briefing's switches moved; moving the whole briefing is told to the owner, and setting it off stops every briefing the voice engine holds.",
    vec![],
    Some(document.generator.subschema_for::<VoiceBriefingSwitch>()),
    vec![(200, json_answer::<VoiceBriefing>(&mut document.generator))],
    vec!["unauthorized", "one-switch", "upstream-failed"]
  );
  add!(
    document,
    "GET",
    "/accounts/{account}/voice-briefing",
    "accountVoiceBriefing",
    "Voice briefing",
    "How the account's voice briefings read a message, summary where it has chosen nothing.",
    vec![path_parameter("account")],
    None,
    vec![(200, json_answer::<AccountVoiceBriefing>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "failed"]
  );
  add!(
    document,
    "PUT",
    "/accounts/{account}/voice-briefing",
    "chooseAccountVoiceBriefing",
    "Voice briefing",
    "The account's choice of how its voice briefings read a message, kept and answered.",
    vec![path_parameter("account")],
    Some(document.generator.subschema_for::<AccountVoiceBriefing>()),
    vec![(200, json_answer::<AccountVoiceBriefing>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "failed"]
  );
  add!(
    document,
    "GET",
    "/notice-switches",
    "noticeSwitches",
    "Notices",
    "The two notice switches of the account named as Owner-Key, the restart's and the rest's, kept on its private chat, as they stand.",
    vec![],
    None,
    vec![(200, json_answer::<NoticeSwitches>(&mut document.generator))],
    vec!["unauthorized", "private-room-missing"]
  );
  add!(
    document,
    "PUT",
    "/notice-switches/{kind}",
    "switchNotice",
    "Notices",
    "One of the notice switches of the account named as Owner-Key moved, answered with both as they now stand.",
    vec![name_parameter("kind")],
    Some(document.generator.subschema_for::<NoticeSwitch>()),
    vec![(200, json_answer::<NoticeSwitches>(&mut document.generator))],
    vec!["unauthorized", "bad-request", "not-found", "private-room-missing", "failed"]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/messages/{messageId}/reading",
    "readLine",
    "Voice briefing",
    "A line's full reading, made from the line's own words in the voice engine where none stands, answered as it stands there otherwise.",
    vec![
      path_parameter("roomId"),
      path_parameter("messageId"),
      parameter("account", "integer", false)
    ],
    None,
    vec![(200, json_answer::<LineReading>(&mut document.generator))],
    vec![
      "unauthorized",
      "bad-request",
      "not-found",
      "voiceless",
      "untranslated",
      "undecided",
      "unreachable",
      "private-room",
      "upstream-failed"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/messages/{messageId}/spoken-words",
    "wordLine",
    "Voice briefing",
    "The words a line is said in: those the voice engine kept of its speech, else the line's words worded for the ear.",
    vec![
      path_parameter("roomId"),
      path_parameter("messageId"),
      parameter("account", "integer", false)
    ],
    None,
    vec![(200, json_answer::<LineWords>(&mut document.generator))],
    vec![
      "unauthorized",
      "bad-request",
      "not-found",
      "voiceless",
      "undecided",
      "unreachable",
      "private-room",
      "upstream-failed"
    ]
  );
}

// What a talk link opens to whoever holds it.
fn talk_links(document: &mut Document) {
  add!(
    document,
    "GET",
    "/talk-links/{token}",
    "talkLink",
    "Sends",
    "The account a link's guests are heard at the cost of and the talk it lets into, while the link lets one in.",
    vec![name_parameter("token")],
    None,
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-talk"
    ]
  );
  add!(
    document,
    "POST",
    "/talk-links/{token}/seats",
    "sitByTalkLink",
    "Sends",
    "A guest seated, its body name and a seat secret already held in the talk-seat header, answered with the talk, the seat and its secret.",
    vec![name_parameter("token")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-talk",
      "talk-full",
      "bad-name"
    ]
  );
  add!(
    document,
    "PUT",
    "/talk-links/{token}/seats/{seatId}",
    "changeGuestSeat",
    "Sends",
    "The guest's own seat muted or deafened, by the secret in the talk-seat header; with neither muted nor deafened, its web still there.",
    vec![name_parameter("token"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-seat",
      "not-own-seat",
      "no-talk"
    ]
  );
  add!(
    document,
    "DELETE",
    "/talk-links/{token}/seats/{seatId}",
    "leaveGuestSeat",
    "Sends",
    "The guest's own seat left, its body lost, by the secret in the talk-seat header.",
    vec![name_parameter("token"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-talk",
      "no-seat",
      "not-own-seat"
    ]
  );
  guest_sound(document);
  add!(
    document,
    "POST",
    "/talk-links/{token}/moves",
    "moveByTalkLink",
    "Sends",
    "A code the link's holder joins the talk from their own server with.",
    vec![name_parameter("token")],
    None,
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-talk",
      "no-move"
    ]
  );
}

// The sound and the hearing of a guest's seat.
fn guest_sound(document: &mut Document) {
  add!(
    document,
    "GET",
    "/talk-links/{token}/seats/{seatId}/sound",
    "guestSeatSound",
    "Sends",
    "The websocket of a guest's seat, by the secret in the talk-seat header, as a person's own.",
    vec![name_parameter("token"), path_parameter("seatId")],
    None,
    vec![(101, empty_answer())],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-talk",
      "no-seat",
      "not-own-seat"
    ]
  );
  add!(
    document,
    "POST",
    "/talk-links/{token}/seats/{seatId}/parts",
    "guestLivePart",
    "Sends",
    "A part of the guest's speech, as a form of part and the part's sound, answered with messageId.",
    vec![name_parameter("token"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-seat",
      "not-own-seat",
      "no-talk",
      "unkept"
    ]
  );
  add!(
    document,
    "PUT",
    "/talk-links/{token}/seats/{seatId}/hearing",
    "guestLiveHearing",
    "Sends",
    "Whether words of the guest's are being heard, its body on and agoMs, so no supervisor speaks over them.",
    vec![name_parameter("token"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-seat",
      "not-own-seat",
      "no-talk"
    ]
  );
  add!(
    document,
    "POST",
    "/talk-links/{token}/seats/{seatId}/rests",
    "guestLiveRest",
    "Sends",
    "Nobody has spoken since a part of the guest's told with more to come.",
    vec![name_parameter("token"), path_parameter("seatId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "upstream-failed",
      "failed",
      "no-link",
      "no-seat",
      "not-own-seat",
      "no-talk"
    ]
  );
}

fn live_talks(document: &mut Document) {
  add!(
    document,
    "POST",
    "/rooms/{roomId}/live-talks",
    "openLiveTalk",
    "Sends",
    "A live voice talk held open in a supervisor's own room or the speaker's private room, its body account, name and since, answered with the talk's name, the voices the account knows, the names its hearing is to be told of and betweenLinesMs, the pause its listener leaves between two of the agent's lines that would otherwise touch, and stun, the servers a browser asks its address of, where the talk's voice can go over UDP.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-route",
      "not-own-room",
      "room-archived",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/live-talks",
    "renewLiveTalk",
    "Sends",
    "The account's live talk switched on at since said to be sending sound still, its body account and since.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-talk",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "PUT",
    "/rooms/{roomId}/live-talks/udp",
    "connectLiveTalk",
    "Sends",
    "The offer of a connection over UDP the agent's voice goes to the account's live talk over, its body account, since and sdp, answered udp answer with its sdp, or udp none where none stands.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-talk",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "POST",
    "/rooms/{roomId}/live-talks/line",
    "sayLiveTalkLine",
    "Sends",
    "A line of the room sent over the talk's connection from its from-th second while the answer stays open, its body account, since, briefingId and from, told as it goes by one JSON object a line: began and ended, the RTP times of its first sample and of the one past its last, or lost.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, Some(json!({ "application/x-ndjson": { "schema": { "type": "string" } } })))],
    vec![
      "unauthorized",
      "forbidden",
      "bad-request",
      "no-talk",
      "no-line",
      "private-room",
      "upstream-failed",
      "failed"
    ]
  );
  add!(
    document,
    "GET",
    "/live-talks",
    "liveTalks",
    "Sends",
    "How many rooms a live talk stands in, as rooms.",
    vec![],
    None,
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec!["unauthorized", "failed"]
  );
  add!(
    document,
    "DELETE",
    "/rooms/{roomId}/live-talks",
    "closeLiveTalk",
    "Sends",
    "The account's live talk switched on at since let go, its body account and since.",
    vec![path_parameter("roomId")],
    Some(document.generator.subschema_for::<Value>()),
    vec![(200, json_answer::<Value>(&mut document.generator))],
    vec!["unauthorized", "forbidden", "bad-request", "private-room", "upstream-failed", "failed"]
  );
}
