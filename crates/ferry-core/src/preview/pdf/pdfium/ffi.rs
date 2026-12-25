//! PDFium's library in safe types: every `unsafe` line of the PDF preview is here, and nothing
//! outside sees one of PDFium's pointers.
//!
//! The bindings are written by hand for PDFium 8125 (the version `scripts/ferry.sh libs` and
//! `ferry.ps1` fetch), only for the functions used. Its headers are in the archive those
//! download. When moving to another version, run `pdfium_offsets.c` against its headers and
//! compare the declarations with `functions!` below. `unsigned long` is `c_ulong`: 32 bits on
//! Windows, 64 elsewhere.
//!
//! PDFium may be called from one thread at a time, so everything goes through `Held`, which has
//! its lock. What's read from a document (`Page`, `Text`, `Bitmap`) borrows it, so it's gone
//! before the lock is let go. A piece of work (a page drawn, its text read) takes it once.
//!
//! - Dropping a `Doc` takes the lock, so never drop one while holding it: that would wait for
//!   itself.
//! - PDFium reads a document's file while the lock is held, so a reader must not call PDFium.

use super::PdfRead;
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard};

/// What PDFium's pointers point to, one type each so they can't be mixed up.
macro_rules! opaque {
    ($($name:ident)*) => {
        $(#[repr(C)]
        struct $name {
            _private: [u8; 0],
        })*
    };
}
opaque!(Document PdfPage TextPage PdfBitmap Form LinkAnnot Dest Action OutlineItem Attachment);

/// `FPDF_FILEACCESS`.
#[repr(C)]
struct FileAccess {
    len: c_ulong,
    get_block: unsafe extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int,
    param: *mut c_void,
}

/// `FPDF_FORMFILLINFO`: a version, then callbacks Ferry gives none of. (`xfa_disabled`, an
/// `int` among them, takes a pointer's room with its padding, and is 0 too.)
#[repr(C)]
struct FormFillInfo {
    version: c_int,
    rest: [usize; 34],
}

/// `FPDF_FILEWRITE`, then what `write_block` needs, which PDFium gives back the address of.
#[repr(C)]
struct FileWrite<'a> {
    version: c_int,
    write_block: unsafe extern "C" fn(*mut FileWrite<'a>, *const c_void, c_ulong) -> c_int,
    to: &'a mut dyn std::io::Write,
    failed: Option<String>,
}

/// `FS_RECTF`: a box in points, from the page's bottom left.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// `FS_SIZEF`.
#[repr(C)]
#[derive(Default)]
struct Size {
    width: f32,
    height: f32,
}

// As `pdfium_offsets.c` measured them on 64-bit macOS. On 64-bit Windows, where `len` is 32
// bits, the callback is still at 8.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<FileAccess>() == 24);
    assert!(std::mem::offset_of!(FileAccess, get_block) == 8);
    assert!(std::mem::offset_of!(FileAccess, param) == 16);
    assert!(size_of::<FormFillInfo>() == 280);
    assert!(std::mem::offset_of!(FileWrite, write_block) == 8);
    assert!(std::mem::offset_of!(FileWrite, to) >= 16);
    assert!(size_of::<Rect>() == 16);
    assert!(size_of::<Size>() == 8);
};

const FPDF_ANNOT: c_int = 0x01;
const FPDF_REVERSE_BYTE_ORDER: c_int = 0x10;
const FPDF_BITMAP_BGRA: c_int = 4;
const FPDF_ERR_FILE: c_ulong = 2;
const FPDF_ERR_FORMAT: c_ulong = 3;
const FPDF_ERR_PASSWORD: c_ulong = 4;
const FPDF_ERR_SECURITY: c_ulong = 5;
const FPDF_REMOVE_SECURITY: c_ulong = 4;
const PDFACTION_GOTO: c_ulong = 1;
const PDFACTION_URI: c_ulong = 3;
const FORMTYPE_NONE: c_int = 0;
/// `FPDF_GetSecurityHandlerRevision` for a document that isn't encrypted.
const NOT_ENCRYPTED: c_int = -1;
const WHITE: c_ulong = 0xFFFF_FFFF;

/// A function found in the library, of whatever type.
type Found = unsafe extern "C" fn();

