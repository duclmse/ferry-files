//! The preview's Open As, language and width menus.

use super::*;

impl Preview {
    /// The width button's menu: beside the files, as wide as them, or filling the pane.
    pub(super) fn size_menu_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.size_menu?;
        let current = if self.max {
            2
        } else if self.wide {
            1
        } else {
            0
        };
        let labels: Vec<SharedString> = vec![
            "Narrow, beside the files".into(),
            "As wide as the files".into(),
            "Fill the pane (hide the files)".into(),
        ];
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-size-menu",
            at,
            labels,
            current,
            t,
            3,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.size_menu = None;
                    this.set_size(i == 1, i == 2, cx);
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.size_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// The menu of an item in an archive's list.
    pub(super) fn zip_menu_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (at, path) = self.zip_menu.clone()?;
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::copy_menu(
            "preview-zip-menu",
            at,
            t,
            move |_, cx| {
                let _ = me.update(cx, |_, cx| cx.emit(PreviewEvent::CopyOut(path.clone())));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.zip_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// Wide beside the files, or filling the pane (the pane reads these as it's drawn).
    pub(super) fn set_size(&mut self, wide: bool, max: bool, cx: &mut Context<Self>) {
        self.wide = wide;
        self.max = max;
        cx.notify();
    }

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
            (Some(As::Bytes), "As bytes".to_string()),
            (Some(As::Text), "As text".to_string()),
        ];
        if is_delimited(&name) {
            v.push((Some(As::Table), "As a table".into()));
        }
        if picture_format(&name).is_none() {
            v.push((Some(As::Picture), "As a picture".into()));
        }
        if !crate::player::plays(&name) {
            v.push((Some(As::Video), "As a video".into()));
        }
        if !is_zip(&name) {
            v.push((Some(As::Zip), "As an Archive".into()));
        }
        if !ferry_core::diff::patch::is_patch(&name) {
            v.push((Some(As::Patch), "As changes (a patch)".into()));
        }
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
        let labels: Vec<SharedString> = ways.into_iter().map(|w| w.1.into()).collect();
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "preview-open-as-menu",
            at,
            labels,
            current,
            t,
            3,
            move |i, _, cx| {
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
