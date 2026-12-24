//! The one table delegate: Kit's `DataTable` over rows a page has already
//! formatted, sorted by a value kept beside each cell's text.

use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{Sizable as _, Size};
use unicode_normalization::{UnicodeNormalization as _, char::is_combining_mark};

/// Narrowest a name column is squeezed before the table scrolls sideways.
const NAME_MIN: f32 = 140.;
/// Rows a table shows before it scrolls inside itself.
const ROWS_SHOWN: usize = 14;

#[derive(Clone, Debug, Hash)]
pub(crate) struct Cell {
    text: SharedString,
    /// The number behind the text; `None` sorts by the text itself.
    value: Option<i64>,
}

impl Cell {
    pub(crate) fn text(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            value: None,
        }
    }

    pub(crate) fn number(value: i64, text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            value: Some(value),
        }
    }
}

/// A column: its title and width in pixels, or `None` for the name column that
/// takes the room the others leave.
#[derive(Clone, Copy, Hash)]
pub(crate) struct Head(pub(crate) &'static str, pub(crate) Option<u32>);

/// The pane padding, border, and scrollbar around a table's columns.
const CHROME: f32 = 48.;

/// The narrowest pane that shows the widest table, Events, without cutting a
/// column: its four fixed columns, a squeezed name column, and the chrome.
pub(crate) const MIN_PANE: f32 = 60. + 100. + 110. + 80. + NAME_MIN + CHROME;

#[derive(Default)]
pub(crate) struct Grid {
    heads: Vec<Head>,
    rows: Vec<Vec<Cell>>,
    /// Row order on screen.
    order: Vec<usize>,
    sort: Option<(usize, bool)>,
    name_width: f32,
    key: u64,
}

/// Lowercase with Vietnamese marks folded away, so `Ả` and `Đ` sort beside
/// `a` and `d` instead of after `z`.
pub(crate) fn sort_key(text: &str) -> String {
    text.to_lowercase()
        .nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .map(|ch| if ch == 'đ' { 'd' } else { ch })
        .collect()
}

fn compare(left: &Cell, right: &Cell) -> Ordering {
    match (left.value, right.value) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => sort_key(&left.text).cmp(&sort_key(&right.text)),
    }
}

impl Grid {
    fn reorder(&mut self) {
        self.order = (0..self.rows.len()).collect();
        if let Some((col, descending)) = self.sort {
            let rows = &self.rows;
            self.order.sort_by(|&left, &right| {
                let order = compare(&rows[left][col], &rows[right][col]);
                if descending { order.reverse() } else { order }
            });
        }
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.heads.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let head = self.heads[col_ix];
        let column = Column::new(head.0, head.0)
            .width(px(head.1.map_or(self.name_width, |width| width as f32)))
            .movable(false);
        let column = match self.sort {
            Some((col, false)) if col == col_ix => column.ascending(),
            Some((col, true)) if col == col_ix => column.descending(),
            _ => column.sortable(),
        };
        if head.1.is_some() {
            column.text_right()
        } else {
            column
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = match sort {
            ColumnSort::Ascending => Some((col_ix, false)),
            ColumnSort::Descending => Some((col_ix, true)),
            ColumnSort::Default => None,
        };
        self.reorder();
        cx.notify();
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let text = self
            .order
            .get(row_ix)
            .map(|&row| self.rows[row][col_ix].text.clone())
            .unwrap_or_default();
        div().w_full().truncate().child(text)
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let row = *self.order.get(row_ix)?;
        Some(self.rows[row][col_ix].text.clone())
    }
}

pub(crate) type Table = Entity<TableState<Grid>>;

pub(crate) fn new_table(window: &mut Window, cx: &mut App) -> Table {
    cx.new(|cx| TableState::new(Grid::default(), window, cx).col_movable(false))
}

/// Hands the table its rows, when they differ from what it holds, and returns
/// the element. `room` is the pane's width.
pub(crate) fn table(
    state: &Table,
    label: &'static str,
    heads: Vec<Head>,
    rows: Vec<Vec<Cell>>,
    room: f32,
    cx: &mut App,
) -> gpui::Div {
    let fixed: u32 = heads.iter().filter_map(|head| head.1).sum();
    let name_width = (room - fixed as f32 - CHROME).max(NAME_MIN);
    let mut hasher = DefaultHasher::new();
    heads.hash(&mut hasher);
    rows.hash(&mut hasher);
    (name_width as u32).hash(&mut hasher);
    let key = hasher.finish();
    let shown = rows.len().clamp(1, ROWS_SHOWN);
    state.update(cx, |state, cx| {
        let grid = state.delegate_mut();
        if grid.key != key {
            if grid.heads.len() != heads.len() {
                grid.sort = None;
            }
            grid.key = key;
            grid.heads = heads;
            grid.rows = rows;
            grid.name_width = name_width;
            grid.reorder();
            state.refresh(cx);
        }
    });
    // The header, the rows, and the border.
    let height = Size::Small.table_row_height() * (shown + 1) as f32 + px(4.);
    div().w_full().h(height).child(
        DataTable::new(state)
            .with_size(Size::Small)
            .accessibility_label(label),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vietnamese_names_sort_by_their_base_letters() {
        let mut names = ["zeta", "Đọc", "Ảnh", "beta"];
        names.sort_by_key(|name| sort_key(name));
        assert_eq!(names, ["Ảnh", "beta", "Đọc", "zeta"]);
    }

    #[test]
    fn a_split_pane_still_shows_every_events_column() {
        let fixed: u32 = crate::trail::EVENT_HEADS
            .iter()
            .filter_map(|head| head.1)
            .sum();
        assert_eq!(fixed as f32 + NAME_MIN + CHROME, MIN_PANE);
    }

    #[test]
    fn numbers_sort_by_value_not_text() {
        let big = Cell::number(10_000, "10.0k");
        let small = Cell::number(9, "9");
        assert_eq!(compare(&small, &big), Ordering::Less);
    }
}
