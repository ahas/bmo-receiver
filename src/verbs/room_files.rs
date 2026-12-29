//! What a room keeps stays in that room (docs/room-files.md). Each store keeps a folder per room, named by the
//! room's chat id: a file in one room's folder goes into another room on the owner's own word, or as a result of
//! work that other room asked for, and a job sends nothing any room's folder holds, since a job's send is a check
//! and a check is made of material the job made itself.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::chat::work_results::NoResult;
use crate::data_root::DataRoot;

/// The stores that keep files by room under a data root: the message-file store, the picture store and the
/// outboxes, the first two where the environment names them elsewhere.
pub fn room_stores(data_root: &DataRoot) -> Vec<PathBuf> {
  vec![data_root.collected(), data_root.images(), data_root.outboxes()]
}

/// Whose word a send of a room's file goes on.
#[derive(Clone, Debug)]
pub enum Asking {
  /// A job's send, which carries no room's file at all.
  Job,
  /// A round's own send, which carries a room's file into that room alone.
  Round,
  /// A send the owner asked for in the round, which carries a room's file into any room.
  Owner,
  /// A round's send naming an item of work, which also carries what the item's jobs left, `left` being their
  /// SHA-256s as the records show them for the room the send goes into.
  Work {
    item: i64,
    left: Result<BTreeSet<String>, NoResult>,
  },
}

/// Why a file named by its path may not be sent into a room, or none where it may. Links are followed first,
/// so a link into a room's folder is that room's file wherever the link stands.
pub async fn room_file_refusal(
  path: &str,
  chat_id: i64,
  stores: &[PathBuf],
  asking: &Asking,
) -> Option<String> {
  let file = real_or_resolved(Path::new(path));

  for store in stores {
    let Ok(inside) = file.strip_prefix(real_or_resolved(store)) else { continue };
    let mut parts = inside.components();
    let Some(Component::Normal(room)) = parts.next() else { continue };
    let room = room.to_string_lossy();
    let in_room = parts.next().is_some();

    if matches!(asking, Asking::Job) {
      let kept = if in_room {
        format!("room {room} keeps")
      } else {
        "a store of room files holds".to_owned()
      };

      return Some(format!(
        "{path} is a file {kept}, and a job sends none: a check is made of material the job makes itself — a short line it synthesises, a picture it draws, a file it writes for the check (docs/room-files.md)."
      ));
    }

    if !in_room || room == chat_id.to_string() {
      continue;
    }

    let owners_word = "call again with ownerMessage, the number of that message of their own which this round \
                       holds; where they may not know it is another room's, ask them once first";
    let way = match asking {
      Asking::Job | Asking::Owner => continue,
      Asking::Round => format!(
        "Where it is a result of work asked for in chat {chat_id}, call again with item, the number of that \
         work's item. Where the owner asked for it or allowed it, {owners_word}."
      ),
      Asking::Work { item, left } => {
        let why = match left {
          Ok(left) if digest(&file).await.is_some_and(|held| left.contains(&held)) => continue,
          Ok(_) => {
            "this file is not one the jobs of the item left as a result, which holds for a copy of one too"
          }
          Err(NoResult::NoItem) => "there is no item of that number",
          Err(NoResult::NotAskedHere) => "its work was not asked for in that chat",
          Err(NoResult::NoneLeft) => "no job of it left a result file",
          Err(NoResult::Unread) => "its record could not be read now, so the same call may pass later",
        };

        format!(
          "Item {item} does not lift this: {why}. It takes an item whose work was asked for in chat {chat_id} and \
           a file a job of it left with `bmo job done --result`; or, where the owner asked for this file or \
           allowed it, {owners_word}."
        )
      }
    };

    return Some(format!(
      "{path} is kept for room {room}, and a room's file goes into another room (chat {chat_id}) only on the \
       owner's own word or as a result of work that room asked for. {way} Send nothing else in its place."
    ));
  }

  None
}

// The SHA-256 of a file in lowercase hex, none where it cannot be read.
async fn digest(file: &Path) -> Option<String> {
  let file = file.to_path_buf();
  let read = move || {
    let mut hash = Sha256::new();

    std::io::copy(&mut std::fs::File::open(file)?, &mut hash)?;

    Ok::<_, std::io::Error>(format!("{:x}", hash.finalize()))
  };

  tokio::task::spawn_blocking(read).await.ok()?.ok()
}

// A path as it really stands, every link followed, or made absolute where nothing stands there.
fn real_or_resolved(path: &Path) -> PathBuf {
  std::fs::canonicalize(path)
    .unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}
