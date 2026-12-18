//! Settings: the app's choices (`Prefs`, a GPUI global kept in `ferry.settings.json` with the rest
//! of `store`), the app's folders on the computer with how much they hold (ferry-core's
//! `settings`), and the keyboard shortcuts.

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::settings::{self, Folder};
use gpui::{div, prelude::*, px, App, Context, EventEmitter, Global, SharedString, Window};
use serde::{Deserialize, Serialize};

mod connections;
mod databases;
mod fonts;
mod keyboard;
mod records;
mod scripts;
mod search;
mod sidebar;
mod video;

/// The light or dark look: as the system, or always one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
}

/// The app's choices, as Settings > General has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub look: Look,
    /// The accent colour.
    #[serde(default)]
    pub accent: crate::theme::Accent,
    /// Lower rows and less room around things (`theme::size::compact`).
    #[serde(default)]
    pub compact: bool,
    /// The app's font ("": the system's) and the code editor's ("": `theme::MONO`).
    #[serde(default)]
    pub ui_font: String,
    #[serde(default)]
    pub code_font: String,
    /// The size of the app's words (most of them; the rest in step) and the code editor's, in
    /// points (`theme::size`).
    #[serde(default = "ui_size")]
    pub ui_size: f32,
    #[serde(default = "code_size")]
    pub code_size: f32,
    /// The panes come back at launch as they were left.
    #[serde(default = "yes")]
    pub restore: bool,
    /// New panes show hidden files.
    #[serde(default)]
    pub hidden: bool,
    /// Code in colour in the preview and the editor.
    #[serde(default = "yes")]
    pub colour: bool,
    /// The text preview wraps long lines.
    #[serde(default = "yes")]
    pub wrap_text: bool,
    /// The editor (the code view, a book's Raw content, scripts) wraps long lines.
    #[serde(default)]
    pub wrap_code: bool,
    /// The text preview numbers its lines.
    #[serde(default = "yes")]
    pub line_numbers: bool,
    /// Each save from the editor is kept in the file's local history (`ferry_core::local_history`).
    #[serde(default = "yes")]
    pub local_history: bool,
    /// Changes (a patch, a save against the text now) shown side by side rather than unified.
    #[serde(default)]
    pub diff_split: bool,
    /// PDFs drawn light on dark.
    #[serde(default)]
    pub pdf_night: bool,
    /// Copies are read back and compared with the original.
    #[serde(default)]
    pub verify: bool,
    /// A big file copied between two servers passes from one to the other as it's read, rather
    /// than through a file on this computer.
    #[serde(default)]
    pub stream_copies: bool,
    /// A server copied to fetches the file from the other itself, where it can.
    #[serde(default)]
    pub direct_copies: bool,
    /// Phones are connected when they're plugged in.
    #[serde(default = "yes")]
    pub auto_connect: bool,
    /// Phones' and servers' pictures get thumbnails (each is read whole from the device).
    #[serde(default = "yes")]
    pub phone_thumbs: bool,
    /// How Import photos last made folders by date (`import::PATTERNS`).
    #[serde(default = "by_month")]
    pub import_pattern: String,
    /// A phone's photos are imported into Pictures as it connects (Import photos, by
    /// `import_pattern`; ones imported before are left out).
    #[serde(default)]
    pub auto_import: bool,
    /// Folders (and .lua files) scripts are taken from besides the scripts folder, as app paths.
    #[serde(default)]
    pub script_places: Vec<String>,
    /// Keys given to commands in Settings > Keyboard: command id (`keys::COMMANDS`) → key.
    #[serde(default)]
    pub keys: std::collections::BTreeMap<String, String>,
    /// Further keys for a command besides that one (Settings > Keyboard's Add key): command id →
    /// keys.
    #[serde(default)]
    pub more_keys: std::collections::BTreeMap<String, Vec<String>>,
    /// Where a command's keys work, changed in Settings > Keyboard: command id → its `when`
    /// (GPUI's key context expression), for all of its keys.
    #[serde(default)]
    pub key_context: std::collections::BTreeMap<String, String>,
    /// Settings > Keyboard's Keys and When columns' widths, once dragged.
    #[serde(default)]
    pub key_cols: Option<[f32; 2]>,
    /// Database connections used before (their passwords aren't here).
    #[serde(default)]
    pub db_conns: Vec<crate::db::connect::Saved>,
    /// New connections' passwords go in Ferry's own file, not the system's keychain. Each
    /// connection's form can say otherwise.
    #[serde(default = "yes")]
    pub secrets_in_ferry: bool,
    /// The sidebar's width and the preview's, as last dragged (px).
    #[serde(default = "sidebar_w")]
    pub sidebar_w: f32,
    #[serde(default = "preview_w")]
    pub preview_w: f32,
    /// The Editor view's tree's width, as last dragged (px).
    #[serde(default = "tree_w")]
    pub tree_w: f32,
    /// The list's columns hidden from the header's menu: "kind", "date", "size".
    #[serde(default)]
    pub hide_cols: std::collections::BTreeSet<String>,
    /// The sidebar's sections in the order dragged to (keys of `app::SECTIONS`), those hidden
    /// from its menu, and those folded away under their heading.
    #[serde(default)]
    pub side_order: Vec<String>,
    #[serde(default)]
    pub side_hidden: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub side_folded: std::collections::BTreeSet<String>,
    /// The rows of sidebar sections put in order by dragging, by section (`SideList::rows_key`):
    /// keys of the rows, first to last.
    #[serde(default)]
    pub side_rows: std::collections::BTreeMap<String, Vec<String>>,
    /// The sidebar opens the folders the active pane is in (Show the current folder).
    #[serde(default)]
    pub follow_folder: bool,
    /// The computer's usual folders (Desktop, Documents…) were put in Favourites, once: taken
    /// out, they stay out.
    #[serde(default)]
    pub usual_favs: bool,
    /// The list's columns after the name, in the order dragged to ("kind", "date", "size"),
    /// and the widths dragged on their left edges.
    #[serde(default)]
    pub list_cols: Vec<String>,
    /// The languages of the subtitles the player shows first ("en, vi"; `subs::pref_langs`).
    #[serde(default)]
    pub sub_langs: String,
    /// How subtitles look (`player::SubStyle`): their size in percent of the player's own,
    /// their colour ("" white, "yellow"), and how dark the box behind them is, in percent (0:
    /// no box, the words edged in black).
    #[serde(default = "hundred")]
    pub sub_size: u32,
    #[serde(default)]
    pub sub_color: String,
    #[serde(default = "seventy")]
    pub sub_box: u32,
    /// Holding the picture, → or L plays faster; off, → and L only skip on.
    #[serde(default = "yes")]
    pub hold_play: bool,
    /// The speed the player plays at while held (`player::HOLD_SPEEDS`).
    #[serde(default = "two")]
    pub hold_speed: f64,
    /// The player's controls turn with a video turned on its side (along its bottom edge).
    #[serde(default)]
    pub turn_controls: bool,
    /// A video or sound selected plays in the preview at once, rather than waiting for Play.
    #[serde(default)]
    pub preview_plays: bool,
    /// The scripts folder picked in Settings > Scripts (an app path); empty: the app's own.
    #[serde(default)]
    pub script_folder: String,
    /// Scripts' shortcuts: a script's app path → its key, as `KeyBinding` takes it.
    #[serde(default)]
    pub script_keys: std::collections::BTreeMap<String, String>,
    /// The parts dragged to another size, by their key (`split::Part`): px, or a share.
    #[serde(default)]
    pub sizes: std::collections::BTreeMap<String, f32>,
    /// How the preview fits a picture: "whole", "width" or "actual" (`preview::pictures::PicFit`).
    #[serde(default)]
    pub pic_fit: String,
    /// Full screen, what's behind a picture: "black" (or empty), "grey", "white" or "checker".
    #[serde(default)]
    pub pic_bg: String,
    /// The zoom and place in a picture stay when going to the next one.
    #[serde(default)]
    pub pic_keep_view: bool,
    /// The slideshow's seconds a picture (0: the default, 4), and whether it goes in any order.
    #[serde(default)]
    pub slide_secs: u32,
    #[serde(default)]
    pub slide_shuffle: bool,
}

