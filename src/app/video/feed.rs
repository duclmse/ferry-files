//! Playing a file through ffmpeg (src-tauri/src/preview/ffmpeg.rs): ffmpeg makes MP4 from the
//! time asked for on, which the backend's little server sends as it's made, and this feeds it to
//! the player a piece at a time (Media Source Extensions). Seeking to a time not loaded yet starts
//! again from there. Reading stops while a minute and a half is loaded ahead, so ffmpeg waits too
//! and the computer isn't kept busy converting what may never be watched.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlMediaElement, MediaSource, MediaSourceReadyState, SourceBuffer};

/// A file ready to play through ffmpeg, as `media_stream` gives it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    /// Gives the MP4 from `?t=` seconds on.
    pub url: String,
    pub mime: String,
    pub duration: f64,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Converted, not only repackaged.
    #[serde(default)]
    pub converts: bool,
}

/// Seconds loaded ahead of what's playing before reading stops for a while.
const AHEAD: f64 = 90.0;
/// Seconds kept behind what's playing when the web view has no room for more.
const BEHIND: f64 = 10.0;

fn has_media_source() -> bool {
    js_sys::Reflect::has(&js_sys::global(), &"MediaSource".into()).unwrap_or(false)
}

/// The codecs this web view can play as fragmented MP4, by the names `media_stream` takes.
pub fn playable_codecs() -> Vec<String> {
    if !has_media_source() {
        return vec![];
    }
    [
        ("h264", "video/mp4; codecs=\"avc1.640028\""),
        ("hevc", "video/mp4; codecs=\"hvc1.1.6.L120.B0\""),
        ("vp9", "video/mp4; codecs=\"vp09.00.40.08\""),
        ("av1", "video/mp4; codecs=\"av01.0.08M.08\""),
        ("aac", "audio/mp4; codecs=\"mp4a.40.2\""),
        ("mp3", "audio/mp4; codecs=\"mp4a.69\""),
        ("opus", "audio/mp4; codecs=\"opus\""),
        ("flac", "audio/mp4; codecs=\"flac\""),
        ("ac3", "audio/mp4; codecs=\"ac-3\""),
        ("eac3", "audio/mp4; codecs=\"ec-3\""),
    ]
    .into_iter()
    .filter(|(_, t)| MediaSource::is_type_supported(t))
    .map(|(n, _)| n.to_string())
    .collect()
}

/// Whether the web view can play `mime` this way.
pub fn can_play(mime: &str) -> bool {
    has_media_source() && MediaSource::is_type_supported(mime)
}

struct Inner {
    media: HtmlMediaElement,
    ms: MediaSource,
    stream: Stream,
    object_url: String,
    sb: RefCell<Option<SourceBuffer>>,
    /// Counts the starts: a reading that isn't the latest stops.
    run: Cell<u32>,
    abort: RefCell<Option<web_sys::AbortController>>,
    on_open: RefCell<Option<Closure<dyn FnMut()>>>,
    on_seek: RefCell<Option<Closure<dyn FnMut()>>>,
    failed: Rc<dyn Fn(String)>,
}

/// A player fed by ffmpeg, until `stop`.
#[derive(Clone)]
pub struct Feed(Rc<Inner>);

/// Resolves when `target` next sends `event`. A source buffer sends `updateend` after an error
/// or an abort too.
async fn next_event(target: &web_sys::EventTarget, event: &str) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        let o = web_sys::AddEventListenerOptions::new();
        o.set_once(true);
        let _ = target
            .add_event_listener_with_callback_and_add_event_listener_options(event, &resolve, &o);
    });
    let _ = JsFuture::from(p).await;
}

async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        let _ = web_sys::window()
            .map(|w| w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms));
    });
    let _ = JsFuture::from(p).await;
}

/// Seconds loaded from `t` on, without a gap.
fn loaded_from(sb: &SourceBuffer, t: f64) -> f64 {
    let Ok(r) = sb.buffered() else { return 0.0 };
    (0..r.length())
        .filter_map(|i| Some((r.start(i).ok()?, r.end(i).ok()?)))
        // A little slack: a key frame can start a moment after the time asked for.
        .find(|(s, e)| *s <= t + 0.3 && t < *e)
        .map_or(0.0, |(_, e)| e - t)
}