macro_rules! functions {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Functions {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Functions {
            /// The functions as `find` gives them by name (with its ending zero); None when one
            /// is missing.
            ///
            /// # Safety
            ///
            /// `find` must give PDFium's own function of that name, as declared here.
            unsafe fn of(find: impl Fn(&'static str) -> Option<Found>) -> Option<Functions> {
                Some(Functions {
                    $($name: {
                        let found = find(concat!(stringify!($name), "\0"))?;
                        #[allow(clippy::useless_transmute)] // One is of `Found`'s own type.
                        unsafe {
                            std::mem::transmute::<
                                Found,
                                unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                            >(found)
                        }
                    },)*
                })
            }
        }

        #[cfg(test)]
        const NAMES: &[&str] = &[$(concat!(stringify!($name), "\0")),*];
    };
}

functions! {
    // The library.
    FPDF_InitLibrary();
    FPDF_GetLastError() -> c_ulong;
    // A document.
    FPDF_LoadMemDocument64(*const c_void, usize, *const c_char) -> *mut Document;
    FPDF_LoadCustomDocument(*mut FileAccess, *const c_char) -> *mut Document;
    FPDF_CloseDocument(*mut Document);
    FPDF_GetPageCount(*mut Document) -> c_int;
    FPDF_GetPageSizeByIndexF(*mut Document, c_int, *mut Size) -> c_int;
    // A page.
    FPDF_LoadPage(*mut Document, c_int) -> *mut PdfPage;
    FPDF_ClosePage(*mut PdfPage);
    FPDF_GetPageWidthF(*mut PdfPage) -> f32;
    FPDF_GetPageHeightF(*mut PdfPage) -> f32;
    FPDF_PageToDevice(*mut PdfPage, c_int, c_int, c_int, c_int, c_int, f64, f64, *mut c_int, *mut c_int) -> c_int;
    // Drawing.
    FPDFBitmap_CreateEx(c_int, c_int, c_int, *mut c_void, c_int) -> *mut PdfBitmap;
    FPDFBitmap_FillRect(*mut PdfBitmap, c_int, c_int, c_int, c_int, c_ulong) -> c_int;
    FPDFBitmap_GetBuffer(*mut PdfBitmap) -> *mut c_void;
    FPDFBitmap_GetStride(*mut PdfBitmap) -> c_int;
    FPDFBitmap_Destroy(*mut PdfBitmap);
    FPDF_RenderPageBitmap(*mut PdfBitmap, *mut PdfPage, c_int, c_int, c_int, c_int, c_int, c_int);
    // Form fields.
    FPDFDOC_InitFormFillEnvironment(*mut Document, *mut FormFillInfo) -> *mut Form;
    FPDFDOC_ExitFormFillEnvironment(*mut Form);
    FPDF_GetFormType(*mut Document) -> c_int;
    FPDF_FFLDraw(*mut Form, *mut PdfBitmap, *mut PdfPage, c_int, c_int, c_int, c_int, c_int, c_int);
    // Text.
    FPDFText_LoadPage(*mut PdfPage) -> *mut TextPage;
    FPDFText_ClosePage(*mut TextPage);
    FPDFText_CountChars(*mut TextPage) -> c_int;
    FPDFText_GetUnicode(*mut TextPage, c_int) -> c_uint;
    FPDFText_IsGenerated(*mut TextPage, c_int) -> c_int;
    FPDFText_GetLooseCharBox(*mut TextPage, c_int, *mut Rect) -> c_int;
    // Links.
    FPDFLink_Enumerate(*mut PdfPage, *mut c_int, *mut *mut LinkAnnot) -> c_int;
    FPDFLink_GetAnnotRect(*mut LinkAnnot, *mut Rect) -> c_int;
    FPDFLink_GetDest(*mut Document, *mut LinkAnnot) -> *mut Dest;
    FPDFLink_GetAction(*mut LinkAnnot) -> *mut Action;
    FPDFAction_GetType(*mut Action) -> c_ulong;
    FPDFAction_GetDest(*mut Document, *mut Action) -> *mut Dest;
    FPDFAction_GetURIPath(*mut Document, *mut Action, *mut c_void, c_ulong) -> c_ulong;
    FPDFDest_GetDestPageIndex(*mut Document, *mut Dest) -> c_int;
    // The outline.
    FPDFBookmark_GetFirstChild(*mut Document, *mut OutlineItem) -> *mut OutlineItem;
    FPDFBookmark_GetNextSibling(*mut Document, *mut OutlineItem) -> *mut OutlineItem;
    FPDFBookmark_GetTitle(*mut OutlineItem, *mut c_void, c_ulong) -> c_ulong;
    FPDFBookmark_GetDest(*mut Document, *mut OutlineItem) -> *mut Dest;
    FPDFBookmark_GetAction(*mut OutlineItem) -> *mut Action;
    // What the document says about itself.
    FPDF_GetMetaText(*mut Document, *const c_char, *mut c_void, c_ulong) -> c_ulong;
    FPDF_GetFileVersion(*mut Document, *mut c_int) -> c_int;
    FPDF_GetSecurityHandlerRevision(*mut Document) -> c_int;
    FPDFDoc_GetAttachmentCount(*mut Document) -> c_int;
    FPDFDoc_GetAttachment(*mut Document, c_int) -> *mut Attachment;
    FPDFAttachment_GetName(*mut Attachment, *mut u16, c_ulong) -> c_ulong;
    FPDFAttachment_GetFile(*mut Attachment, *mut c_void, c_ulong, *mut c_ulong) -> c_int;
    // Writing it.
    FPDF_SaveAsCopy(*mut Document, *mut FileWrite<'_>, c_ulong) -> c_int;
}

static LOCK: Mutex<()> = Mutex::new(());

/// PDFium loaded and started. It stays so for the life of the app.
pub struct Pdfium {
    f: Functions,
}

impl Pdfium {
    /// The library at `path`; None when it isn't there, won't load or lacks a function.
    pub fn load(path: &Path) -> Option<Pdfium> {
        // Safety: loading a library runs its own start code; this is PDFium's, from the places
        // `candidates` lists.
        let library = unsafe { Library::new(path) }.ok()?;
        // Safety: the types are those of PDFium's headers.
        let f = unsafe {
            Functions::of(|name| {
                library
                    .get::<Found>(name.as_bytes())
                    .ok()
                    .map(|found| *found)
            })
        }?;
        // The functions are good for as long as the library is loaded: always, from here.
        std::mem::forget(library);
        let pdfium = Pdfium { f };
        let held = pdfium.hold();
        // Safety: called once, as `crate::preview::pdf::pdfium` loads PDFium once, before anything else.
        unsafe { (held.f.FPDF_InitLibrary)() };
        drop(held);
        Some(pdfium)
    }

    /// PDFium's lock, waited for.
    fn hold(&self) -> Held<'_> {
        Held {
            f: &self.f,
            // A panic while it was held leaves nothing half done on Ferry's side.
            _lock: LOCK.lock().unwrap_or_else(|e| e.into_inner()),
            _one_thread: PhantomData,
        }
    }

    /// Opens the PDF in `bytes`, with its password if it has one.
    pub fn open_bytes(
        &'static self,
        bytes: Vec<u8>,
        password: Option<&CStr>,
    ) -> Result<Doc, Unopened> {
        let held = self.hold();
        // Safety: `Doc` keeps the bytes, unmoved on the heap, until the document is closed.
        let at = unsafe {
            let password = password.map_or(null(), CStr::as_ptr);
            (held.f.FPDF_LoadMemDocument64)(bytes.as_ptr().cast(), bytes.len(), password)
        };
        held.opened(at, self, Source::Bytes { _bytes: bytes })
            .map_err(|(why, _)| why)
    }

    pub fn open_reader(
        &'static self,
        mut reader: Box<dyn PdfRead>,
        password: Option<&CStr>,
    ) -> Result<Doc, Unopened> {
        let len = reader
            .seek(std::io::SeekFrom::End(0))
            .map_err(|e| Unopened::Unread(e.to_string()))?;
        // 32 bits on Windows.
        let len = c_ulong::try_from(len).map_err(|_| Unopened::TooBig)?;
        let reading = Box::into_raw(Box::new(Reading {
            reader,
            failed: None,
        }));
        let access = Box::into_raw(Box::new(FileAccess {
            len,
            get_block,
            param: reading.cast(),
        }));
        let source = Source::Reader { access, reading };
        let held = self.hold();
        // Safety: `source` keeps both where they are until the document is closed.
        let at = unsafe {
            let password = password.map_or(null(), CStr::as_ptr);
            (held.f.FPDF_LoadCustomDocument)(access, password)
        };
        held.opened(at, self, source).map_err(|(why, source)| {
            // A file that can't be read isn't a damaged one.
            source.failed().map_or(why, Unopened::Unread)
        })
    }
}

/// Why a document didn't open.
#[derive(Debug, PartialEq)]
pub enum Unopened {
    /// Locked with a password, and not the one given.
    Locked,
    /// Not a PDF, or a damaged one.
    NotPdf,
    /// The file couldn't be read.
    Unread(String),
    /// Longer than PDFium can be told on this computer (4 GB, on Windows).
    TooBig,
    Other(&'static str),
}

/// A PDF opened, with what PDFium reads it from.
pub struct Doc {
    pdfium: &'static Pdfium,
    at: *mut Document,
    /// The form's fields, when it has any, and the structure PDFium keeps the address of.
    form: Option<(*mut Form, *mut FormFillInfo)>,
    _source: Source,
}

// Safety: PDFium's pointers are used only through `Held`, by one thread at a time, and it ties
// nothing to the thread. The reader is `Send`, and is used only by PDFium, so under that lock.
unsafe impl Send for Doc {}
unsafe impl Sync for Doc {}

impl Doc {
    /// PDFium's lock, waited for: everything on the document is asked through it.
    pub fn hold(&self) -> Held<'static> {
        self.pdfium.hold()
    }

    #[cfg(test)]
    pub fn has_form(&self) -> bool {
        self.form.is_some()
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        let held = self.pdfium.hold();
        // Safety: the last use of each, the form before its document. `Page` and the rest
        // borrow the document, so none is left.
        unsafe {
            if let Some((form, _)) = self.form {
                (held.f.FPDFDOC_ExitFormFillEnvironment)(form);
            }
            (held.f.FPDF_CloseDocument)(self.at);
        }
        drop(held);
        if let Some((_, info)) = self.form.take() {
            // Safety: made by `Box::into_raw`, and PDFium is done with it.
            drop(unsafe { Box::from_raw(info) });
        }
        // `source` goes after this, PDFium being done with it.
    }
}

/// What a document is read from, kept where PDFium was told it is.
enum Source {
    Bytes {
        _bytes: Vec<u8>,
    },
    Reader {
        access: *mut FileAccess,
        reading: *mut Reading,
    },
}

impl Source {
    /// Why a read failed, if one did.
    fn failed(&self) -> Option<String> {
        match self {
            Source::Bytes { .. } => None,
            // Safety: PDFium isn't running, so nothing else is using it.
            Source::Reader { reading, .. } => unsafe { (**reading).failed.take() },
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Source::Reader { access, reading } = *self {
            // Safety: both made by `Box::into_raw`, and the document is closed.
            unsafe {
                drop(Box::from_raw(access));
                drop(Box::from_raw(reading));
            }
        }
    }
}

struct Reading {
    reader: Box<dyn PdfRead>,
    /// The last read that failed.
    failed: Option<String>,
}

/// PDFium's `m_GetBlock`: `size` bytes from `at` into `to`. Any answer but 0 says that all of
/// them are there: after a part, PDFium would take what was in the rest of its buffer for the
/// file's. It asks for no more than the file has.
unsafe extern "C" fn get_block(
    param: *mut c_void,
    at: c_ulong,
    to: *mut u8,
    size: c_ulong,
) -> c_int {
    // Safety: `param` is the `Reading` of the document's `Source`, used only here while PDFium
    // runs, and `to` has room for `size` bytes, which it's zeroed for: a reader may look at it.
    let (reading, to) = unsafe {
        std::ptr::write_bytes(to, 0, size as usize);
        (
            &mut *param.cast::<Reading>(),
            std::slice::from_raw_parts_mut(to, size as usize),
        )
    };
    // A panic can't go through PDFium.
    let read = catch_unwind(AssertUnwindSafe(|| {
        #[allow(clippy::unnecessary_cast)] // 32 bits on Windows.
        reading.reader.seek(std::io::SeekFrom::Start(at as u64))?;
        reading.reader.read_exact(to)
    }));
    reading.failed = Some(match read {
        Ok(Ok(())) => return 1,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            "the file ended too soon.".to_string()
        }
        Ok(Err(e)) => e.to_string(),
        Err(_) => "reading the file stopped with an error in Ferry.".to_string(),
    });
    0
}

/// PDFium's `WriteBlock`: any answer but 0 says that all of it was written.
unsafe extern "C" fn write_block(
    this: *mut FileWrite<'_>,
    from: *const c_void,
    size: c_ulong,
) -> c_int {
    if size == 0 {
        return 1;
    }
    // Safety: `this` is the one `write_unlocked` gave, used only here while PDFium runs, and
    // `from` has `size` bytes.
    let (this, from) = unsafe {
        (
            &mut *this,
            std::slice::from_raw_parts(from.cast::<u8>(), size as usize),
        )
    };
    // A panic can't go through PDFium.
    this.failed = Some(
        match catch_unwind(AssertUnwindSafe(|| this.to.write_all(from))) {
            Ok(Ok(())) => return 1,
            Ok(Err(e)) => e.to_string(),
            Err(_) => "writing the file stopped with an error in Ferry.".to_string(),
        },
    );
    0
}

/// PDFium with its lock. It stays on its thread.
pub struct Held<'a> {
    f: &'a Functions,
    _lock: MutexGuard<'static, ()>,
    /// Not to be shared with another thread, which could then call PDFium at the same time.
    _one_thread: PhantomData<*const ()>,
}

