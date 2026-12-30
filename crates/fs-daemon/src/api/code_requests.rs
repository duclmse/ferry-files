//! The code index's requests over IPC: asking it, a page at a time, and adding, removing and
//! listing its folders.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fs_protocol::code::{CodeAnswer, CodeFolder};
use fs_protocol::ipc_protocol::CodePage;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::api::privacy::Hidden;
use crate::code_index::{CodeIndex, Question};

/// About the most a page's paths take, far below `MAX_FRAME_BYTES`.
const PAGE_BYTES: usize = 4 << 20;

/// Questions answered at once: each lists a folder on several threads.
static ASKING: Semaphore = Semaphore::const_new(2);

/// Why a question has no answer: an error's code and message.
pub type Refused = (&'static str, String);

/// Answers `question` as `hidden` lets the client see it. A folder holding another user's is
/// not indexed for this client, as leaving those files out of the answer would lose them.
pub async fn ask(
    code: Arc<CodeIndex>,
    question: Question,
    hidden: Arc<Hidden>,
    stop: &CancellationToken,
) -> Result<CodeAnswer, Refused> {
    let _turn = ASKING
        .acquire()
        .await
        .map_err(|e| ("CODE_FAILED", e.to_string()))?;
    let give_up = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&give_up);
    let mut task = tokio::task::spawn_blocking(move || {
        let shown =
            |folder: &std::path::Path| folder.to_str().is_some_and(|f| hidden.shows_all_under(f));
        code.ask_shown(&question, &flag, &shown)
    });
    let done = tokio::select! {
        done = &mut task => done,
        _ = stop.cancelled() => {
            give_up.store(true, Ordering::Relaxed);
            task.await
        }
    };
    let answer = done
        .map_err(|e| ("CODE_FAILED", e.to_string()))?
        .map_err(|e| ("INVALID_QUERY", e))?;
    Ok(CodeAnswer {
        state: answer.state,
        files: answer.files,
        unread: answer.unread,
        unread_folders: answer.unread_folders,
        binary: answer.binary,
    })
}

/// The part of `answer` from `from` on that fits in a page of `most` bytes, one path at least.
/// `from` counts through `files`, then `unread`, then `unread_folders`.
pub fn page(answer: &CodeAnswer, from: u32, most: usize) -> CodePage {
    let mut part = CodeAnswer {
        state: answer.state,
        binary: answer.binary,
        ..Default::default()
    };
    let mut skip = from as usize;
    let mut at = from;
    let mut bytes = 0;
    let mut full = false;
    for (all, into) in [
        (&answer.files, &mut part.files),
        (&answer.unread, &mut part.unread),
        (&answer.unread_folders, &mut part.unread_folders),
    ] {
        let passed = skip.min(all.len());
        skip -= passed;
        for path in &all[passed..] {
            // The path and its length before it.
            bytes += path.len() + 3;
            full |= bytes > most && at > from;
            if full {
                break;
            }
            into.push(path.clone());
            at = at.saturating_add(1);
        }
    }
    CodePage {
        answer: part,
        next: full.then_some(at),
    }
}

/// The first page of `answer`, which is kept in `held` while there's more.
pub fn first_page(answer: CodeAnswer, held: &mut Option<CodeAnswer>) -> CodePage {
    let first = page(&answer, 0, PAGE_BYTES);
    *held = first.next.map(|_| answer);
    first
}

/// The page from `from` on of the answer kept, which goes with its last page.
pub fn next_page(from: u32, held: &mut Option<CodeAnswer>) -> Result<CodePage, Refused> {
    let Some(answer) = held.as_ref() else {
        return Err((
            "NO_ANSWER",
            "there's no more of an answer here: ask again".into(),
        ));
    };
    let next = page(answer, from, PAGE_BYTES);
    if next.next.is_none() {
        *held = None;
    }
    Ok(next)
}

/// The code folders as `hidden` lets them be seen: another user's aren't named, and one that
/// holds such a folder comes without its totals.
pub async fn folders(
    code: Arc<CodeIndex>,
    hidden: Arc<Hidden>,
) -> Result<Vec<CodeFolder>, Refused> {
    let mut folders = tokio::task::spawn_blocking(move || code.folders())
        .await
        .map_err(|e| ("CODE_FAILED", e.to_string()))?;
    folders.retain(|f| hidden.shows(&f.path));
    for f in &mut folders {
        if !hidden.shows_all_under(&f.path) {
            (f.files, f.bytes, f.disk_bytes) = (0, 0, 0);
        }
    }
    Ok(folders)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_protocol::code::CodeState;

    #[test]
    fn pages_neither_lose_nor_repeat() {
        let names = |of: &str, n: usize| (0..n).map(|i| format!("{of}{i}")).collect::<Vec<_>>();
        let answer = CodeAnswer {
            state: CodeState::Ready,
            files: names("f", 7),
            unread: names("u", 3),
            unread_folders: names("d", 2),
            binary: 4,
        };
        for most in [0, 1, 6, 11, 23, 1000] {
            let mut all = CodeAnswer {
                state: CodeState::Ready,
                binary: 4,
                ..Default::default()
            };
            let mut from = Some(0);
            while let Some(at) = from {
                let mut part = page(&answer, at, most);
                assert_eq!((part.answer.state, part.answer.binary), (all.state, 4));
                all.files.append(&mut part.answer.files);
                all.unread.append(&mut part.answer.unread);
                all.unread_folders.append(&mut part.answer.unread_folders);
                assert!(part.next.is_none_or(|n| n > at));
                from = part.next;
            }
            assert_eq!(all, answer, "pages of {most} bytes");
        }
    }

    #[test]
    fn an_answer_is_kept_only_while_there_is_more_of_it() {
        let mut held = None;
        let small = CodeAnswer {
            state: CodeState::Ready,
            files: vec!["a".into()],
            ..Default::default()
        };
        assert_eq!(first_page(small, &mut held).next, None);
        assert!(held.is_none());
        assert_eq!(next_page(1, &mut held).unwrap_err().0, "NO_ANSWER");
        let long = "x".repeat(PAGE_BYTES);
        let big = CodeAnswer {
            state: CodeState::Ready,
            files: vec![long.clone(), long],
            ..Default::default()
        };
        assert_eq!(first_page(big, &mut held).next, Some(1));
        let last = next_page(1, &mut held).unwrap();
        assert_eq!((last.answer.files.len(), last.next), (1, None));
        assert!(held.is_none());
    }
}