impl Feed {
    /// Plays `stream` in `media`. `failed` is told when it can't, with why.
    pub fn attach(
        media: &HtmlMediaElement,
        stream: Stream,
        failed: impl Fn(String) + 'static,
    ) -> Result<Feed, String> {
        if !can_play(&stream.mime) {
            return Err(format!("This web view can't play {}.", stream.mime));
        }
        let ms = MediaSource::new().map_err(|_| "Can't play here: no Media Source.")?;
        let object_url = web_sys::Url::create_object_url_with_source(&ms)
            .map_err(|_| "Can't play here: no address for the player.")?;
        let feed = Feed(Rc::new(Inner {
            media: media.clone(),
            ms,
            stream,
            object_url,
            sb: RefCell::new(None),
            run: Cell::new(0),
            abort: RefCell::new(None),
            on_open: RefCell::new(None),
            on_seek: RefCell::new(None),
            failed: Rc::new(failed),
        }));
        let weak = Rc::downgrade(&feed.0);
        let open = Closure::<dyn FnMut()>::new(move || {
            if let Some(i) = weak.upgrade() {
                Feed(i).opened();
            }
        });
        let _ = feed
            .0
            .ms
            .add_event_listener_with_callback("sourceopen", open.as_ref().unchecked_ref());
        *feed.0.on_open.borrow_mut() = Some(open);
        let weak = Rc::downgrade(&feed.0);
        let seek = Closure::<dyn FnMut()>::new(move || {
            if let Some(i) = weak.upgrade() {
                Feed(i).seeking();
            }
        });
        let _ = media.add_event_listener_with_callback("seeking", seek.as_ref().unchecked_ref());
        *feed.0.on_seek.borrow_mut() = Some(seek);
        media.set_src(&feed.0.object_url);
        Ok(feed)
    }

    fn opened(&self) {
        let i = &self.0;
        if i.sb.borrow().is_some() {
            return;
        }
        if i.stream.duration > 0.0 {
            i.ms.set_duration(i.stream.duration);
        }
        match i.ms.add_source_buffer(&i.stream.mime) {
            Ok(sb) => {
                *i.sb.borrow_mut() = Some(sb);
                self.start(0.0);
            }
            Err(_) => (i.failed)(format!("This web view can't play {}.", i.stream.mime)),
        }
    }

    fn seeking(&self) {
        let t = self.0.media.current_time();
        let Some(sb) = self.0.sb.borrow().clone() else {
            return;
        };
        if loaded_from(&sb, t) <= 0.0 {
            self.start(t);
        }
    }

    /// Reads the MP4 from `t` seconds on, in place of what was read before.
    fn start(&self, t: f64) {
        let run = self.0.run.get() + 1;
        self.0.run.set(run);
        if let Some(a) = self.0.abort.borrow_mut().take() {
            a.abort();
        }
        let me = self.clone();
        spawn_local(async move {
            if let Err(e) = me.read(run, t).await {
                if me.0.run.get() == run {
                    (me.0.failed)(e);
                }
            }
        });
    }

    fn current(&self, run: u32) -> bool {
        self.0.run.get() == run
    }

    async fn idle(sb: &SourceBuffer) {
        while sb.updating() {
            next_event(sb, "updateend").await;
        }
    }

