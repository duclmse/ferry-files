//! The preview's Open As and language menus.

use super::*;

impl Preview {
    /// The ways the file can be shown, the first its own.
    pub(super) fn ways(&self) -> Vec<(Option<As>, String)> {
        let name = self
            .last
            .as_ref()
            .map(|l| l.2.name.clone())
            .unwrap_or_default();
        let x = ext(&name);
        let own = if x.is_empty() {
            "As usual".to_string()
        } else {
            format!("As usual (.{x})")
        };
        let mut v = vec![
            (None, own),
            (Some(As::Text), "As text".to_string()),
            (Some(As::Bytes), "As bytes".to_string()),
        ];
        if picture_format(&name).is_none() {
            v.push((Some(As::Picture), "As a picture".into()));
        }
        if !is_zip(&name) {
            v.push((Some(As::Zip), "As a ZIP".into()));
        }
        if is_delimited(&name) {
            v.push((Some(As::Table), "As a table".into()));
        }
        // As a video is added by the menu: it plays in the pane's player, not here.
        v
    }

    /// The Open as menu, under the button that asked for it.
    pub(super) fn open_as_menu(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.open_as?;
        let ways = self.ways();
        let current = ways.iter().position(|w| w.0 == self.forced).unwrap_or(0);
        let hows: Vec<Option<As>> = ways.iter().map(|w| w.0).collect();
        let mut labels: Vec<SharedString> = ways.into_iter().map(|w| w.1.into()).collect();
        // A video or sound whose name doesn't say so (no extension, a download's `.part`): played
        // in the pane anyway, as the files' menu's Preview as > A video does.
        let video = self
            .last
            .as_ref()
            .map(|l| l.2.clone())
            .filter(|e| !crate::player::plays(&e.name));
        if video.is_some() {
            labels.push("As a video".into());
        }
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-open-as-menu",
            at,
            labels,
            current,
            t,
            3,
            move |i, _, cx| {
                if i == hows.len() {
                    if let Some(e) = video.clone() {
                        let _ = me.update(cx, |_, cx| cx.emit(PreviewEvent::PlayAsVideo(e)));
                    }
                    return;
                }
                let how = hows.get(i).copied().flatten();
                let _ = me.update(cx, |this, cx| {
                    if how != this.forced {
                        this.show_as(how, cx);
                    }
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.open_as = None;
                    cx.notify();
                });
            },
        ))
    }

    /// Colours the text as the language with extension `lang` (`None`: as its name says): it's
    /// read and coloured again.
    pub(super) fn set_language(&mut self, lang: Option<&'static str>, cx: &mut Context<Self>) {
        if self.lang != lang {
            self.lang = lang;
            self.show_as(self.forced, cx);
        }
    }

    /// The language the text is coloured as: picked, else as its name says.
    pub(super) fn language_label(&self) -> &'static str {
        let ext = self.lang.unwrap_or_else(|| {
            let name = self.last.as_ref().map_or("", |l| l.2.name.as_str());
            highlight::language_of(name, "")
        });
        highlight::LANGUAGES
            .iter()
            .find(|(_, e)| *e == ext)
            .map_or("Plain text", |(l, _)| *l)
    }

    /// The list of languages: as its name says, then each there is.
    pub(super) fn language_menu(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.lang_menu?;
        let name = self.last.as_ref().map_or("", |l| l.2.name.as_str());
        let own = highlight::LANGUAGES
            .iter()
            .find(|(_, e)| *e == highlight::language_of(name, ""))
            .map_or("Plain text", |(l, _)| *l);
        let mut options: Vec<SharedString> = vec![format!("As its name says ({own})").into()];
        options.extend(
            highlight::LANGUAGES
                .iter()
                .map(|(l, _)| SharedString::from(*l)),
        );
        let current = self
            .lang
            .and_then(|x| highlight::LANGUAGES.iter().position(|(_, e)| *e == x))
            .map_or(0, |i| i + 1);
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-language-menu",
            at,
            options,
            current,
            t,
            3,
            move |i, _, cx| {
                let lang = i.checked_sub(1).map(|i| highlight::LANGUAGES[i].1);
                let _ = me.update(cx, |this, cx| this.set_language(lang, cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.lang_menu = None;
                    cx.notify();
                });
            },
        ))
    }
}