fn sidebar_w() -> f32 {
    crate::theme::size::SIDEBAR
}

fn preview_w() -> f32 {
    crate::theme::size::PREVIEW
}

fn tree_w() -> f32 {
    220.
}

/// A width dragged to, kept where the part stays usable: the sidebar from 160 to 480 px, the
/// preview from 220 px to all but 240 px of the space it shares with the files.
pub fn sidebar_width(w: f32) -> f32 {
    w.clamp(160., 480.)
}

pub fn preview_width(w: f32, room: f32) -> f32 {
    w.min(room - 240.).max(220.)
}

/// The Editor view's tree: from 140 px to all but 300 px of the pane.
pub fn tree_width(w: f32, room: f32) -> f32 {
    w.min(room - 300.).max(140.)
}

fn by_month() -> String {
    "y/m".into()
}

fn two() -> f64 {
    2.0
}

fn hundred() -> u32 {
    100
}

fn seventy() -> u32 {
    70
}

fn yes() -> bool {
    true
}

fn ui_size() -> f32 {
    crate::theme::size::UI_TEXT.1
}

fn code_size() -> f32 {
    crate::theme::size::CODE_TEXT.1
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            look: Look::System,
            accent: Default::default(),
            compact: false,
            ui_font: String::new(),
            code_font: String::new(),
            ui_size: ui_size(),
            code_size: code_size(),
            restore: true,
            hidden: false,
            colour: true,
            wrap_text: true,
            wrap_code: false,
            line_numbers: true,
            local_history: true,
            diff_split: false,
            pdf_night: false,
            verify: false,
            stream_copies: false,
            direct_copies: false,
            auto_connect: true,
            phone_thumbs: true,
            import_pattern: by_month(),
            auto_import: false,
            script_places: vec![],
            keys: Default::default(),
            more_keys: Default::default(),
            key_context: Default::default(),
            key_cols: None,
            db_conns: vec![],
            secrets_in_ferry: true,
            sidebar_w: sidebar_w(),
            preview_w: preview_w(),
            tree_w: tree_w(),
            hide_cols: Default::default(),
            side_order: vec![],
            side_hidden: Default::default(),
            side_folded: Default::default(),
            side_rows: Default::default(),
            follow_folder: false,
            usual_favs: false,
            list_cols: vec![],
            sub_langs: String::new(),
            sub_size: hundred(),
            sub_color: String::new(),
            sub_box: seventy(),
            hold_play: true,
            hold_speed: two(),
            turn_controls: false,
            preview_plays: false,
            script_folder: String::new(),
            script_keys: Default::default(),
            sizes: Default::default(),
            pic_fit: String::new(),
            pic_bg: String::new(),
            pic_keep_view: false,
            slide_secs: 0,
            slide_shuffle: false,
        }
    }
}