impl Held<'_> {
    /// The document PDFium gave, or why it gave none, with the source back.
    fn opened(
        &self,
        at: *mut Document,
        pdfium: &'static Pdfium,
        source: Source,
    ) -> Result<Doc, (Unopened, Source)> {
        if at.is_null() {
            // Safety: right after the call that failed, under the same lock.
            let why = match unsafe { (self.f.FPDF_GetLastError)() } {
                FPDF_ERR_PASSWORD => Unopened::Locked,
                FPDF_ERR_FORMAT => Unopened::NotPdf,
                FPDF_ERR_FILE => Unopened::Other("the file couldn't be opened."),
                FPDF_ERR_SECURITY => {
                    Unopened::Other("it's encrypted in a way PDFium doesn't know.")
                }
                _ => Unopened::Other("PDFium didn't say why."),
            };
            return Err((why, source));
        }
        let info = Box::into_raw(Box::new(FormFillInfo {
            version: 2,
            rest: [0; 34],
        }));
        // Safety: `info` stays where it is until the form is closed. A form with no fields isn't
        // kept.
        let form = unsafe {
            let form = (self.f.FPDFDOC_InitFormFillEnvironment)(at, info);
            if !form.is_null() && (self.f.FPDF_GetFormType)(at) != FORMTYPE_NONE {
                Some((form, info))
            } else {
                if !form.is_null() {
                    (self.f.FPDFDOC_ExitFormFillEnvironment)(form);
                }
                drop(Box::from_raw(info));
                None
            }
        };
        Ok(Doc {
            pdfium,
            at,
            form,
            _source: source,
        })
    }

    pub fn page_count(&self, doc: &Doc) -> usize {
        usize::try_from(unsafe { (self.f.FPDF_GetPageCount)(doc.at) }).unwrap_or(0)
    }

    /// Page `n`'s (from 0) width and height in points as it's shown, without loading it.
    pub fn page_size(&self, doc: &Doc, n: usize) -> Option<[f32; 2]> {
        let n = c_int::try_from(n).ok()?;
        let mut size = Size::default();
        let got = unsafe { (self.f.FPDF_GetPageSizeByIndexF)(doc.at, n, &mut size) };
        (got != 0).then_some([size.width, size.height])
    }

    /// Page `n` (from 0).
    pub fn page<'h>(&'h self, doc: &'h Doc, n: usize) -> Option<Page<'h>> {
        if n >= self.page_count(doc) {
            return None;
        }
        let at = unsafe { (self.f.FPDF_LoadPage)(doc.at, c_int::try_from(n).ok()?) };
        (!at.is_null()).then_some(Page {
            held: self,
            doc,
            at,
        })
    }

    /// A picture to draw on, white; None when it's empty or there's no memory for it.
    pub fn bitmap(&self, width: c_int, height: c_int) -> Option<Bitmap<'_>> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let at =
            unsafe { (self.f.FPDFBitmap_CreateEx)(width, height, FPDF_BITMAP_BGRA, null_mut(), 0) };
        if at.is_null() {
            return None;
        }
        let bitmap = Bitmap {
            held: self,
            at,
            width: width as usize,
            height: height as usize,
        };
        let filled = unsafe { (self.f.FPDFBitmap_FillRect)(at, 0, 0, width, height, WHITE) };
        (filled != 0).then_some(bitmap)
    }

    /// The outline's first bookmark.
    pub fn first_bookmark<'h>(&'h self, doc: &'h Doc) -> Option<Bookmark<'h>> {
        Bookmark::of(self, doc, unsafe {
            (self.f.FPDFBookmark_GetFirstChild)(doc.at, null_mut())
        })
    }

    /// What the document says of itself under `tag` ("Title", "Author"...).
    pub fn meta(&self, doc: &Doc, tag: &CStr) -> Option<String> {
        wide(|to, len| unsafe { (self.f.FPDF_GetMetaText)(doc.at, tag.as_ptr(), to.cast(), len) })
    }

    /// The version of PDF the file says it is: 17 for 1.7.
    pub fn version(&self, doc: &Doc) -> Option<c_int> {
        let mut version = 0;
        let got = unsafe { (self.f.FPDF_GetFileVersion)(doc.at, &mut version) };
        (got != 0).then_some(version)
    }

    pub fn encrypted(&self, doc: &Doc) -> bool {
        (unsafe { (self.f.FPDF_GetSecurityHandlerRevision)(doc.at) }) != NOT_ENCRYPTED
    }

    /// Writes the document to `to` with no password and no encryption, or says why it couldn't.
    pub fn write_unlocked(&self, doc: &Doc, to: &mut dyn std::io::Write) -> Result<(), String> {
        let mut out = FileWrite {
            version: 1,
            write_block,
            to,
            failed: None,
        };
        // Safety: `out` outlives the call, and PDFium keeps nothing of it.
        let done = unsafe { (self.f.FPDF_SaveAsCopy)(doc.at, &mut out, FPDF_REMOVE_SECURITY) };
        match out.failed {
            Some(why) => Err(why),
            None if done == 0 => Err("PDFium didn't say why.".into()),
            None => Ok(()),
        }
    }

    /// The files attached: their names, and sizes in bytes.
    pub fn attachments(&self, doc: &Doc) -> Vec<(String, u64)> {
        let count = unsafe { (self.f.FPDFDoc_GetAttachmentCount)(doc.at) };
        (0..count)
            .filter_map(|n| {
                let at = unsafe { (self.f.FPDFDoc_GetAttachment)(doc.at, n) };
                if at.is_null() {
                    return None;
                }
                let name = wide(|to, len| unsafe { (self.f.FPDFAttachment_GetName)(at, to, len) });
                let mut size: c_ulong = 0;
                // With no room given, only the size is told.
                let got = unsafe { (self.f.FPDFAttachment_GetFile)(at, null_mut(), 0, &mut size) };
                #[allow(clippy::unnecessary_cast)] // 32 bits on Windows.
                let size = if got == 0 { 0 } else { size as u64 };
                Some((name.unwrap_or_default(), size))
            })
            .collect()
    }

    /// The page (from 0) `dest` is in `doc`.
    fn page_of(&self, doc: &Doc, dest: *mut Dest) -> Option<usize> {
        if dest.is_null() {
            return None;
        }
        usize::try_from(unsafe { (self.f.FPDFDest_GetDestPageIndex)(doc.at, dest) }).ok()
    }

    /// The page (from 0) `action` goes to in `doc`.
    fn page_of_action(&self, doc: &Doc, action: *mut Action) -> Option<usize> {
        self.is_action(action, PDFACTION_GOTO)
            .then(|| self.page_of(doc, unsafe { (self.f.FPDFAction_GetDest)(doc.at, action) }))?
    }

    fn is_action(&self, action: *mut Action, kind: c_ulong) -> bool {
        !action.is_null() && unsafe { (self.f.FPDFAction_GetType)(action) } == kind
    }

    /// The web address `action` opens.
    fn uri_of(&self, doc: &Doc, action: *mut Action) -> Option<String> {
        if !self.is_action(action, PDFACTION_URI) {
            return None;
        }
        let read = |to: *mut c_void, len| unsafe {
            (self.f.FPDFAction_GetURIPath)(doc.at, action, to, len)
        };
        let len = read(null_mut(), 0);
        let mut bytes = vec![0u8; len as usize];
        let got = read(bytes.as_mut_ptr().cast(), len);
        bytes.truncate(got as usize);
        let text = CStr::from_bytes_with_nul(&bytes).ok()?.to_str().ok()?;
        Some(text.to_string())
    }
}

