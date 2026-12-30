# A deployment's words

The receiver behaves one way for every language. What belongs to one language is data: language packs the release
carries (`policy/words/<language>.toml`: `ko`, `en`, `ja`, `zh-CN`) and a deployment's own words laid over them.

## Setting them

`<data root>/receiver/words.toml` names the packs that are on, as `packs = ["ko", "en"]`, and holds a table for a
language of the deployment's own words: a table is laid over that language's pack, or stands alone where its pack
is off, a list it names replacing the pack's. A pack's file shows the tables and lists a language can hold.

- With no file or no pack, only what `commands.toml` holds is read.
- The file is read as the service starts; one that does not read as meant stops the start.
- It stands in the data root, so an update leaves it as it is. A deployment's `adopt-words` step writes it only
  where there is none (`docs/boundary-api.md`, 「Configuration」).

## What needs no setting

- **The language a line is said in** (`docs/voiced-notices.md`, 「The line's language」) follows the agent's
  settings, what its live talk heard and the rooms' language.
- **A fixed line in a language the policy holds no sentence for** is translated from the English one
  (`docs/voiced-notices.md`, 「Lines that stay fixed」).
