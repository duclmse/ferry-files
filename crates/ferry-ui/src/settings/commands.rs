//! What Settings does, offered in the command palette (⇧⌘P) too: each page, each choice that's on
//! or off, and each button that isn't about one row of a list. A command opens Settings at its
//! page and does what the page's own control does there, so its question, note or field shows.
//! The pages and the palette read the choices from the same lists, so they say the same.

use super::fonts::Which;
use super::*;
use ferry_core::fsd_service::FsdSettings;

/// A choice that's on or off: its id on the page, its words, and how to read and flip it.
pub(super) struct Flag<T> {
    pub id: &'static str,
    pub words: &'static str,
    pub on: fn(&T) -> bool,
    pub flip: fn(&mut T),
}

macro_rules! flag {
    ($id:literal, $words:literal, $($field:ident).+) => {
        Flag {
            id: $id,
            words: $words,
            on: |p| p.$($field).+,
            flip: |p| p.$($field).+ = !p.$($field).+,
        }
    };
}

/// The app's choices that are on or off, and the page each is on.
pub(super) const PREF_FLAGS: &[(Tab, Flag<Prefs>)] = &[
    (
        Tab::General,
        flag!(
            "p-title-tabs",
            "Tabs in the window's title bar (from the next launch)",
            title_tabs
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-compact",
            "Compact: lower rows and less room around the panes",
            compact
        ),
    ),
    (
        Tab::General,
        flag!("p-restore", "Bring back the panes at launch", restore),
    ),
    (
        Tab::General,
        flag!(
            "p-hidden",
            "Show hidden files (names starting with a dot)",
            hidden
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-colour",
            "Colour code in the preview and the editor",
            colour
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-local-history",
            "Keep each save from the editor in the file's local history",
            local_history
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-blame",
            "In the editor's status bar, say who last changed the line (git blame)",
            blame
        ),
    ),
    (
        Tab::General,
        flag!("p-verify", "Check copies by reading them back", verify),
    ),
    (
        Tab::General,
        flag!(
            "p-stream-copies",
            "Between servers, pass big files straight through",
            stream_copies
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-direct-copies",
            "Let a server fetch files from another server itself",
            direct_copies
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-auto",
            "Connect phones when they're plugged in (adb if allowed, else MTP)",
            auto_connect
        ),
    ),
    (
        Tab::General,
        flag!(
            "p-auto-import",
            "Import a phone's photos into Pictures when it connects",
            auto_import
        ),
    ),
    (
        Tab::General,
        flag!("p-thumbs", "Thumbnails of phone files", phone_thumbs),
    ),
    (
        Tab::General,
        flag!(
            "side-follow",
            "Show the current folder in the sidebar",
            follow_folder
        ),
    ),
    (
        Tab::Media,
        flag!(
            "preview-plays",
            "Play in the preview when selected",
            preview_plays
        ),
    ),
    (
        Tab::Media,
        flag!(
            "turn-controls",
            "Turn the controls with the video",
            turn_controls
        ),
    ),
    (Tab::Media, flag!("hold-play", "Hold to play at", hold_play)),
];

/// Ferry Service's choices that are on or off (Settings > Search).
pub(super) const FSD_FLAGS: &[Flag<FsdSettings>] = &[
    flag!("fsd-hidden", "Leave out hidden files and folders", hidden),
    flag!(
        "fsd-text",
        "Find the words inside text files (reads them)",
        text
    ),
    flag!(
        "fsd-tidy",
        "Tidy the index once a day: drop what's left out or no longer in these folders",
        tidy
    ),
    flag!(
        "fsd-disks",
        "Index this computer's whole startup disk",
        disks
    ),
    flag!(
        "fsd-new-disks",
        "Index other disks when they're connected",
        new_disks
    ),
    flag!(
        "fsd-unplugged",
        "Keep the files of an unplugged disk that is inside one of these folders",
        keep_unplugged
    ),
    flag!("fsd-http", "Answer over HTTP", http.on),
    flag!(
        "fsd-http-network",
        "Let other devices on the network reach it",
        http.network
    ),
    flag!("fsd-http-downloads", "Allow file downloads", http.downloads),
    flag!(
        "fsd-http-login",
        "This computer's user names and passwords (only from this computer)",
        http.os_login
    ),
    flag!(
        "fsd-http-all",
        "Sign in to search and read files too, not only to change them",
        http.sign_in_for_all
    ),
];