impl Global for Prefs {}

/// The choices made, as a copy: to change and `set_global` again. To only read them (render
/// paths, key handlers), `prefs_ref` doesn't copy.
pub fn prefs(cx: &App) -> Prefs {
    prefs_ref(cx).clone()
}

/// The choices made, borrowed.
pub fn prefs_ref(cx: &App) -> &Prefs {
    static NONE: std::sync::OnceLock<Prefs> = std::sync::OnceLock::new();
    cx.try_global::<Prefs>()
        .unwrap_or_else(|| NONE.get_or_init(Prefs::default))
}

/// A tab Settings is opened at from elsewhere: the keyboard shortcuts (?), Scripts (the gear
/// by the developer panel's Scripts), or Backups and History (the activity bar's buttons).
#[derive(Clone, Copy, PartialEq)]
pub enum SettingsAt {
    Keys,
    Scripts,
    Backups,
    History,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    General,
    Search,
    Connections,
    Files,
    Media,
    Keys,
    Scripts,
    Databases,
    Backups,
    History,
}

impl SettingsView {
    /// Shows one of the app's folders (`settings::app_folder`) in the active pane, made if it
    /// isn't there yet.
    pub(crate) fn show_folder(&mut self, which: &str, cx: &mut Context<Self>) {
        match settings::made_folder(which) {
            Ok(path) => cx.emit(SettingsEvent::ShowFolder(path)),
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
            }
        }
    }
}

