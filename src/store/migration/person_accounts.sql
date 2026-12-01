-- Each person's own choice whether the rooms a chat service reads through their messenger account, standing on no
-- list, are kept (`docs/receiver.md`, 「Keeping a room never added」). A person with no row follows the service's
-- choice in `service_keeping`.

CREATE TABLE account_keeping (
  account bigint NOT NULL,
  service text NOT NULL,
  keep boolean NOT NULL,
  PRIMARY KEY (account, service)
);

-- The person's account a room was added through, whose messenger account reads its people's words (`docs/receiver.md`,
-- 「Adding a room」). Null for a room added before the account was recorded, which stands as the platform
-- administrator's, the one account rooms were added through until then.

ALTER TABLE added_rooms ADD COLUMN added_through bigint;
