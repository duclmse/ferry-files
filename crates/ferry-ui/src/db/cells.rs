//! Picking cells of the grid and copying them: a click picks a cell, a drag or ⇧-click stretches
//! the pick to a block of cells, ⌘A picks every row read, ⌘C copies the block as tab-separated
//! lines (what a spreadsheet pastes as cells). A double click changes a cell, when it may be.

use super::*;
use gpui::{ClipboardItem, MouseButton, MouseDownEvent, MouseMoveEvent};

gpui::actions!(db, [CopyCells, SelectAllCells]);

/// Where the grid's keys work: in the grid, not in a field typed in or the script.
pub const GRID_CONTEXT: &str = "DbGrid";

pub fn bind_keys(cx: &mut gpui::App) {
    // Not in a cell being changed, whose field copies its own text.
    let at = Some("DbGrid && !TextField");
    cx.bind_keys([
        crate::keys::key("secondary-c", CopyCells, at, cx),
        crate::keys::key("secondary-a", SelectAllCells, at, cx),
    ]);
}

/// A block of cells: where the pick started and where it ends, as (row, column).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pick {
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
}

impl Pick {
    pub fn one(at: (usize, usize)) -> Self {
        Pick {
            anchor: at,
            focus: at,
        }
    }

    /// The rows and columns it covers.
    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.0.min(self.focus.0)..=self.anchor.0.max(self.focus.0)
    }

    pub fn cols(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.1.min(self.focus.1)..=self.anchor.1.max(self.focus.1)
    }

    pub fn has(&self, row: usize, col: usize) -> bool {
        self.rows().contains(&row) && self.cols().contains(&col)
    }
}

/// The cells of `pick` as tab-separated lines: NULL as nothing, and a value with a tab, a line
/// break or a quote in quotes (its quotes doubled), as spreadsheets read it.
pub fn tsv(rows: &[Vec<SharedString>], pick: &Pick) -> String {
    let mut out = String::new();
    for r in pick.rows() {
        let Some(row) = rows.get(r) else { break };
        if !out.is_empty() {
            out.push('\n');
        }
        for (n, c) in pick.cols().enumerate() {
            if n > 0 {
                out.push('\t');
            }
            let v = row.get(c).map_or("", |v| v.as_ref());
            if v == "NULL" {
                continue;
            }
            if v.contains(['\t', '\n', '\r', '"']) {
                out.push('"');
                out.push_str(&v.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(v);
            }
        }
    }
    out
}

impl DbView {
    /// The mouse pressed on cell (`row`, `col`): a pick starts there (⇧ stretches the one there
    /// is), and a double click changes the cell.
    pub(super) fn cell_down(
        &mut self,
        row: usize,
        col: usize,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .editing
            .as_ref()
            .is_some_and(|e| e.0 == row && e.1 == col)
        {
            return;
        }
        if ev.click_count >= 2 {
            self.edit_cell(row, col, window, cx);
            return;
        }
        self.editing = None;
        self.picking = true;
        self.pick = Some(match self.pick {
            Some(p) if ev.modifiers.shift => Pick {
                focus: (row, col),
                ..p
            },
            _ => Pick::one((row, col)),
        });
        window.focus(&self.grid_focus, cx);
        cx.notify();
    }

    /// The mouse moved over cell (`row`, `col`): a drag stretches the pick to it.
    pub(super) fn cell_over(
        &mut self,
        row: usize,
        col: usize,
        ev: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.picking || ev.pressed_button != Some(MouseButton::Left) {
            self.picking = false;
            return;
        }
        if let Some(p) = self.pick.as_mut() {
            if p.focus != (row, col) {
                p.focus = (row, col);
                cx.notify();
            }
        }
    }

    pub(super) fn copy_cells(&mut self, _: &CopyCells, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.pick {
            cx.write_to_clipboard(ClipboardItem::new_string(tsv(&self.rows, &p)));
        }
    }

    pub(super) fn select_all_cells(
        &mut self,
        _: &SelectAllCells,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rows, cols) = (self.rows.len(), self.columns.len());
        if rows > 0 && cols > 0 {
            self.pick = Some(Pick {
                anchor: (0, 0),
                focus: (rows - 1, cols - 1),
            });
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(r: &[&[&str]]) -> Vec<Vec<SharedString>> {
        r.iter()
            .map(|r| {
                r.iter()
                    .map(|v| SharedString::from(v.to_string()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_block_of_cells_is_copied_as_tab_separated_lines() {
        let r = rows(&[&["1", "a", "x"], &["2", "NULL", "y"], &["3", "c", "z"]]);
        // Picked from the bottom right up: the same block.
        let p = Pick {
            anchor: (1, 2),
            focus: (0, 1),
        };
        assert_eq!(tsv(&r, &p), "a\tx\n\ty");
        assert!(p.has(0, 1) && p.has(1, 2) && !p.has(2, 1) && !p.has(0, 0));
        assert_eq!(tsv(&r, &Pick::one((2, 0))), "3");
    }

    #[test]
    fn a_value_with_tabs_lines_or_quotes_is_quoted() {
        let r = rows(&[&["a\tb", "say \"hi\"", "two\nlines", "plain"]]);
        let p = Pick {
            anchor: (0, 0),
            focus: (0, 3),
        };
        assert_eq!(
            tsv(&r, &p),
            "\"a\tb\"\t\"say \"\"hi\"\"\"\t\"two\nlines\"\tplain"
        );
    }

    #[test]
    fn rows_not_read_are_left_out() {
        let r = rows(&[&["1"]]);
        let p = Pick {
            anchor: (0, 0),
            focus: (5, 0),
        };
        assert_eq!(tsv(&r, &p), "1");
    }
}
