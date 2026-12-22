//! Settings > Scripts' rules: each script's `--@on` lines, tried before they can be turned on,
//! with All rules off and the runs so far.

use super::*;
use ferry_core::scripts::rules::{self, Ran, Rule, Status};

/// The runs listed under the rules.
const RUNS_SHOWN: usize = 30;

/// What the rules part of the tab holds.
#[derive(Default)]
pub(super) struct RulesPart {
    /// The rules, and whether all are off.
    found: Option<Result<(Vec<Rule>, bool), String>>,
    runs: Vec<Ran>,
    /// The rule being tried (its key), and the last one tried with what it printed.
    trying: Option<String>,
    tried: Option<(String, Vec<String>, Option<String>)>,
}

fn key(r: &Rule) -> String {
    format!("{}\n{}", r.script.path, r.on)
}

/// When a run started, as the clock on this computer shows it.
fn when(at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(at, 0)
        .single()
        .map_or_else(String::new, |t| t.format("%b %-d %H:%M").to_string())
}

impl SettingsView {
    /// Reads the rules and their runs again, away from the UI thread.
    pub(super) fn load_rules(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (found, runs) = cx
                .background_executor()
                .spawn(async move { (rules::list(), rules::history()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rules.found = Some(found);
                this.rules.runs = runs;
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs the rule as a trial on an example of its event; without an error it can be turned on.
    pub(super) fn try_rule(&mut self, rule: Rule, cx: &mut Context<Self>) {
        let Some(st) = self.state.clone() else {
            return;
        };
        let k = key(&rule);
        self.rules.trying = Some(k.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { rules::try_rule(&rule, st.pc.clone()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rules.trying = None;
                this.rules.tried = Some(match r {
                    Ok(rep) => (k, rep.output, rep.error),
                    Err(e) => (k, vec![], Some(e)),
                });
                crate::rules::refresh(cx);
                this.load_rules(cx);
            });
        })
        .detach();
    }

    fn set_rule(&mut self, rule: &Rule, on: bool, cx: &mut Context<Self>) {
        match rules::set_enabled(&rule.script.path, &rule.on, on) {
            Ok(()) => crate::rules::refresh(cx),
            Err(e) => self.note = Some((e, true)),
        }
        self.load_rules(cx);
    }

    /// Holds every rule off, or lets those turned on run again.
    pub(super) fn set_rules_off(&mut self, off: bool, cx: &mut Context<Self>) {
        match rules::set_all_off(off) {
            Ok(()) => {
                if off {
                    rules::stop();
                }
                crate::rules::refresh(cx);
            }
            Err(e) => self.note = Some((e, true)),
        }
        self.load_rules(cx);
    }

    pub(super) fn rules_part(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let heading = div()
            .pt_4()
            .pb_1()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(div().flex_1().text_color(t.muted).child("Rules"))
            .child(icon_button(
                "rules-again",
                Icon::Refresh,
                "Read the rules again",
                true,
                t,
                cx.listener(|this, _, _, cx| this.load_rules(cx)),
            ));
        let about = div().text_xs().text_color(t.muted).pb_2().child(
            "A script with --@on lines runs by itself: on new files in a folder, a device \
             connected, a time, new search results, a copy, a delete or a name taken. Try a rule \
             first (nothing changes), then turn it on.",
        );
        let (list, all_off) = match &self.rules.found {
            None => return div().child(heading).child(about).into_any_element(),
            Some(Err(e)) => {
                return div()
                    .child(heading)
                    .child(div().text_color(t.danger).child(e.clone()))
                    .into_any_element()
            }
            Some(Ok((list, off))) => (list, *off),
        };
        let off_row = div()
            .id("rules-all-off")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py_1()
            .cursor_pointer()
            .child(crate::widgets::check_box(all_off, t))
            .child("All rules off")
            .tooltip(|_, cx| {
                crate::widgets::Tip::view(
                    "Ticked, no rule runs, the ones turned on included".into(),
                    cx,
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.set_rules_off(!all_off, cx)));
        let rows = list.iter().enumerate().map(|(i, r)| {
            let k = key(r);
            let trying = self.rules.trying.as_deref() == Some(k.as_str());
            let (status, bad) = match (&r.trigger, r.status) {
                (Err(e), _) => (e.clone(), true),
                (Ok(_), Status::Untried) => ("Not tried yet".to_string(), false),
                (Ok(_), Status::Changed) => ("Changed since it was tried: try it again".into(), true),
                (Ok(_), Status::Tried) if r.enabled && all_off => ("On, held off".into(), false),
                (Ok(_), Status::Tried) if r.enabled => ("On".into(), false),
                (Ok(_), Status::Tried) => ("Tried, off".into(), false),
            };
            let can_turn_on = r.status == Status::Tried && r.trigger.is_ok();
            let (tried_rule, flip_rule, on) = (r.clone(), r.clone(), r.enabled);
            let output = self
                .rules
                .tried
                .as_ref()
                .filter(|(tk, ..)| *tk == k)
                .map(|(_, out, err)| {
                    let mut lines: Vec<String> = out.iter().rev().take(12).rev().cloned().collect();
                    if lines.is_empty() && err.is_none() {
                        lines.push("It printed nothing.".into());
                    }
                    div()
                        .pl_6()
                        .pb_1()
                        .text_xs()
                        .font_family("Menlo")
                        .text_color(t.muted)
                        .children(lines.into_iter().map(|l| div().truncate().child(l)))
                        .children(
                            err.clone()
                                .map(|e| div().text_color(t.danger).child(e)),
                        )
                });
            div()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .id(("rule-row", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .px_1()
                        .hover(|s| s.bg(t.hover))
                        .child(
                            div()
                                .id(("rule-on", i))
                                .when(can_turn_on || on, |d| d.cursor_pointer())
                                .child(crate::widgets::check_box(on, t))
                                .tooltip(move |_, cx| {
                                    crate::widgets::Tip::view(
                                        if on {
                                            "Turn this rule off"
                                        } else if can_turn_on {
                                            "Turn this rule on"
                                        } else {
                                            "Try it first: it can be turned on once it ran without an error"
                                        }
                                        .into(),
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if on || can_turn_on {
                                        this.set_rule(&flip_rule, !on, cx)
                                    }
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(format!(
                                    "{}: {}",
                                    r.script.full_name(),
                                    r.on
                                )))
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(if bad { t.danger } else { t.muted })
                                        .child(status),
                                ),
                        )
                        .child(icon_button(
                            ("rule-try", i),
                            Icon::Eye,
                            if trying {
                                "Trying…".to_string()
                            } else {
                                format!("Try {} on an example (nothing changes)", r.script.name)
                            },
                            !trying && self.rules.trying.is_none(),
                            t,
                            cx.listener(move |this, _, _, cx| {
                                if this.rules.trying.is_none() {
                                    this.try_rule(tried_rule.clone(), cx)
                                }
                            }),
                        )),
                )
                .children(output)
        });
        let runs = self.rules.runs.iter().take(RUNS_SHOWN).map(|r| {
            let what = match &r.error {
                Some(e) => e.clone(),
                None if r.changed > 0 => format!("changed {}", r.changed),
                None => "done".into(),
            };
            div()
                .flex()
                .flex_row()
                .gap_2()
                .py_0p5()
                .text_xs()
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .text_color(t.muted)
                        .child(when(r.at)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if r.error.is_some() { t.danger } else { t.text })
                        .child(format!("{} ({}): {what}", r.script, r.why)),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(heading)
            .child(about)
            .child(off_row)
            .when(list.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(t.muted)
                        .child("No script has an --@on line yet."),
                )
            })
            .children(rows)
            .when(!self.rules.runs.is_empty(), |d| {
                d.child(div().pt_3().pb_1().text_color(t.muted).child("Runs"))
                    .children(runs)
            })
            .into_any_element()
    }
}