/// Text PDFium gives as UTF-16, its length in bytes with the ending zero: `read` writes it in
/// the room given if there's enough, and answers how much it needs. None when it's empty or
/// not valid.
fn wide(read: impl Fn(*mut u16, c_ulong) -> c_ulong) -> Option<String> {
    let len = read(null_mut(), 0);
    let mut text = vec![0u16; (len as usize).div_ceil(2)];
    let got = read(text.as_mut_ptr(), len);
    text.truncate(got as usize / 2);
    // As it's in memory: little-endian, as every computer Ferry is built for.
    let text = String::from_utf16(&text).ok()?;
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_string())
}

/// A heading in a document's outline.
#[derive(Clone, Copy)]
pub struct Bookmark<'h> {
    held: &'h Held<'h>,
    doc: &'h Doc,
    at: *mut OutlineItem,
}

impl<'h> Bookmark<'h> {
    fn of(held: &'h Held<'h>, doc: &'h Doc, at: *mut OutlineItem) -> Option<Self> {
        (!at.is_null()).then_some(Bookmark { held, doc, at })
    }

    pub fn title(&self) -> Option<String> {
        wide(|to, len| unsafe { (self.held.f.FPDFBookmark_GetTitle)(self.at, to.cast(), len) })
    }

    /// The page it goes to (from 0): its own, else its action's.
    pub fn page(&self) -> Option<usize> {
        let (f, doc) = (self.held.f, self.doc);
        let dest = unsafe { (f.FPDFBookmark_GetDest)(doc.at, self.at) };
        self.held.page_of(doc, dest).or_else(|| {
            let action = unsafe { (f.FPDFBookmark_GetAction)(self.at) };
            self.held.page_of_action(doc, action)
        })
    }

