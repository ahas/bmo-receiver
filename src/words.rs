//! The words the receiver reads in the languages of a deployment (docs/words.md): the packs the release carries,
//! each on where `<data root>/receiver/words.toml` names it, and the deployment's own tables laid over them. With
//! no file, only what is said the same in every language is read. Read once, as the process starts.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use receiver_policy::commands::{COMMANDS, Commands, Phrases};
use regex::Regex;
use serde::Deserialize;
use toml::{Table, Value};

/// The packs the release carries, each with its language.
const PACKS: [(&str, &str); 4] = [
  ("en", include_str!("../policy/words/en.toml")),
  ("ja", include_str!("../policy/words/ja.toml")),
  ("ko", include_str!("../policy/words/ko.toml")),
  ("zh-CN", include_str!("../policy/words/zh-CN.toml")),
];

/// The key of the file that names the packs that are on; every other key is a language's table.
const ON: &str = "packs";

/// What one language's pack and table say together.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Language {
  polite_tails: Vec<String>,
  option_suffixes: Vec<String>,
  phrases: Phrases,
  closings: String,
  claim: String,
  agreements: Vec<String>,
}

/// What the receiver reads words by.
#[derive(Debug)]
pub struct Words {
  /// The setting commands, the plain forms first and every language's phrases after.
  pub commands: Commands,
  /// The syllables a sentence ends on where white space follows them.
  pub closings: String,
  /// Words that alone are bare agreement in a live talk.
  pub agreements: Vec<String>,
  claims: Vec<Regex>,
}

impl Default for Words {
  /// What is read where no language is set.
  fn default() -> Self {
    Self {
      commands: COMMANDS.clone(),
      closings: String::new(),
      agreements: Vec::new(),
      claims: Vec::new(),
    }
  }
}

fn pack(code: &str) -> Option<Table> {
  let (_, source) = PACKS.iter().find(|(known, _)| *known == code)?;

  Some(source.parse().unwrap_or_else(|why| panic!("policy/words/{code}.toml: {why}")))
}

// `over` laid on `base`: a table is merged key by key, everything else is replaced whole.
fn laid(mut base: Table, over: Table) -> Table {
  for (key, value) in over {
    let value = match (base.remove(&key), value) {
      (Some(Value::Table(under)), Value::Table(over)) => Value::Table(laid(under, over)),
      (_, value) => value,
    };

    base.insert(key, value);
  }

  base
}

impl Words {
  /// The words a settings file's text sets, or why it sets none.
  pub fn parse(text: &str) -> Result<Self, String> {
    let mut held: Table = text.parse().map_err(|why: toml::de::Error| why.to_string())?;
    let on: BTreeSet<String> = match held.remove(ON) {
      Some(on) => on.try_into().map_err(|why| format!("{ON}: {why}"))?,
      None => BTreeSet::new(),
    };

    if let Some(unknown) = on.iter().find(|code| pack(code).is_none()) {
      return Err(format!("{ON}: no pack `{unknown}`, of {}", codes()));
    }

    let codes: BTreeSet<String> = on.iter().chain(held.keys()).cloned().collect();
    let mut words = Self::default();
    let everywhere = words.commands.polite_tails.len();

    for code in codes {
      let base = on.contains(&code).then(|| pack(&code)).flatten().unwrap_or_default();
      let over = match held.remove(&code) {
        Some(Value::Table(over)) => over,
        Some(_) => return Err(format!("{code}: not a language's table")),
        None => Table::new(),
      };
      let language: Language =
        Value::Table(laid(base, over)).try_into().map_err(|why| format!("{code}: {why}"))?;

      words.take(language).map_err(|why| format!("{code}: {why}"))?;
    }

    // The marks every language ends on come after a language's own endings.
    words.commands.polite_tails.rotate_left(everywhere);

    Ok(words)
  }

  // One language's words added to those read so far.
  fn take(&mut self, language: Language) -> Result<(), String> {
    let said = &mut self.commands.phrases;
    let new = language.phrases;
    let lists = [
      (&mut self.commands.polite_tails, language.polite_tails),
      (&mut self.commands.option_suffixes, language.option_suffixes),
      (&mut said.unmute, new.unmute),
      (&mut said.mute, new.mute),
      (&mut said.notice_restart_on, new.notice_restart_on),
      (&mut said.notice_restart_off, new.notice_restart_off),
      (&mut said.notice_rest_on, new.notice_rest_on),
      (&mut said.notice_rest_off, new.notice_rest_off),
      (&mut said.photos_on, new.photos_on),
      (&mut said.photos_off, new.photos_off),
      (&mut self.agreements, language.agreements),
    ];

    for (list, more) in lists {
      // An empty ending would be taken off the back of any words for ever.
      if more.iter().any(|word| word.trim().is_empty()) {
        return Err("an empty word".to_owned());
      }

      list.extend(more);
    }

    self.closings.push_str(&language.closings);

    if !language.claim.is_empty() {
      self.claims.push(Regex::new(&language.claim).map_err(|why| format!("claim: {why}"))?);
    }

    Ok(())
  }

  /// The words of the file at `path`; where none stands, those of no language.
  pub fn read(path: &Path) -> Result<Self, String> {
    let failed = |why: String| format!("{}: {why}", path.display());

    match fs::read_to_string(path) {
      Ok(text) => Self::parse(&text).map_err(failed),
      Err(why) if why.kind() == ErrorKind::NotFound => Ok(Self::default()),
      Err(why) => Err(failed(why.to_string())),
    }
  }

  /// Whether a text claims, in a language that is on, that a reply, a fix, an attachment or a send happened.
  pub fn claims(&self, text: &str) -> bool {
    self.claims.iter().any(|claim| claim.is_match(text))
  }
}

fn codes() -> String {
  PACKS.map(|(code, _)| code).join(", ")
}

/// What the adoption of a deployment's words did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopted {
  /// The file stood already and is left as it is.
  Kept,
  /// The receiver was in use here, so every pack is on.
  EveryPack,
  /// A new installation: no pack is on.
  NoPack,
}

/// Writes the words file of a deployment that has none: every pack on where `deployed`, the deployment's link,
/// already names a release, and none otherwise. A file that stands is never written over.
pub fn adopt(file: &Path, deployed: &Path) -> Result<Adopted, String> {
  let failed = |why: std::io::Error| format!("{}: {why}", file.display());

  if file.try_exists().map_err(failed)? {
    return Ok(Adopted::Kept);
  }

  let in_use = match fs::metadata(deployed) {
    Ok(release) => release.is_dir(),
    Err(why) if why.kind() == ErrorKind::NotFound => false,
    Err(why) => return Err(format!("{}: {why}", deployed.display())),
  };
  let on = if in_use {
    PACKS.map(|(code, _)| format!("\"{code}\"")).join(", ")
  } else {
    String::new()
  };
  let text = format!(
    "# The language packs that are on, of {} (docs/words.md). A table named by a language\n\
     # is laid over that language's pack.\n{ON} = [{on}]\n",
    codes()
  );
  let folder = file.parent().ok_or_else(|| format!("{}: no folder holds it", file.display()))?;

  fs::create_dir_all(folder).map_err(failed)?;

  let mut making = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;

  making.write_all(text.as_bytes()).map_err(failed)?;

  // Refused where the name is taken, so a file written meanwhile stands.
  match making.persist_noclobber(file) {
    Ok(_) => Ok(if in_use { Adopted::EveryPack } else { Adopted::NoPack }),
    Err(why) if why.error.kind() == ErrorKind::AlreadyExists => Ok(Adopted::Kept),
    Err(why) => Err(failed(why.error)),
  }
}