pub enum SettingsEvent {
    /// A choice changed: it's applied and kept.
    Changed(Box<Prefs>),
    Close,
    /// Open this file of the computer's in the editor (a script, the guide).
    Edit(String),
    /// Settings > Connections asks for the form: for connection `id`, or a new one from what's
    /// typed (`Conn::from_address`).
    EditServer(Option<String>, Option<String>),
    RemoveServer(String),
    /// Show this folder of the computer's (an app path) in the active pane.
    ShowFolder(String),
    /// A backup went back to this folder on `src`: panes showing it list it again.
    Restored {
        src: String,
        dir: String,
    },
    /// Undo the action at this place in the app's list (Settings > History).
    Undo(usize),
}

/// A connection as Settings > Connections lists it: the app's server list and how each is.
pub struct ServerRow {
    pub conn: ferry_core::servers::conns::Conn,
    pub on: bool,
    pub status: String,
    pub bad: bool,
}

/// Where Settings reads the connections from: the app's own list.
pub type Servers = std::rc::Rc<dyn Fn(&App) -> Vec<ServerRow>>;

pub struct SettingsView {
    focus: gpui::FocusHandle,
    tab: Tab,
    folders: Vec<(String, Folder)>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    search: search::Search,
    /// The path or key context under the pointer, drawn in the accent colour.
    hot: crate::widgets::Hot,
    keyboard: keyboard::Keyboard,
    /// The Video tab's field for the subtitle languages.
    langs: Option<(
        gpui::Entity<crate::text_field::TextField>,
        gpui::Subscription,
    )>,
    scripts: scripts::Scripts,
    servers: Servers,
    conns: connections::Conns,
    drivers: databases::Drivers,
    /// Settings > Backups' list (made when the tab is opened) and what it needs.
    backups: Option<(
        gpui::Entity<crate::backups::BackupsView>,
        gpui::Subscription,
    )>,
    state: Option<std::sync::Arc<ferry_core::state::AppState>>,
    history: records::History,
    fonts: fonts::Fonts,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl gpui::Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = SettingsView {
            focus: cx.focus_handle(),
            tab: Tab::General,
            folders: vec![],
            note: None,
            teller: Default::default(),
            search: Default::default(),
            hot: Default::default(),
            keyboard: Default::default(),
            langs: None,
            scripts: Default::default(),
            servers: std::rc::Rc::new(|_| vec![]),
            conns: Default::default(),
            drivers: Default::default(),
            backups: None,
            state: None,
            history: std::rc::Rc::new(|_| vec![]),
            fonts: Default::default(),
        };
        this.load_folders(cx);
        this.size_fields(cx);
        this
    }

    /// Gives Settings > Connections the app's connections.
    pub fn with_servers(&mut self, f: Servers) {
        self.servers = f;
    }

    /// Opens at `at`'s tab.
    pub fn show_at(&mut self, at: SettingsAt, cx: &mut Context<Self>) {
        self.note = None;
        match at {
            SettingsAt::Keys => {
                self.tab = Tab::Keys;
                self.keyboard.focus_query = true;
            }
            SettingsAt::Scripts => {
                self.tab = Tab::Scripts;
                self.load_scripts(cx);
            }
            SettingsAt::Backups => {
                self.tab = Tab::Backups;
                self.load_backups(cx);
            }
            SettingsAt::History => self.tab = Tab::History,
        }
    }

    /// The tab shown, when it's one the activity bar has a button for.
    pub fn at(&self) -> Option<SettingsAt> {
        match self.tab {
            Tab::Backups => Some(SettingsAt::Backups),
            Tab::History => Some(SettingsAt::History),
            _ => None,
        }
    }

    fn load_folders(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let f = cx
                .background_executor()
                .spawn(async { settings::folders() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.folders = f;
                cx.notify();
            });
        })
        .detach();
    }

    fn set(&mut self, f: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        let mut p = prefs(cx);
        f(&mut p);
        cx.set_global(p.clone());
        cx.emit(SettingsEvent::Changed(Box::new(p)));
        cx.notify();
    }

    fn clear(&mut self, which: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let w = which.clone();
            let done = cx
                .background_executor()
                .spawn(async move { settings::clear_cache(&w) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match done {
                    Ok(()) => ("Cleared.".into(), false),
                    Err(e) => (e, true),
                });
                this.load_folders(cx);
            });
        })
        .detach();
    }

    fn general(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let p = prefs(cx);
        let check = |id: &'static str,
                     on: bool,
                     words: &'static str,
                     flip: fn(&mut Prefs),
                     cx: &mut Context<Self>| check(id, on, words, flip, cx);
        let look = |l: Look, words: &'static str, cx: &mut Context<Self>| {
            let on = p.look == l;
            div()
                .id(words)
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(crate::theme::size::r6())
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.selected))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.set(move |p| p.look = l, cx)))
        };
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(t.muted).child("Appearance"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(look(
                        Look::System,
                        if cfg!(target_os = "macos") {
                            "As the Mac"
                        } else {
                            "As the system"
                        },
                        cx,
                    ))
                    .child(look(Look::Light, "Light", cx))
                    .child(look(Look::Dark, "Dark", cx)),
            )
            .child(div().pt_2().text_color(t.muted).child("Accent colour"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .children(crate::theme::Accent::ALL.map(|a| {
                        let on = p.accent == a;
                        div()
                            .id(a.name())
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(a.swatch(t.dark))
                            .border_2()
                            .border_color(if on { t.text } else { t.overlay })
                            .text_color(t.on_accent)
                            .tooltip(move |_, cx| crate::widgets::Tip::view(a.name().into(), cx))
                            .when(on, |d| d.child("✓"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set(move |p| p.accent = a, cx);
                                crate::app_icon::show(a);
                            }))
                    })),
            )
            .child(div().pt_2().text_color(t.muted).child("Fonts"))
            .child(self.font_rows(cx))
            .child(div().pt_2().text_color(t.muted).child("View"))
            .child(check(
                "p-compact",
                p.compact,
                "Compact: lower rows and less room around the panes",
                |p| p.compact = !p.compact,
                cx,
            ))
            .child(div().pt_2().text_color(t.muted).child("General"))
            .child(check(
                "p-restore",
                p.restore,
                "Bring back the panes at launch",
                |p| p.restore = !p.restore,
                cx,
            ))
            .child(check(
                "p-hidden",
                p.hidden,
                "Show hidden files (names starting with a dot)",
                |p| p.hidden = !p.hidden,
                cx,
            ))
            .child(check(
                "p-colour",
                p.colour,
                "Colour code in the preview and the editor",
                |p| p.colour = !p.colour,
                cx,
            ))
            .child(check(
                "p-local-history",
                p.local_history,
                "Keep each save from the editor in the file's local history",
                |p| p.local_history = !p.local_history,
                cx,
            ))
            .child(div().pt_2().text_color(t.muted).child("Copies"))
            .child(check(
                "p-verify",
                p.verify,
                "Check copies by reading them back",
                |p| p.verify = !p.verify,
                cx,
            ))
            .child(
                check(
                    "p-stream-copies",
                    p.stream_copies,
                    "Between servers, pass big files straight through",
                    |p| p.stream_copies = !p.stream_copies,
                    cx,
                )
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "A file goes from one server to the other as it's read, without a \
                         temporary file on this computer: faster, and no room needed here. If \
                         the connection drops, the file is copied again from the start."
                            .into(),
                        cx,
                    )
                }),
            )
            .child(
                check(
                    "p-direct-copies",
                    p.direct_copies,
                    "Let a server fetch files from another server itself",
                    |p| p.direct_copies = !p.direct_copies,
                    cx,
                )
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "Two S3 buckets on one account copy on the server. Two Ferry servers \
                         signed in with a token: the one copied to reads from the other, and gets \
                         its token and certificate for that copy. Otherwise, or with an older \
                         Ferry server, the copy goes through this computer."
                            .into(),
                        cx,
                    )
                }),
            )
            .child(div().pt_2().text_color(t.muted).child("Phones"))
            .child(
                check(
                    "p-auto",
                    p.auto_connect,
                    "Connect phones when they're plugged in (adb if allowed, else MTP)",
                    |p| p.auto_connect = !p.auto_connect,
                    cx,
                )
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "One that doesn't connect (locked, or not allowing this computer yet) is \
                     tried again, after 2 seconds, then twice as long each time up to 2 \
                     minutes, until it's unplugged. One you disconnect stays so until it's \
                     plugged in again."
                            .into(),
                        cx,
                    )
                }),
            )
            .child(
                check(
                    "p-auto-import",
                    p.auto_import,
                    "Import a phone's photos into Pictures when it connects",
                    |p| p.auto_import = !p.auto_import,
                    cx,
                )
                .tooltip(|_, cx| {
                    crate::widgets::Tip::view(
                        "Its camera folders (DCIM) are copied into folders by date, as Import \
                         photos last made them. Ones imported before are left out, and nothing \
                         is removed from the phone."
                            .into(),
                        cx,
                    )
                }),
            )
            .child(check(
                "p-thumbs",
                p.phone_thumbs,
                "Thumbnails of phone files",
                |p| p.phone_thumbs = !p.phone_thumbs,
                cx,
            ))
            .child(div().pt_2().text_color(t.muted).child("Sidebar"))
            .child(self.sidebar_part(cx))
            .into_any_element()
    }

    fn files(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let mut list = div().p_4().flex().flex_col().gap_3();
        for (which, name, what) in settings::FOLDERS {
            let f = self
                .folders
                .iter()
                .find(|(w, _)| w == which)
                .map(|(_, f)| f);
            let size = f
                .map(|f| format!("{} files, {}", f.files, crate::folder::human_size(f.bytes)))
                .unwrap_or_else(|| "…".into());
            let path = f
                .map(|f| ferry_core::platform::shown(&f.path))
                .unwrap_or_default();
            let (row_w, open_w, clear_w) =
                (which.to_string(), which.to_string(), which.to_string());
            let group = SharedString::from(format!("folder-row-{which}"));
            let path_id = gpui::ElementId::from(SharedString::from(format!("folder-path-{which}")));
            list = list.child(
                div()
                    .id(SharedString::from(format!("folder-{which}")))
                    .group(group.clone())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .rounded(crate::theme::size::r8())
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .tooltip(|_, cx| crate::widgets::Tip::view("Show in Ferry".into(), cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_folder(&row_w, cx)))
                    .child(icon(Icon::Folder, t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(format!("{name}: {size}"))
                            .child(div().text_xs().text_color(t.muted).child(what))
                            // The row shows the folder too; the path alone turns the accent colour.
                            .child(
                                div()
                                    .id(path_id.clone())
                                    .text_xs()
                                    .text_color(if self.hot.is(&path_id) {
                                        t.accent
                                    } else {
                                        t.muted
                                    })
                                    .truncate()
                                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                        this.hover(path_id.clone(), *on, cx)
                                    }))
                                    .child(SharedString::from(path)),
                            ),
                    )
                    // Shown while the pointer is over the row: Clear (where the folder is a
                    // cache), then Show in Ferry at the end, so it lines up on every row.
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .when(matches!(which, "thumbs" | "opened" | "history"), |d| {
                                d.child(crate::widgets::danger_icon_button(
                                    SharedString::from(format!("clear-{which}")),
                                    Icon::Clear,
                                    "Clear",
                                    true,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        this.clear(clear_w.clone(), cx)
                                    }),
                                ))
                            })
                            .child(icon_button(
                                SharedString::from(format!("open-{which}")),
                                Icon::Folder,
                                "Show in Ferry",
                                true,
                                t,
                                cx.listener(move |this, _, _, cx| this.show_folder(&open_w, cx)),
                            )),
                    ),
            );
        }
        list.into_any_element()
    }
}

