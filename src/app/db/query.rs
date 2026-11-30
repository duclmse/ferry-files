//! A query tab: SQL typed in an editor, and a result tab per statement run.

use super::*;
use crate::api::DbWarning;
use crate::app::{code_html, shift_runs, type_text, LAYER_MAX};

/// How long typing pauses before the SQL is coloured again.
const COLOUR_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// A statement run, and what it gave.
#[derive(Clone)]
struct Ran {
    /// Its line in the editor, from 1.
    line: usize,
    sql: String,
    grid: Grid,
}

/// Statements that destroy data, waiting for the user to confirm them.
#[derive(Clone)]
struct Confirm {
    sql: String,
    ranges: Vec<std::ops::Range<usize>>,
    /// What each destroys, with its line.
    what: Vec<String>,
    backup: bool,
}

#[derive(Clone, Copy)]
pub(super) struct QueryTab {
    text: RwSignal<String>,
    results: RwSignal<Vec<Ran>>,
    shown: RwSignal<usize>,
    running: RwSignal<bool>,
    confirm: RwSignal<Option<Confirm>>,
    /// Set by Stop, so Run all doesn't go on to the next statement.
    stopped: StoredValue<bool>,
    /// What the shown results' grids belong to: let go of at the next run.
    run_owner: StoredValue<Option<Owner>>,
    owner: StoredValue<Owner>,
}

impl QueryTab {
    pub(super) fn new(sql: String) -> Self {
        QueryTab {
            text: RwSignal::new(sql),
            results: RwSignal::new(vec![]),
            shown: RwSignal::new(0),
            running: RwSignal::new(false),
            confirm: RwSignal::new(None),
            stopped: StoredValue::new(false),
            run_owner: StoredValue::new(None),
            owner: StoredValue::new(Owner::current().unwrap_or_default()),
        }
    }

    pub(super) fn close(self, session: u32) {
        if let Some(rs) = self.results.try_get_untracked() {
            for r in rs {
                r.grid.close(session);
            }
        }
    }

    /// Runs the statements in `sql[range]` one after another, stopping at the first that fails.
    /// Those that destroy data (`db_guard`) are confirmed first.
    fn run(self, session: u32, sql: String, ranges: Vec<std::ops::Range<usize>>) {
        if self.running.get_untracked() || ranges.is_empty() {
            return;
        }
        self.running.set(true);
        spawn_local(async move {
            let mut what = Vec::new();
            let mut backup = false;
            for r in &ranges {
                let got = call::<Option<DbWarning>>(
                    "db_guard",
                    json!({ "id": session, "sql": &sql[r.clone()] }),
                )
                .await;
                // When it can't be asked, running the statement says why.
                if let Ok(Some(w)) = got {
                    backup = w.backup;
                    let line = split::line_of(&sql, r.start);
                    what.extend(w.what.into_iter().map(|x| format!("Line {line}: {x}")));
                }
            }
            if self.running.try_set(false).is_some() {
                return;
            }
            if what.is_empty() {
                self.go(session, sql, ranges, false);
            } else {
                self.confirm.set(Some(Confirm {
                    sql,
                    ranges,
                    what,
                    backup,
                }));
            }
        });
    }

    fn go(self, session: u32, sql: String, ranges: Vec<std::ops::Range<usize>>, confirmed: bool) {
        self.close(session);
        let owner = self.owner.with_value(Owner::child);
        let ran: Vec<Ran> = owner.with(|| {
            ranges
                .iter()
                .map(|r| Ran {
                    line: split::line_of(&sql, r.start),
                    sql: sql[r.clone()].to_string(),
                    grid: Grid::new(),
                })
                .collect()
        });
        let old = self
            .run_owner
            .try_update_value(|o| o.replace(owner))
            .flatten();
        self.results.set(ran.clone());
        self.shown.set(0);
        if let Some(o) = old {
            request_animation_frame(move || o.cleanup());
        }
        self.running.set(true);
        self.stopped.set_value(false);
        spawn_local(async move {
            for (i, r) in ran.iter().enumerate() {
                if self.stopped.try_get_value() != Some(false) {
                    break;
                }
                let _ = self.shown.try_set(i);
                let q = json!({ "kind": "sql", "sql": r.sql, "confirmed": confirmed });
                if let Err(e) = r.grid.open(session, q).await {
                    // Lines in the error count from the statement's; the editor's are wanted.
                    let _ = r.grid.error.try_set(Some(in_editor(&e, r.line)));
                    break;
                }
            }
            let _ = self.running.try_set(false);
        });
    }

    fn stop(self, session: u32) {
        self.stopped.set_value(true);
        if self.running.get_untracked() {
            spawn_local(async move {
                let _ = call::<()>("db_cancel", json!({ "id": session })).await;
            });
        }
    }
}

/// "Line 2: …" from a statement starting on line `at`, as the editor's line.
fn in_editor(e: &str, at: usize) -> String {
    let Some(rest) = e.strip_prefix("Line ") else {
        return e.to_string();
    };
    let Some((n, msg)) = rest.split_once(':') else {
        return e.to_string();
    };
    match n.trim().parse::<usize>() {
        Ok(n) => format!("Line {}:{msg}", n + at - 1),
        Err(_) => e.to_string(),
    }
}

