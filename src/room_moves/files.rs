//! A moved room's files (docs/receiver.md, 「A room given another number」): each linked into the new room's folder of
//! its store before the rows name it there, and the old folder put away beside the store's rooms once they do, for an
//! undoing to bring back.

use std::io;
use std::path::{Path, PathBuf};

use crate::data_root::{DataRoot, room_path};

/// The folder of a store a moved room's old folder is put away in.
const AWAY: &str = ".moved";

/// One file of the old room, where it stood and where it stands as the new room's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
  pub was: PathBuf,
  pub is: PathBuf,
}

fn stores(root: &DataRoot) -> [PathBuf; 3] {
  [root.collected(), root.images(), root.outboxes()]
}

fn pictures(root: &DataRoot) -> PathBuf {
  root.avatars().join("room")
}

fn picture(folder: &Path, room: i64) -> PathBuf {
  folder.join(format!("{room}.jpg"))
}

/// Every file of the old room linked as the new room's. A name the new room uses for another file is given a name
/// beside it, and a file linked by an earlier try stands as it is, so the linking is done again at will.
pub fn link(root: &DataRoot, from: i64, to: i64) -> io::Result<Vec<Linked>> {
  let mut linked = vec![];

  for store in stores(root) {
    let old = room_path(&store, from);

    if old.is_dir() {
      link_folder(&old, &room_path(&store, to), from, &mut linked)?;
    }
  }

  let folder = pictures(root);
  let (was, is) = (picture(&folder, from), picture(&folder, to));

  if was.is_file() {
    linked.push(one(was, is, from)?);
  }

  Ok(linked)
}

fn link_folder(old: &Path, new: &Path, from: i64, linked: &mut Vec<Linked>) -> io::Result<()> {
  std::fs::create_dir_all(new)?;

  for entry in std::fs::read_dir(old)? {
    let entry = entry?;
    let (was, kind) = (entry.path(), entry.file_type()?);
    let is = new.join(entry.file_name());

    if kind.is_dir() {
      link_folder(&was, &is, from, linked)?;
      continue;
    }

    linked.push(one(was, is, from)?);
  }

  Ok(())
}

// One file linked under the name it has, or under that name after the old number where another file has it.
fn one(was: PathBuf, mut is: PathBuf, from: i64) -> io::Result<Linked> {
  if is.exists() && !same(&was, &is)? {
    let name = is.file_name().unwrap_or_default().to_string_lossy().into_owned();

    is.set_file_name(format!("{from}-{name}"));
  }

  if !is.exists() {
    beside(&was, &is)?;
  }

  Ok(Linked { was, is })
}

// One file under two names; a disk that links none is given a copy.
fn beside(was: &Path, is: &Path) -> io::Result<()> {
  std::fs::hard_link(was, is).or_else(|_| std::fs::copy(was, is).map(drop))
}

fn same(one: &Path, other: &Path) -> io::Result<bool> {
  let alike = std::fs::metadata(one)?.len() == std::fs::metadata(other)?.len();

  Ok(alike && std::fs::read(one)? == std::fs::read(other)?)
}

// Where each of the old room's folders and its picture stand, and where they are put away.
fn places(root: &DataRoot, from: i64) -> Vec<(PathBuf, PathBuf)> {
  let folders = stores(root)
    .into_iter()
    .map(|store| (room_path(&store, from), room_path(&store.join(AWAY), from)));
  let held = pictures(root);

  folders.chain([(picture(&held, from), picture(&held.join(AWAY), from))]).collect()
}

/// The old room's folders put away, out of the rooms' own places.
pub fn put_away(root: &DataRoot, from: i64) -> io::Result<()> {
  moved(places(root, from))
}

/// The old room's folders where they stood before the move.
pub fn put_back(root: &DataRoot, from: i64) -> io::Result<()> {
  moved(places(root, from).into_iter().map(|(place, away)| (away, place)).collect())
}

fn moved(places: Vec<(PathBuf, PathBuf)>) -> io::Result<()> {
  for (from, to) in places {
    if !from.exists() || to.exists() {
      continue;
    }

    if let Some(folder) = to.parent() {
      std::fs::create_dir_all(folder)?;
    }

    std::fs::rename(from, to)?;
  }

  Ok(())
}