/// A path of the computer's (an app path), written as the computer writes it ("C:\Users\me" on
/// Windows), that shows its folder in Ferry when clicked (for a file, the folder it's in), in the
/// accent colour under the pointer. Its click isn't the click of the row it's in.
impl SettingsView {
    fn path_link(
        &self,
        id: impl Into<gpui::ElementId>,
        path: &str,
        file: bool,
        cx: &mut Context<SettingsView>,
    ) -> gpui::Div {
        let id: gpui::ElementId = id.into();
        let hot = self.hot.is(&id);
        path_link_drawn(id, hot, path, file, cx)
    }

    /// Follows the pointer onto and off `id`.
    fn hover(&mut self, id: gpui::ElementId, on: bool, cx: &mut Context<Self>) {
        if self.hot.follow(id, on) {
            cx.notify();
        }
    }
}

fn path_link_drawn(
    id: gpui::ElementId,
    hot: bool,
    path: &str,
    file: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let t = theme(cx);
    let folder = if file {
        ferry_core::device::dirname(path)
    } else {
        path.to_string()
    };
    // The row's click is kept out from around the link, as `row_buttons` does in the sidebar.
    div()
        .flex()
        .min_w_0()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(id.clone())
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .when(hot, |d| d.text_color(t.accent))
                .on_hover(
                    cx.listener(move |this, on: &bool, _, cx| this.hover(id.clone(), *on, cx)),
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(SettingsEvent::ShowFolder(folder.clone()))
                }))
                .child(ferry_core::platform::shown(path)),
        )
}