/// UTF-16 offset `u` (as a textarea counts) in `t`, as a byte offset.
fn byte_at(t: &str, u: u32) -> usize {
    let mut n = 0u32;
    for (i, c) in t.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16() as u32;
    }
    t.len()
}

#[component]
pub(super) fn QueryView(tab: QueryTab, session: u32) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let QueryTab {
        text,
        results,
        shown,
        running,
        confirm,
        ..
    } = tab;
    let ta = NodeRef::<html::Textarea>::new();
    let layer = NodeRef::<html::Pre>::new();
    let runs = StoredValue::new(None::<Vec<(u8, u32)>>);
    let edits = StoredValue::new(0u32);
    let timer = StoredValue::new(None::<TimeoutHandle>);
    let draw = move || {
        let Some(l) = layer.get_untracked() else {
            return;
        };
        let html = text.with_untracked(|t| {
            runs.with_value(|r| code_html(t, r.as_deref(), &[], None, 1..usize::MAX))
        });
        l.set_inner_html(&html);
        if let Some(t) = ta.get_untracked() {
            l.set_scroll_top(t.scroll_top());
            l.set_scroll_left(t.scroll_left());
        }
    };
    let colour_now = move || {
        if !ctx.colour_code.get_untracked() || text.with_untracked(String::len) > LAYER_MAX {
            return;
        }
        let at = edits.get_value();
        let t = text.get_untracked();
        spawn_local(async move {
            let Ok(c) = call::<crate::api::TextColours>(
                "colour_text",
                json!({ "name": "query.sql", "text": t }),
            )
            .await
            else {
                return;
            };
            if edits.try_get_value() == Some(at) {
                runs.set_value(c.runs);
                draw();
            }
        });
    };
    on_cleanup(move || {
        if let Some(h) = timer.try_update_value(Option::take).flatten() {
            h.clear();
        }
    });
    let edited = move || {
        let Some(el) = ta.get_untracked() else {
            return;
        };
        let new = el.value();
        let old = text.get_untracked();
        runs.update_value(|r| {
            if let Some(rs) = r {
                *rs = shift_runs(rs, &old, &new);
            }
        });
        text.set(new);
        edits.update_value(|n| *n += 1);
        draw();
        if let Some(h) = timer.try_update_value(Option::take).flatten() {
            h.clear();
        }
        timer.set_value(set_timeout_with_handle(colour_now, COLOUR_DELAY).ok());
    };
    ta.on_load(move |el| {
        let _ = el.set_attribute("autocorrect", "off");
        text.with_untracked(|t| el.set_value(t));
        request_animation_frame(move || {
            draw();
            colour_now();
            if let Some(el) = ta.get_untracked() {
                let _ = el.focus();
            }
        });
    });
    // What to run: the statements in the selection, or else the one at the caret.
    let picked = move |all: bool| -> Option<(String, Vec<std::ops::Range<usize>>)> {
        let el = ta.get_untracked()?;
        let sql = el.value();
        if all {
            let rs = split::statements(&sql);
            return Some((sql, rs));
        }
        let a = byte_at(&sql, el.selection_start().ok().flatten().unwrap_or(0));
        let b = byte_at(&sql, el.selection_end().ok().flatten().unwrap_or(0));
        if b > a {
            let rs = split::statements(&sql[a..b])
                .into_iter()
                .map(|r| r.start + a..r.end + a)
                .collect();
            return Some((sql, rs));
        }
        let r = split::statement_at(&sql, a)?;
        Some((sql, vec![r]))
    };
    let run = move |all: bool| {
        if let Some((sql, rs)) = picked(all) {
            tab.run(session, sql, rs);
        }
    };
    let keys = move |ev: web_sys::KeyboardEvent| {
        let cmd = ev.meta_key() || ev.ctrl_key();
        match ev.key().as_str() {
            "Enter" if cmd => {
                ev.prevent_default();
                run(ev.shift_key());
            }
            "Escape" if running.get_untracked() => {
                ev.prevent_default();
                tab.stop(session);
            }
            "Tab" if !cmd && !ev.alt_key() => {
                // Four spaces, as in the text editor's code; Shift+Tab still leaves the box.
                if ev.shift_key() {
                    return;
                }
                ev.prevent_default();
                if let Some(el) = ta.get_untracked() {
                    type_text(&el, "    ");
                }
            }
            _ => {}
        }
    };
    let result_tabs = move || {
        let rs = results.get();
        (rs.len() > 1).then(|| {
            view! {
                <div class="db-results" role="tablist" aria-label="Results">
                    {rs
                        .into_iter()
                        .enumerate()
                        .map(|(i, r)| {
                            let grid = r.grid;
                            let tip: String = r.sql.chars().take(300).collect();
                            view! {
                                <button
                                    class="db-result"
                                    class:on=move || shown.get() == i
                                    class:failed=move || grid.error.with(Option::is_some)
                                    role="tab"
                                    title=tip
                                    on:click=move |_| shown.set(i)
                                >
                                    {format!("{} · line {}", i + 1, r.line)}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            }
        })
    };
    let shown_result = Memo::new(move |_| {
        let i = shown.get();
        results.with(|rs| rs.get(i).map(|r| r.grid))
    });
    let run_tip = crate::os::keys("Run the statement at the caret, or those selected (⌘Enter)");
    let all_tip = crate::os::keys("Run every statement, in turn (⇧⌘Enter)");
    view! {
        <div class="db-query">
            <div class="bar db-bar">
                <button
                    class="btn small primary"
                    title=run_tip
                    aria-label="Run"
                    disabled=move || running.get()
                    on:click=move |_| run(false)
                >
                    {ico(Icon::Play)}
                </button>
                <button
                    class="btn small"
                    title=all_tip
                    aria-label="Run all"
                    disabled=move || running.get()
                    on:click=move |_| run(true)
                >
                    {ico(Icon::PlayAll)}
                </button>
                <button
                    class="btn small"
                    title="Stop (Esc)"
                    aria-label="Stop"
                    disabled=move || !running.get()
                    on:click=move |_| tab.stop(session)
                >
                    {ico(Icon::Stop)}
                </button>
                <span class="db-grow"></span>
                {move || running.get().then(|| view! { <span class="db-note">"Running…"</span> })}
            </div>
            <div
                class="code-edit layered db-editor nowrap numbered"
                style:--ln-w=move || {
                    format!(
                        "{}ch",
                        (text.with(|t| t.matches('\n').count()) + 1).to_string().len().max(2),
                    )
                }
            >
                <pre class="code-layer" node_ref=layer aria-hidden="true"></pre>
                <textarea
                    class="code-input"
                    node_ref=ta
                    spellcheck="false"
                    autocomplete="off"
                    autocapitalize="off"
                    wrap="off"
                    aria-label="SQL to run"
                    placeholder="SELECT * FROM …"
                    on:input=move |_| edited()
                    on:scroll=move |_| draw()
                    on:keydown=keys
                ></textarea>
            </div>
            {result_tabs}
            {move || match shown_result.get() {
                Some(grid) => {
                    let sql = results
                        .with_untracked(|rs| rs.get(shown.get_untracked()).map(|r| r.sql.clone()))
                        .unwrap_or_default();
                    let export = Callback::new(move |format: &'static str| {
                        let q = json!({ "kind": "sql", "sql": sql.clone() });
                        export_rows(ctx, session, q, format, "query".into());
                    });
                    view! { <GridView grid session sort=None on_sort=None export=Some(export) /> }
                        .into_any()
                }
                None => {
                    view! {
                        <p class="db-note db-hint">
                            {crate::os::keys(
                                "Type SQL above, then ⌘Enter runs the statement at the caret and ⇧⌘Enter runs them all.",
                            )}
                        </p>
                    }
                        .into_any()
                }
            }}
            {move || confirm.get().map(|c| view! { <ConfirmRun tab session c /> })}
        </div>
    }
}

/// Asks before running statements that destroy data, naming what each destroys.
#[component]
fn ConfirmRun(tab: QueryTab, session: u32, c: Confirm) -> impl IntoView {
    let close = move || tab.confirm.set(None);
    let Confirm {
        sql,
        ranges,
        what,
        backup,
    } = c;
    let sql = StoredValue::new(sql);
    let ranges = StoredValue::new(ranges);
    let ok = move || {
        tab.confirm.set(None);
        tab.go(session, sql.get_value(), ranges.get_value(), true);
    };
    let after = if backup {
        "The database file is backed up before Ferry first changes it, so it can be put back from Backups."
    } else {
        "There's no backup of a server's database: once run, this can't be undone here."
    };
    view! {
        <div
            class="overlay"
            on:click=move |_| close()
            on:keydown=move |e| {
                if e.key() == "Escape" {
                    close()
                }
            }
        >
            <div class="dialog db-confirm" on:click=|e| e.stop_propagation()>
                <h2>"Run statements that destroy data?"</h2>
                <ul class="db-warnings">
                    {what.into_iter().map(|w| view! { <li>{w}</li> }).collect_view()}
                </ul>
                <p class="hint">{after}</p>
                <div class="actions">
                    <span class="grow"></span>
                    <button class="btn" on:click=move |_| close()>
                        "Cancel"
                    </button>
                    <button class="btn danger solid" on:click=move |_| ok()>
                        "Run"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_lines_count_from_the_editor() {
        assert_eq!(
            in_editor("Line 2: no such column: x", 5),
            "Line 6: no such column: x"
        );
        assert_eq!(in_editor("no such table: t", 5), "no such table: t");
    }

    #[test]
    fn textarea_offsets_become_byte_offsets() {
        let t = "é😀a";
        assert_eq!(byte_at(t, 0), 0);
        assert_eq!(byte_at(t, 1), 2);
        assert_eq!(byte_at(t, 3), 6);
        assert_eq!(byte_at(t, 9), t.len());
    }
}