    async fn read(&self, run: u32, t: f64) -> Result<(), String> {
        let i = &self.0;
        let Some(sb) = i.sb.borrow().clone() else {
            return Ok(());
        };
        let open = || i.ms.ready_state() == MediaSourceReadyState::Open;
        Self::idle(&sb).await;
        if !self.current(run) {
            return Ok(());
        }
        // What was read before goes: this starts somewhere else, with its own first part.
        if open() {
            let _ = sb.abort();
        }
        if sb.buffered().is_ok_and(|r| r.length() > 0) {
            let _ = sb.remove(0.0, f64::INFINITY);
            Self::idle(&sb).await;
        }

        let abort = web_sys::AbortController::new().map_err(|_| "Can't read the video.")?;
        let init = web_sys::RequestInit::new();
        init.set_signal(Some(&abort.signal()));
        *i.abort.borrow_mut() = Some(abort);
        let url = format!("{}?t={t:.3}", i.stream.url);
        let window = web_sys::window().ok_or("No window.")?;
        let r: web_sys::Response = match JsFuture::from(window.fetch_with_str_and_init(&url, &init))
            .await
        {
            Ok(r) => r.unchecked_into(),
            Err(_) if !self.current(run) => return Ok(()),
            Err(_) => return Err("Can't reach the player's server. Open the file again.".into()),
        };
        if !r.ok() {
            let why = match r.text() {
                Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()),
                Err(_) => None,
            };
            return Err(why.unwrap_or_else(|| format!("The player's server said {}.", r.status())));
        }
        let start = r
            .headers()
            .get("X-Start")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(t);
        Self::idle(&sb).await;
        if !self.current(run) {
            return Ok(());
        }
        sb.set_timestamp_offset(start);
        let Some(body) = r.body() else {
            return Err("ffmpeg sent nothing.".into());
        };
        let reader: web_sys::ReadableStreamDefaultReader = body.get_reader().unchecked_into();
        loop {
            if !self.current(run) {
                let _ = reader.cancel();
                return Ok(());
            }
            let got = match JsFuture::from(reader.read()).await {
                Ok(g) => g,
                Err(_) if !self.current(run) => return Ok(()),
                Err(_) => return Err("Reading from ffmpeg stopped.".into()),
            };
            let done = js_sys::Reflect::get(&got, &"done".into())
                .ok()
                .and_then(|d| d.as_bool())
                .unwrap_or(true);
            if done {
                break;
            }
            let Ok(chunk) = js_sys::Reflect::get(&got, &"value".into()) else {
                break;
            };
            let chunk: js_sys::Uint8Array = chunk.unchecked_into();
            // Enough ahead: wait, and ffmpeg waits with it.
            while self.current(run) && loaded_from(&sb, i.media.current_time()) > AHEAD {
                sleep(500).await;
            }
            if !self.current(run) {
                let _ = reader.cancel();
                return Ok(());
            }
            self.append(&sb, &chunk).await?;
        }
        if self.current(run) && open() {
            Self::idle(&sb).await;
            let _ = i.ms.end_of_stream();
        }
        Ok(())
    }

    /// Adds a piece, making room behind what's playing if the web view has none.
    async fn append(&self, sb: &SourceBuffer, chunk: &js_sys::Uint8Array) -> Result<(), String> {
        for _ in 0..20 {
            Self::idle(sb).await;
            match sb.append_buffer_with_array_buffer_view(chunk) {
                Ok(()) => {
                    Self::idle(sb).await;
                    return Ok(());
                }
                Err(e) => {
                    let quota = e
                        .dyn_ref::<web_sys::DomException>()
                        .is_some_and(|d| d.name() == "QuotaExceededError");
                    if !quota {
                        return Err(format!(
                            "The player turned down what ffmpeg made: {}",
                            JsValue::as_string(&e).unwrap_or_else(|| format!("{e:?}"))
                        ));
                    }
                    let behind = self.0.media.current_time() - BEHIND;
                    if behind > 0.0 {
                        let _ = sb.remove(0.0, behind);
                    }
                    sleep(500).await;
                }
            }
        }
        Err("The player has no room for more of the video.".into())
    }

    /// Stops reading and lets the player go.
    pub fn stop(&self) {
        let i = &self.0;
        i.run.set(i.run.get() + 1);
        if let Some(a) = i.abort.borrow_mut().take() {
            a.abort();
        }
        if let Some(c) = i.on_seek.borrow_mut().take() {
            let _ = i
                .media
                .remove_event_listener_with_callback("seeking", c.as_ref().unchecked_ref());
        }
        if let Some(c) = i.on_open.borrow_mut().take() {
            let _ =
                i.ms.remove_event_listener_with_callback("sourceopen", c.as_ref().unchecked_ref());
        }
        let _ = i.media.remove_attribute("src");
        i.media.load();
        let _ = web_sys::Url::revoke_object_url(&i.object_url);
    }
}