    pub fn first_child(&self) -> Option<Self> {
        Self::of(self.held, self.doc, unsafe {
            (self.held.f.FPDFBookmark_GetFirstChild)(self.doc.at, self.at)
        })
    }

    pub fn next(&self) -> Option<Self> {
        Self::of(self.held, self.doc, unsafe {
            (self.held.f.FPDFBookmark_GetNextSibling)(self.doc.at, self.at)
        })
    }
}

/// A page loaded.
pub struct Page<'h> {
    held: &'h Held<'h>,
    doc: &'h Doc,
    at: *mut PdfPage,
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        unsafe { (self.held.f.FPDF_ClosePage)(self.at) }
    }
}

/// A link on a page: its box in points, and the page (from 0) or web address it goes to.
pub struct PageLink {
    pub rect: Rect,
    pub page: Option<usize>,
    pub uri: Option<String>,
}

impl Page<'_> {
    /// In points, as the page is shown.
    pub fn width(&self) -> f32 {
        unsafe { (self.held.f.FPDF_GetPageWidthF)(self.at) }
    }

    pub fn height(&self) -> f32 {
        unsafe { (self.held.f.FPDF_GetPageHeightF)(self.at) }
    }

    /// Where the point (`x`, `y`) of the page is, from the top left, when it's shown as a square
    /// `side` wide.
    pub fn shown_at(&self, side: c_int, x: f32, y: f32) -> Option<(c_int, c_int)> {
        let (mut to_x, mut to_y) = (0, 0);
        let got = unsafe {
            (self.held.f.FPDF_PageToDevice)(
                self.at,
                0,
                0,
                side,
                side,
                0,
                x.into(),
                y.into(),
                &mut to_x,
                &mut to_y,
            )
        };
        (got != 0).then_some((to_x, to_y))
    }

    /// Draws the page `size` pixels big on `bitmap`, its corner at `start`: only what falls in
    /// the bitmap. PDFium swaps its BGRA to RGBA as it draws.
    pub fn draw(&self, bitmap: &Bitmap, start: (c_int, c_int), size: (c_int, c_int)) {
        let ((x, y), (w, h)) = (start, size);
        let flags = FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER;
        unsafe {
            (self.held.f.FPDF_RenderPageBitmap)(bitmap.at, self.at, x, y, w, h, 0, flags);
            if let Some((form, _)) = self.doc.form {
                (self.held.f.FPDF_FFLDraw)(form, bitmap.at, self.at, x, y, w, h, 0, flags);
            }
        }
    }

    pub fn links(&self) -> Vec<PageLink> {
        let f = self.held.f;
        let mut links = vec![];
        // Moved by PDFium alone, past annotations that aren't links too.
        let mut next = 0;
        let mut link = null_mut();
        while unsafe { (f.FPDFLink_Enumerate)(self.at, &mut next, &mut link) } != 0 {
            let mut rect = Rect::default();
            if unsafe { (f.FPDFLink_GetAnnotRect)(link, &mut rect) } == 0 {
                continue;
            }
            let dest = unsafe { (f.FPDFLink_GetDest)(self.doc.at, link) };
            let action = unsafe { (f.FPDFLink_GetAction)(link) };
            links.push(PageLink {
                rect,
                page: (self.held.page_of(self.doc, dest))
                    .or_else(|| self.held.page_of_action(self.doc, action)),
                uri: self.held.uri_of(self.doc, action),
            });
        }
        links
    }

    pub fn text(&self) -> Option<Text<'_>> {
        let at = unsafe { (self.held.f.FPDFText_LoadPage)(self.at) };
        (!at.is_null()).then_some(Text { page: self, at })
    }
}

