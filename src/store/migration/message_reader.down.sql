-- Every line back to standing under no person's account.

DROP INDEX messages_reader;
ALTER TABLE messages DROP COLUMN reader_account;
