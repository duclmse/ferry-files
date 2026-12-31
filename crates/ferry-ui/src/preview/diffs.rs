//! Changes in the preview (`diff_view.rs`): a patch file, checked against the folder it applies
//! to; and two text files picked together, compared (the older on the left).

use super::*;
use crate::diff_view::{DiffDoc, DiffEvent, DiffView};
use ferry_core::diff::patch::{self, Patch};
use ferry_core::encoding::Encoding;

/// Patches bigger than this are shown as text.
const PATCH_MAX: u64 = 32 << 20;
/// Files bigger than this aren't compared.
pub(crate) const COMPARE_MAX: u64 = 8 << 20;

/// Changes read, to show once their view is made on the UI thread: a patch's with the patch and
/// its file's folder, or two files'.
pub(crate) struct DiffShown {
    doc: DiffDoc,
    patch: Option<(Patch, String)>,
    two: bool,
}

/// The patch file `e` as its changes, or None when it isn't a patch (no file in it) or is too
/// big. `any`: whatever its name says (Open as › As changes).
pub(super) fn read_patch(dev: &Device, e: &Entry, any: bool) -> Option<Shown> {
    if !(any || patch::is_patch(&e.name)) || e.size > PATCH_MAX {
        return None;
    }
    let b = dev.read_range(&e.path, 0, e.size).ok()?;
    let p = patch::parse(&String::from_utf8_lossy(&b));
    if p.files.is_empty() {
        return None;
    }
    let doc = DiffDoc::of_patch(p.clone());
    let dir = ferry_core::device::dirname(&e.path);
    Some(Shown::ToPatch(
        e.name.clone(),
        Box::new(DiffShown {
            doc,
            patch: Some((p, dir)),
            two: false,
        }),
    ))
}

/// Reads `e` as text to compare: Err when it's too big or isn't text.
pub(crate) fn read_text(dev: &Device, e: &Entry) -> Result<String, String> {
    if e.size > COMPARE_MAX {
        return Err(format!("{} is too big to compare.", e.name));
    }
    let b = dev
        .read_range(&e.path, 0, e.size)
        .map_err(|e| e.to_string())?;
    let zero = b[..b.len().min(8192)].contains(&0);
    let s = match Encoding::guess(&b, false) {
        Some(encoding) => encoding.lossy(&b),
        None if zero => return Err(format!("{} isn't text.", e.name)),
        None => String::from_utf8_lossy(&b).into_owned(),
    };
    Ok(s.strip_prefix('\u{feff}')
        .unwrap_or(&s)
        .replace("\r\n", "\n"))
}

/// Whether two files picked can be compared as text: neither a folder, a picture, a video or an
/// archive.
pub(crate) fn comparable(a: &Entry, b: &Entry) -> bool {
    [a, b].iter().all(|e| {
        !e.dir
            && !is_picture(&e.name)
            && !crate::player::plays(&e.name)
            && !is_zip(&e.name)
            && e.size <= COMPARE_MAX
    })
}

impl Preview {
    /// The view for changes read.
    pub(super) fn built_diff(
        &mut self,
        name: String,
        d: DiffShown,
        cx: &mut Context<Self>,
    ) -> Shown {
        let local = self.last.as_ref().is_some_and(|l| l.0 == "pc");
        let dev = self.last.as_ref().map(|l| l.1.clone());
        let DiffShown { doc, patch, two } = d;
        let view = cx.new(|cx| {
            let mut v = DiffView::new(doc, cx);
            v = if two { v.closable() } else { v.with_as_text() };
            if let (Some((p, dir)), Some(dev)) = (patch, dev) {
                v.attach(dev, dir, p, local, cx);
            }
            v
        });
        self.view_sub = Some(cx.subscribe(&view, |this, _, ev: &DiffEvent, cx| match ev {
            DiffEvent::Prefs => cx.emit(PreviewEvent::Prefs),
            DiffEvent::AsText => this.show_as(Some(As::Text), cx),
            DiffEvent::Close => this.stop_compare(cx),
            DiffEvent::Changed => cx.emit(PreviewEvent::Changed),
            DiffEvent::Open(path) => this.open_path(path.clone(), cx),
        }));
        Shown::Patch(name, view)
    }

    /// Opens the file at `path`, on the device shown, as a double-click would.
    fn open_path(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(dev) = self.last.as_ref().map(|l| l.1.clone()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { dev.stat(&path).ok().flatten() })
                .await;
            if let Some(e) = found {
                let _ = this.update(cx, |_, cx| cx.emit(PreviewEvent::OpenFile(e)));
            }
        })
        .detach();
    }

    /// Whether the two files picked can be compared as text.
    pub(super) fn can_compare_text(&self) -> bool {
        matches!(&self.compare_set, Some((_, _, v)) if v.len() == 2 && comparable(&v[0], &v[1]))
    }

    /// Compares the two text files picked, the older on the left.
    pub(super) fn start_text_compare(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, mut picked)) = self.compare_set.clone() else {
            return;
        };
        if picked.len() != 2 {
            return;
        }
        picked.sort_by_key(|e| e.mtime);
        let (a, b) = (picked[0].clone(), picked[1].clone());
        let name = format!("{} ↔ {}", a.name, b.name);
        self.asked += 1;
        let asked = self.asked;
        self.shown = Shown::Loading(name.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let old = read_text(&dev, &a)?;
                    let new = read_text(&dev, &b)?;
                    // Coloured as the newer file's kind.
                    let d = ferry_core::diff::lines(&old, &new);
                    Ok::<_, String>(DiffDoc::of_diff(&b.name, d))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.shown = match got {
                    Ok(doc) => this.built_diff(
                        name,
                        DiffShown {
                            doc,
                            patch: None,
                            two: true,
                        },
                        cx,
                    ),
                    Err(why) => Shown::Failed(why),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