/// A page's text.
pub struct Text<'p> {
    page: &'p Page<'p>,
    at: *mut TextPage,
}

impl Drop for Text<'_> {
    fn drop(&mut self) {
        unsafe { (self.page.held.f.FPDFText_ClosePage)(self.at) }
    }
}

impl Text<'_> {
    /// Each character, with its box in points (the line's height, the letter's room); None for
    /// one PDFium adds itself, as a space between words set apart.
    pub fn chars(&self) -> impl Iterator<Item = (char, Option<Rect>)> {
        let f = self.page.held.f;
        let count = unsafe { (f.FPDFText_CountChars)(self.at) };
        (0..count).map(move |n| {
            let c = unsafe { (f.FPDFText_GetUnicode)(self.at, n) };
            let mut rect = Rect::default();
            let has_box = unsafe {
                (f.FPDFText_IsGenerated)(self.at, n) != 1
                    && (f.FPDFText_GetLooseCharBox)(self.at, n, &mut rect) != 0
            };
            (
                char::from_u32(c).unwrap_or('\u{FFFD}'),
                has_box.then_some(rect),
            )
        })
    }
}

/// A picture to draw on.
pub struct Bitmap<'h> {
    held: &'h Held<'h>,
    at: *mut PdfBitmap,
    width: usize,
    height: usize,
}