/// A choice that's on or off: a box and its words, flipped by a click.
fn check(
    id: impl Into<gpui::ElementId>,
    on: bool,
    words: impl Into<SharedString>,
    flip: impl Fn(&mut Prefs) + 'static,
    cx: &mut Context<SettingsView>,
) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    let flip = std::rc::Rc::new(flip);
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(crate::theme::size::r2())
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.accent).text_color(t.on_accent).child("✓")),
        )
        .child(words.into())
        .on_click(cx.listener(move |this, _, _, cx| {
            let flip = flip.clone();
            this.set(move |p| flip(p), cx)
        }))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, place) = (cx.entity_id(), "Settings".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        let t = theme(cx);
        let shown = self.tab;
        let tab = move |id: Tab, words: &'static str, cx: &mut Context<Self>| {
            let on = shown == id;
            div()
                .id(words)
                .px_3()
                .h(px(30.))
                .flex()
                .items_center()
                .rounded(crate::theme::size::r8())
                .when(on, |d| d.bg(t.selected))
                .when(!on, |d| {
                    d.text_color(t.muted)
                        .hover(|s| s.bg(t.hover).text_color(t.text))
                })
                .child(words)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.tab = id;
                    this.note = None;
                    if id == Tab::Search {
                        this.load_search(cx);
                    }
                    if id == Tab::Media {
                        this.load_video(cx);
                    }
                    this.stop_script_key();
                    if id == Tab::Databases {
                        this.load_drivers(cx);
                    }
                    if id == Tab::Connections {
                        this.load_conns(window, cx);
                    }
                    if id == Tab::Scripts {
                        this.load_scripts(cx);
                    }
                    if id == Tab::Backups {
                        this.load_backups(cx);
                    }
                    cx.notify();
                }))
        };
        let body = match self.tab {
            Tab::General => self.general(cx),
            Tab::Files => self.files(cx),
            Tab::Search => self.search_tab(cx),
            Tab::Media => self.video_tab(cx),
            Tab::Keys => {
                let body = self.keys(cx);
                self.focus_key_query(window, cx);
                body
            }
            Tab::Connections => self.conns_tab(cx),
            Tab::Scripts => self.scripts_tab(cx),
            Tab::Databases => self.drivers_tab(cx),
            Tab::Backups => self.backups_tab(cx),
            Tab::History => self.history_tab(cx),
        };
        // A dialog over the window (the layer is `Ferry`'s): a header, the sections on the left
        // and the chosen one's settings on the right, scrolling inside.
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && ev.keystroke.modifiers.number_of_modifiers() == 0
                {
                    cx.emit(SettingsEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .w(px(960.))
            .h(px(680.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.overlay)
            .text_color(t.text)
            .rounded(crate::theme::size::r12())
            .border_1()
            .border_color(t.line)
            .shadow(t.dialog())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Settings, t.muted))
                    .child(div().text_base().child("Settings"))
                    .child(div().flex_1())
                    .child(icon_button(
                        "settings-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .w(px(168.))
                            .flex_none()
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .bg(t.side)
                            .border_r_1()
                            .border_color(t.line)
                            .child(tab(Tab::General, "General", cx))
                            .child(tab(Tab::Search, "Search", cx))
                            .child(tab(Tab::Connections, "Connections", cx))
                            .child(tab(Tab::Files, "Files", cx))
                            .child(tab(Tab::Media, "Media", cx))
                            .child(tab(Tab::Keys, "Keyboard", cx))
                            .child(tab(Tab::Scripts, "Scripts", cx))
                            .child(tab(Tab::Databases, "Databases", cx))
                            .child(tab(Tab::Backups, "Backups", cx))
                            .child(tab(Tab::History, "History", cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .map(|d| {
                                if matches!(self.tab, Tab::Keys | Tab::Backups) {
                                    // Its own list scrolls, under a box that stays.
                                    d.child(div().flex_1().min_h_0().child(body))
                                } else {
                                    d.child(
                                        div()
                                            .id("settings-body")
                                            .flex_1()
                                            .overflow_y_scroll()
                                            .child(body)
                                            .scrollbars(),
                                    )
                                }
                            })
                            // Beside the page, not in it: in a page scrolled down GPUI moves
                            // what's drawn over everything up by as much.
                            .children((self.tab == Tab::Keys).then(|| self.key_menu(cx)).flatten())
                            .children(
                                (self.tab == Tab::General)
                                    .then(|| self.font_menu(cx))
                                    .flatten(),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragged_widths_stay_usable() {
        assert_eq!(sidebar_width(40.), 160.);
        assert_eq!(sidebar_width(300.), 300.);
        assert_eq!(sidebar_width(2000.), 480.);
        assert_eq!(preview_width(500., 1200.), 500.);
        assert_eq!(preview_width(1100., 1200.), 960.);
        assert_eq!(preview_width(50., 1200.), 220.);
        // A pane narrower than both: the preview keeps its least.
        assert_eq!(preview_width(300., 400.), 220.);
        assert_eq!(tree_width(90., 1000.), 140.);
        assert_eq!(tree_width(400., 1000.), 400.);
        assert_eq!(tree_width(900., 1000.), 700.);
    }

    #[test]
    fn older_settings_get_the_first_widths() {
        let p: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p.sidebar_w, crate::theme::size::SIDEBAR);
        assert_eq!(p.preview_w, crate::theme::size::PREVIEW);
        assert_eq!(p.tree_w, 220.);
        assert_eq!(p.accent, crate::theme::Accent::Blue);
    }
}
