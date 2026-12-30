//! Find in folder with fsd's code index: only the files it names are read, and Ferry's own walk
//! says which of those the search takes, so the results are those of reading the folder.

use super::*;
use crate::fsd;
use fs_protocol::code::CodeState;

/// `in_folder`, asking fsd's code index first. It reads the folder as `in_folder` does when the
/// index can't answer for this search: `Done::how` says which it was.
pub fn in_folder_indexed(
    root: &str,
    options: walk::Options,
    unsaved: &HashMap<String, Unsaved>,
    query: &Query,
    stop: &AtomicBool,
    emit: &(dyn Fn(Found) + Sync),
) -> Result<Done, String> {
    let (how, answer) = ask_index(root, &options, query, stop);
    let Some(answer) = answer else {
        let done = in_folder(root, options, unsaved, query, stop, emit)?;
        return Ok(Done { how, ..done });
    };
    // A tab's text not saved is searched whatever the index says of its file.
    let files = answer.files.into_iter().chain(answer.unread);
    let mut only = walk::Only::new(files.chain(unsaved.keys().cloned()), answer.unread_folders);
    // The index has documents as binary files, not what's written in them.
    if query.documents {
        only = only.and_also(documents::is_document);
    }
    let mut done = listed(root, options, Some(only), unsaved, query, stop, emit)?;
    // fsd counts the binary files but doesn't name them, so with names asked for or left out it
    // isn't known how many the search would take. Nor how many of them are documents.
    if !query.documents && query.include.is_none() && query.exclude.is_empty() {
        done.binary += answer.binary as usize;
    }
    done.how = how;
    Ok(done)
}

/// How the search goes, and fsd's answer when it's to be used.
fn ask_index(
    root: &str,
    options: &walk::Options,
    query: &Query,
    stop: &AtomicBool,
) -> (How, Option<fs_protocol::code::CodeAnswer>) {
    // The index leaves out what's ignored and the folders Find in folder does.
    let usual = options.ignore_rules && !options.follow_links && options.skip == walk::SKIPPED;
    let Some(wanted) = query.wanted.clone().filter(|_| usual) else {
        return (How::Unasked, None);
    };
    if crate::inside::is_inside(root) {
        return (How::Unasked, None);
    }
    let folder = platform::native(root).to_string_lossy().into_owned();
    match fsd::code::files(folder, wanted.all_of, wanted.any_of, options.hidden, stop) {
        Some(a) if a.state == CodeState::Ready => (How::Indexed, Some(a)),
        Some(a) => (How::Read(a.state), None),
        None => (How::NoAnswer, None),
    }
}

#[cfg(test)]
mod tests;