impl Drop for Bitmap<'_> {
    fn drop(&mut self) {
        unsafe { (self.held.f.FPDFBitmap_Destroy)(self.at) }
    }
}

impl Bitmap<'_> {
    /// Its rows, each of its width in pixels of 4 bytes; None when PDFium has no picture to give.
    pub fn rows(&self) -> Option<impl Iterator<Item = &[u8]>> {
        let f = self.held.f;
        let (from, stride) = unsafe {
            (
                (f.FPDFBitmap_GetBuffer)(self.at),
                (f.FPDFBitmap_GetStride)(self.at),
            )
        };
        let (stride, row) = (usize::try_from(stride).ok()?, self.width * 4);
        if from.is_null() || stride < row {
            return None;
        }
        // Safety: PDFium's buffer is `stride` bytes for each row, all set as it was filled, and
        // stays until the bitmap goes, which this borrows.
        let all = unsafe { std::slice::from_raw_parts(from.cast::<u8>(), stride * self.height) };
        Some(all.chunks_exact(stride).map(move |r| &r[..row]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_without_one_of_the_functions_isnt_used() {
        unsafe extern "C" fn nothing() {}
        // Safety: none of them is called.
        assert!(unsafe { Functions::of(|_| Some(nothing)) }.is_some());
        for missing in NAMES {
            let found = |name| (name != *missing).then_some(nothing as Found);
            assert!(unsafe { Functions::of(found) }.is_none(), "{missing}");
        }
        assert!(Pdfium::load(Path::new("no-such-pdfium")).is_none());
    }

    #[test]
    fn text_that_is_empty_cut_or_broken() {
        let give = |units: &'static [u16]| {
            wide(move |to, len| {
                if len as usize >= units.len() * 2 {
                    unsafe { to.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
                }
                (units.len() * 2) as c_ulong
            })
        };
        assert_eq!(give(&[0x41, 0xD83D, 0xDE00, 0]).as_deref(), Some("A😀"));
        assert_eq!(give(&[0]), None);
        assert_eq!(give(&[]), None);
        assert_eq!(give(&[0x41, 0xD800, 0]), None);
        // Shorter the second time it's asked for.
        let asked = std::cell::Cell::new(false);
        let shorter = wide(|to, _| {
            if !asked.replace(true) {
                return 8;
            }
            unsafe { to.write(0x42) };
            4
        });
        assert_eq!(shorter.as_deref(), Some("B"));
    }
}