/// One of the app's choices, by its id. A page names only ids listed here, which
/// `every_flag_the_pages_name_is_listed` checks.
pub(super) fn pref_flag(id: &str) -> &'static Flag<Prefs> {
    PREF_FLAGS
        .iter()
        .map(|(_, f)| f)
        .find(|f| f.id == id)
        .unwrap_or(&PREF_FLAGS[0].1)
}

pub(super) fn fsd_flag(id: &str) -> &'static Flag<FsdSettings> {
    FSD_FLAGS
        .iter()
        .find(|f| f.id == id)
        .unwrap_or(&FSD_FLAGS[0])
}

/// Whether this computer has a use for the choice `id`: on Windows a disk has a letter of its
/// own, never a place inside another folder indexed; elsewhere than on the Mac, a window without
/// the system's title bar has none of its buttons.
pub(super) fn has_use(id: &str) -> bool {
    match id {
        "fsd-unplugged" => !cfg!(windows),
        "p-title-tabs" => cfg!(target_os = "macos"),
        _ => true,
    }
}

/// What a Settings command does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SettingsDo {
    Page(Tab),
    Look(Look),
    Accent(crate::theme::Accent),
    Layout(Layout),
    Pref(&'static str),
    FontSize(Which, f32),
    HoldSpeed(f64),
    SubSize(u32),
    SubColor(&'static str),
    SubBox(u32),
    ResetSidebar,
    /// Ferry as the app the computer opens folders with, or not.
    DefaultBrowser(bool),
    /// Install (or install again), restart, remove or reindex Ferry Service.
    Service(&'static str),
    Tidy,
    FsdFlag(&'static str),
    FsdLogs,
    FsdInfo,
    FsdAllow,
    FsdAsk,
    AddIndexFolder,
    AddLists,
    ServeFolder,
    StopServing,
    OpenWebPage,
    /// Make a token, or replace the one there is.
    NewToken,
    RemoveToken,
    SetAccount,
    RemoveAccount,
    NewConnection,
    ShowFolder(&'static str),
    Clear(&'static str),
    ResetKeys,
    NewScript,
    AddScripts,
    AddScriptFolder,
    UseScriptFolder,
    UseAppScriptFolder,
    ShowScriptFolder,
    FindScripts,
    ScriptGuide,
    /// Every rule held off, or let run again.
    RulesOff(bool),
    /// The computer's rules, from Ferry Service run for every user, as an administrator.
    ComputerRules,
    ShowDrivers,
    FindDrivers,
    /// Find similar pictures' AI model: use, download or remove it.
    UseModel(ferry_core::similar::Model),
    GetModel(ferry_core::similar::Model),
    RemoveModel(ferry_core::similar::Model),
}

impl SettingsDo {
    /// The page it's done on.
    fn page(self) -> Tab {
        use SettingsDo::*;
        match self {
            Page(t) => t,
            Pref(id) => PREF_FLAGS
                .iter()
                .find(|(_, f)| f.id == id)
                .map_or(Tab::General, |(t, _)| *t),
            Look(_) | Accent(_) | Layout(_) | FontSize(..) | ResetSidebar | DefaultBrowser(_) => {
                Tab::General
            }
            HoldSpeed(_) | SubSize(_) | SubColor(_) | SubBox(_) | UseModel(_) | GetModel(_)
            | RemoveModel(_) => Tab::Media,
            Service(_) | Tidy | FsdFlag(_) | FsdLogs | FsdInfo | FsdAllow | FsdAsk
            | AddIndexFolder | AddLists | ServeFolder | StopServing | OpenWebPage | NewToken
            | RemoveToken | SetAccount | RemoveAccount => Tab::Search,
            NewConnection => Tab::Connections,
            ShowDrivers | FindDrivers => Tab::Databases,
            ShowFolder(_) | Clear(_) => Tab::Files,
            ResetKeys => Tab::Keys,
            NewScript | AddScripts | AddScriptFolder | UseScriptFolder | UseAppScriptFolder
            | ShowScriptFolder | FindScripts | ScriptGuide | RulesOff(_) | ComputerRules => {
                Tab::Scripts
            }
        }
    }
}

/// A page's name, as its tab says, and the palette's group for its commands.
pub(super) fn page_name(t: Tab) -> (&'static str, &'static str) {
    match t {
        Tab::General => ("General", "Settings: General"),
        Tab::Search => ("Search", "Settings: Search"),
        Tab::Connections => ("Connections", "Settings: Connections"),
        Tab::Files => ("Files", "Settings: Files"),
        Tab::Media => ("Media", "Settings: Media"),
        Tab::Keys => ("Keyboard", "Settings: Keyboard"),
        Tab::Formatters => ("Formatters", "Settings: Formatters"),
        Tab::Scripts => ("Scripts", "Settings: Scripts"),
        Tab::Databases => ("Databases", "Settings: Databases"),
        Tab::Backups => ("Backups", "Settings: Backups"),
        Tab::History => ("History", "Settings: History"),
    }
}

pub(super) const PAGES: [Tab; 11] = [
    Tab::General,
    Tab::Search,
    Tab::Connections,
    Tab::Files,
    Tab::Media,
    Tab::Keys,
    Tab::Formatters,
    Tab::Scripts,
    Tab::Databases,
    Tab::Backups,
    Tab::History,
];

fn turn(on: bool, words: &str) -> String {
    format!("{} “{words}”", if on { "Turn off" } else { "Turn on" })
}

/// The palette's Settings commands: its group, words and what it does. `open` is Settings when
/// it's open, whose Search page knows Ferry Service's choices; otherwise those are offered as
/// "Turn on or off".
pub fn offered(cx: &App, open: Option<&SettingsView>) -> Vec<(&'static str, String, SettingsDo)> {
    use SettingsDo as D;
    let p = prefs_ref(cx);
    let mut out: Vec<(&'static str, String, SettingsDo)> = Vec::new();
    for t in PAGES {
        let (name, _) = page_name(t);
        out.push(("Settings", format!("{name} settings"), D::Page(t)));
    }
    let general = page_name(Tab::General).1;
    let looks = [
        (
            Look::System,
            if cfg!(target_os = "macos") {
                "Appearance: as the Mac"
            } else {
                "Appearance: as the system"
            },
        ),
        (Look::Light, "Appearance: light"),
        (Look::Dark, "Appearance: dark"),
    ];
    for (l, words) in looks {
        if p.look != l {
            out.push((general, words.into(), D::Look(l)));
        }
    }
    for a in crate::theme::Accent::ALL {
        if p.accent != a {
            out.push((
                general,
                format!("Accent colour: {}", a.name()),
                D::Accent(a),
            ));
        }
    }
    for l in Layout::ALL {
        if p.layout != l {
            out.push((
                general,
                format!("Layout: {} ({})", l.name(), l.about()),
                D::Layout(l),
            ));
        }
    }
    for (which, name) in [
        (Which::Ui, "the app's text"),
        (Which::Code, "the code editor's text"),
    ] {
        out.push((
            general,
            format!("Larger font for {name}"),
            D::FontSize(which, 1.),
        ));
        out.push((
            general,
            format!("Smaller font for {name}"),
            D::FontSize(which, -1.),
        ));
    }
    for (t, f) in PREF_FLAGS.iter().filter(|(_, f)| has_use(f.id)) {
        out.push((page_name(*t).1, turn((f.on)(p), f.words), D::Pref(f.id)));
    }
    // Whether it is now takes asking the system, so both are offered.
    for on in [true, false] {
        out.push((general, browser::words(on), D::DefaultBrowser(on)));
    }
    if !p.side_order.is_empty() {
        out.push((
            general,
            "Reset the sidebar's sections to their usual order".into(),
            D::ResetSidebar,
        ));
    }

    let media = page_name(Tab::Media).1;
    for &s in crate::player::HOLD_SPEEDS {
        out.push((
            media,
            format!("Hold to play at {}", crate::player::speed_label(s)),
            D::HoldSpeed(s),
        ));
    }
    for &(v, label) in crate::player::SUB_SIZES {
        out.push((media, format!("Subtitle size: {label}"), D::SubSize(v)));
    }
    for &(v, label) in crate::player::SUB_COLORS {
        out.push((media, format!("Subtitle colour: {label}"), D::SubColor(v)));
    }
    for &(v, label) in crate::player::SUB_BOXES {
        out.push((media, format!("Subtitles: {label}"), D::SubBox(v)));
    }
    if ferry_core::similar::AI_BUILT {
        let used = ferry_core::similar::Model::from_key(&p.ai_model);
        for m in ferry_core::similar::Model::ALL {
            let name = m.name();
            if m != used {
                out.push((
                    media,
                    format!("Find similar pictures: use {name}"),
                    D::UseModel(m),
                ));
            }
            if ferry_core::similar::have_model(m) {
                out.push((media, format!("Remove {name}…"), D::RemoveModel(m)));
            } else {
                out.push((
                    media,
                    format!("Download {name}, for Find similar pictures"),
                    D::GetModel(m),
                ));
            }
        }
    }

    let search = page_name(Tab::Search).1;
    let fsd = open.and_then(|s| s.search_settings());
    for (d, words) in [
        (
            D::Service("install"),
            "Install Ferry Service, or install it again…",
        ),
        (D::Service("restart"), "Restart Ferry Service"),
        (D::Service("remove"), "Remove Ferry Service…"),
        (D::Service("reindex"), "Ferry Service: index again"),
        (
            D::Tidy,
            "Ferry Service: tidy the index now (drop what's left out or no longer in its folders)",
        ),
        (D::FsdLogs, "Show Ferry Service's logs"),
        (
            D::FsdInfo,
            "How Ferry Service is doing: its files, memory, process and program",
        ),
        (D::FsdAsk, "Ask Ferry Service again"),
        (
            D::AddIndexFolder,
            "Add a folder for Ferry Service to index…",
        ),
        (
            D::AddLists,
            "Add an Everything file list (.efu) for Ferry Service…",
        ),
        (
            D::ServeFolder,
            "Ferry Service: serve a folder of web pages over HTTP…",
        ),
        (
            D::StopServing,
            "Ferry Service: stop serving a folder of web pages",
        ),
        (D::OpenWebPage, "Open Ferry Service's web page"),
        (
            D::NewToken,
            "Ferry Service: make a token, or replace the one there is",
        ),
        (D::RemoveToken, "Ferry Service: remove the token…"),
        (
            D::SetAccount,
            "Ferry Service: set a user name and password of its own",
        ),
        (
            D::RemoveAccount,
            "Ferry Service: remove its user name and password…",
        ),
    ] {
        out.push((search, words.into(), d));
    }
    if cfg!(target_os = "macos") {
        out.push((
            search,
            "Open Full Disk Access for Ferry Service".into(),
            D::FsdAllow,
        ));
    }
    for f in FSD_FLAGS.iter().filter(|f| has_use(f.id)) {
        let words = match fsd {
            Some(s) => turn((f.on)(s), f.words),
            None => format!("Turn on or off “{}”", f.words),
        };
        out.push((search, words, D::FsdFlag(f.id)));
    }

    out.push((
        page_name(Tab::Connections).1,
        "New connection…".into(),
        D::NewConnection,
    ));

    let files = page_name(Tab::Files).1;
    // The scripts and drivers folders are offered on their own pages, which know a scripts
    // folder chosen elsewhere.
    for (which, name, _) in ferry_core::settings::FOLDERS
        .into_iter()
        .filter(|(w, ..)| !matches!(*w, "scripts" | "db-drivers"))
    {
        out.push((
            files,
            format!("Show the {} folder", name.to_lowercase()),
            D::ShowFolder(which),
        ));
        if CLEARED.contains(&which) {
            out.push((
                files,
                format!("Clear the {} folder", name.to_lowercase()),
                D::Clear(which),
            ));
        }
    }

    out.push((
        page_name(Tab::Keys).1,
        "Reset all keyboard shortcuts".into(),
        D::ResetKeys,
    ));

    let scripts = page_name(Tab::Scripts).1;
    for (d, words) in [
        (D::NewScript, "New script…"),
        (D::AddScripts, "Add existing script files…"),
        (D::AddScriptFolder, "Add a folder of scripts…"),
        (
            D::UseScriptFolder,
            "Use another folder as the scripts folder…",
        ),
        (
            D::UseAppScriptFolder,
            "Use the app's own scripts folder again",
        ),
        (D::ShowScriptFolder, "Show the scripts folder"),
        (D::FindScripts, "Look for scripts again"),
        (
            D::ScriptGuide,
            "Scripting guide: what a script can do, with examples",
        ),
        (D::RulesOff(true), "Turn all script rules off"),
        (
            D::RulesOff(false),
            "Let the script rules turned on run again",
        ),
        (
            D::ComputerRules,
            "Show this computer's script rules (asks for an administrator)",
        ),
    ] {
        out.push((scripts, words.into(), d));
    }

    let dbs = page_name(Tab::Databases).1;
    out.push((
        dbs,
        "Show the database drivers folder".into(),
        D::ShowDrivers,
    ));
    out.push((
        dbs,
        "Look for database drivers again".into(),
        D::FindDrivers,
    ));
    out
}

/// The app's folders whose files can be cleared: they're made again as they're needed.
pub(super) const CLEARED: [&str; 3] = ["thumbs", "opened", "history"];

impl SettingsView {
    /// Ferry Service's choices, once the Search page has read them.
    pub fn search_settings(&self) -> Option<&FsdSettings> {
        self.search_known()
    }

    /// Opens a page as its tab does: what it shows is read again.
    #[cfg(test)]
    pub(crate) fn show_tab(&mut self, id: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(id, window, cx)
    }

    pub(super) fn go_to(&mut self, id: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = id;
        self.note = None;
        self.stop_script_key();
        match id {
            Tab::Search => self.load_search(cx),
            Tab::Media => self.load_video(cx),
            Tab::Databases => self.load_drivers(cx),
            Tab::Connections => self.load_conns(window, cx),
            Tab::Formatters => self.load_formatters(cx),
            Tab::Scripts => self.load_scripts(cx),
            Tab::Backups => self.load_backups(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Does a palette command: at its page, as that page's control does.
    pub fn run(&mut self, d: SettingsDo, window: &mut Window, cx: &mut Context<Self>) {
        use SettingsDo as D;
        self.go_to(d.page(), window, cx);
        match d {
            D::Page(_) => {}
            D::Look(l) => self.set(move |p| p.look = l, cx),
            D::Layout(l) => self.set(move |p| p.layout = l, cx),
            D::Accent(a) => {
                self.set(move |p| p.accent = a, cx);
                crate::app_icon::show(a);
            }
            D::Pref(id) => self.set(pref_flag(id).flip, cx),
            D::FontSize(which, by) => self.step_size(which, by, cx),
            D::HoldSpeed(s) => self.set(
                move |p| {
                    p.hold_speed = s;
                    p.hold_play = true;
                },
                cx,
            ),
            D::SubSize(v) => self.set(move |p| p.sub_size = v, cx),
            D::SubColor(v) => self.set(move |p| p.sub_color = v.to_string(), cx),
            D::SubBox(v) => self.set(move |p| p.sub_box = v, cx),
            D::UseModel(m) => self.set(move |p| p.ai_model = m.key().into(), cx),
            D::GetModel(m) => self.download_model(m, cx),
            D::RemoveModel(m) => self.ask_remove_model(m, cx),
            D::DefaultBrowser(on) => self.set_browser(on, cx),
            D::ResetSidebar => self.set(|p| p.side_order.clear(), cx),
            D::NewConnection => cx.emit(SettingsEvent::EditServer(None, None)),
            D::ShowFolder(w) => self.show_folder(w, cx),
            D::Clear(w) => self.clear(w.to_string(), cx),
            D::ResetKeys => self.reset_all_keys(cx),
            D::NewScript => self.start_script(window, cx),
            D::AddScripts => self.pick_scripts(false, false, cx),
            D::AddScriptFolder => self.pick_scripts(true, false, cx),
            D::UseScriptFolder => self.pick_scripts(true, true, cx),
            D::UseAppScriptFolder => self.set_script_folder(String::new(), cx),
            D::ShowScriptFolder => self.open_script_folder(cx),
            D::FindScripts => {}
            D::ScriptGuide => self.guide(cx),
            D::RulesOff(off) => self.set_rules_off(off, cx),
            D::ComputerRules => self.ask_computer(ferry_core::scripts::service::Ask::List, cx),
            D::ShowDrivers => self.show_folder("db-drivers", cx),
            D::FindDrivers => {}
            // The Search page's commands wait for what it reads (`load_search`).
            _ => self.search_then(d, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_has_an_id_of_its_own() {
        let mut ids: Vec<&str> = PREF_FLAGS.iter().map(|(_, f)| f.id).collect();
        ids.extend(FSD_FLAGS.iter().map(|f| f.id));
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn a_flag_flips_and_reads_its_own_choice() {
        let mut p = Prefs::default();
        for (_, f) in PREF_FLAGS {
            let was = (f.on)(&p);
            (f.flip)(&mut p);
            assert_ne!((f.on)(&p), was, "{}", f.id);
        }
        let mut s: FsdSettings =
            serde_json::from_str(r#"{"folders": [], "skip": [], "hidden": false}"#).unwrap();
        for f in FSD_FLAGS {
            let was = (f.on)(&s);
            (f.flip)(&mut s);
            assert_ne!((f.on)(&s), was, "{}", f.id);
        }
    }

    /// The ids the pages name (`pref_check("…"`, `fsd_check("…"`), each one listed.
    #[test]
    fn every_flag_the_pages_name_is_listed() {
        let pages = [
            include_str!("../settings.rs"),
            include_str!("sidebar.rs"),
            include_str!("video.rs"),
            include_str!("search.rs"),
        ];
        let mut named = 0;
        for text in pages {
            for (call, ids) in [
                (
                    "pref_check(\"",
                    PREF_FLAGS.iter().map(|(_, f)| f.id).collect::<Vec<_>>(),
                ),
                ("fsd_check(\"", FSD_FLAGS.iter().map(|f| f.id).collect()),
            ] {
                for part in text.split(call).skip(1) {
                    let id = &part[..part.find('"').unwrap()];
                    assert!(ids.contains(&id), "{id} isn't listed");
                    named += 1;
                }
            }
        }
        assert_eq!(named, PREF_FLAGS.len() + FSD_FLAGS.len());
    }

    #[test]
    fn each_page_is_offered_and_a_command_goes_to_its_page() {
        use SettingsDo as D;
        assert_eq!(D::Pref("hold-play").page(), Tab::Media);
        assert_eq!(D::Pref("p-verify").page(), Tab::General);
        assert_eq!(D::ShowDrivers.page(), Tab::Databases);
        assert_eq!(D::ShowFolder("thumbs").page(), Tab::Files);
        assert_eq!(D::Tidy.page(), Tab::Search);
        assert_eq!(
            D::UseModel(ferry_core::similar::Model::Base).page(),
            Tab::Media
        );
        for t in PAGES {
            assert_eq!(D::Page(t).page(), t);
        }
    }
}
