use gpui::{
    App, Bounds, Font, Pixels, Point, SharedString, TextAlign, TextRun, Window, fill, font, point,
    px, rgb, size,
};
use rmpv::Value;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

pub const ROWS: usize = 13;
pub const LINE_HEIGHT: f32 = 25.;
pub const LEFT: f32 = 31.;
pub const TOP: f32 = 27.;
const FONT_SIZE: f32 = 16.;
const CURSOR: u32 = 0xd0e08d;

#[derive(Clone)]
struct Cell {
    text: SharedString,
    highlight: usize,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: " ".into(),
            highlight: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Highlight {
    foreground: Option<u32>,
    background: Option<u32>,
    reverse: bool,
    bold: bool,
    italic: bool,
}

#[derive(Clone)]
pub struct Grid {
    pub background: u32,
    foreground: u32,
    cells: Vec<Vec<Cell>>,
    highlights: HashMap<usize, Highlight>,
    cursor: (usize, usize),
    mode: String,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            background: 0x351b23,
            foreground: 0xd4bfd6,
            cells: vec![],
            highlights: HashMap::new(),
            cursor: (0, 0),
            mode: String::new(),
        }
    }
}

fn index(value: &Value) -> usize {
    value.as_u64().unwrap_or_default() as usize
}

fn color(value: &Value) -> Option<u32> {
    value.as_u64().map(|number| number as u32)
}

impl Grid {
    // ext_linegrid sends deltas, including partial rows and overlapping scroll regions.
    pub fn redraw(&mut self, events: &Value) -> bool {
        let mut flush = false;
        for group in events.as_array().into_iter().flatten() {
            let name = group[0].as_str().unwrap_or_default();
            for args in group.as_array().into_iter().flatten().skip(1) {
                match name {
                    "grid_resize" => {
                        self.cells = vec![vec![Cell::default(); index(&args[1])]; index(&args[2])]
                    }
                    "grid_clear" => self
                        .cells
                        .iter_mut()
                        .for_each(|row| row.fill(Cell::default())),
                    "grid_line" => self.line(args),
                    "grid_scroll" => self.scroll(args),
                    "grid_cursor_goto" => self.cursor = (index(&args[1]), index(&args[2])),
                    "mode_change" => self.mode = args[0].as_str().unwrap_or_default().into(),
                    "default_colors_set" => {
                        self.foreground = color(&args[0]).unwrap_or(self.foreground);
                        self.background = color(&args[1]).unwrap_or(self.background);
                    }
                    "hl_attr_define" => {
                        let attrs = &args[1];
                        self.highlights.insert(
                            index(&args[0]),
                            Highlight {
                                foreground: color(&attrs["foreground"]),
                                background: color(&attrs["background"]),
                                reverse: attrs["reverse"].as_bool().unwrap_or_default(),
                                bold: attrs["bold"].as_bool().unwrap_or_default(),
                                italic: attrs["italic"].as_bool().unwrap_or_default(),
                            },
                        );
                    }
                    "flush" => flush = true,
                    _ => {}
                }
            }
        }
        flush
    }

    fn line(&mut self, args: &Value) {
        let Some(row) = self.cells.get_mut(index(&args[1])) else {
            return;
        };
        let mut col = index(&args[2]);
        let mut highlight = 0;
        for update in args[3].as_array().into_iter().flatten() {
            if !update[1].is_nil() {
                highlight = index(&update[1]);
            }
            let end = (col + index(&update[2]).max(1)).min(row.len());
            if col >= end {
                break;
            }
            row[col..end].fill(Cell {
                text: update[0].as_str().unwrap_or_default().to_owned().into(),
                highlight,
            });
            col = end;
        }
    }

    fn scroll(&mut self, args: &Value) {
        let rows = index(&args[1])..index(&args[2]);
        let columns = index(&args[3])..index(&args[4]);
        let by = args[5].as_i64().unwrap_or_default() as isize;
        // Neovim always scrolls vertically and redraws the vacated rows separately.
        for i in 0..rows.len().saturating_sub(by.unsigned_abs()) {
            let dest = if by > 0 {
                rows.start + i
            } else {
                rows.end - i - 1
            };
            let source = dest.checked_add_signed(by).unwrap();
            for col in columns.clone() {
                self.cells[dest][col] = self.cells[source][col].clone();
            }
        }
    }

    pub fn inserting(&self) -> bool {
        self.mode.starts_with("insert") || self.mode.starts_with("replace")
    }

    pub fn accepts_text(&self) -> bool {
        self.inserting() || self.mode.starts_with("cmdline")
    }

    pub fn cursor_bounds(&self, layout: &Layout) -> Bounds<Pixels> {
        let (row, column) = self.cursor;
        Bounds::new(
            point(
                px(LEFT + layout.width * column as f32),
                px(TOP + LINE_HEIGHT * row as f32),
            ),
            size(px(layout.width), px(LINE_HEIGHT)),
        )
    }

    fn caret(&self, width: f32) -> Bounds<Pixels> {
        if self.mode.starts_with("replace") {
            Bounds::new(point(px(0.), px(20.)), size(px(width), px(3.)))
        } else {
            Bounds::new(point(px(0.), px(2.)), size(px(2.), px(21.)))
        }
    }

    pub fn paint(&self, layout: &Layout, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let bar = self.accepts_text();
        for (row, cells) in self.cells.iter().enumerate() {
            for (col, cell) in cells.iter().enumerate() {
                // An empty grid cell is the second half of a wide glyph.
                if cell.text.is_empty() {
                    continue;
                }
                let wide = cells.get(col + 1).is_some_and(|next| next.text.is_empty());
                let cursor = (row, col) == self.cursor;
                let style = self
                    .highlights
                    .get(&cell.highlight)
                    .copied()
                    .unwrap_or_default();
                let mut fg = style.foreground.unwrap_or(self.foreground);
                let mut bg = style.background.unwrap_or(self.background);
                if style.reverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cursor && !bar {
                    fg = self.background;
                    bg = CURSOR;
                }
                let position =
                    origin + point(px(col as f32 * layout.width), px(row as f32 * LINE_HEIGHT));
                if bg != self.background {
                    let (offset, height) = if cursor { (2., 21.) } else { (0., LINE_HEIGHT) };
                    let rect = Bounds::new(
                        position + point(px(0.), px(offset)),
                        size(
                            px(if wide {
                                2. * layout.width
                            } else {
                                layout.width
                            }),
                            px(height),
                        ),
                    );
                    window.paint_quad(fill(rect, rgb(bg)));
                }
                if cell.text.as_ref() != " " {
                    let mut font = layout.font.clone();
                    if style.bold {
                        font = font.bold();
                    }
                    if style.italic {
                        font = font.italic();
                    }
                    let run = TextRun {
                        len: cell.text.len(),
                        font,
                        color: rgb(fg).into(),
                        ..Default::default()
                    };
                    let line = window.text_system().shape_line(
                        cell.text.clone(),
                        px(FONT_SIZE),
                        &[run],
                        None,
                    );
                    let _ =
                        line.paint(position, px(LINE_HEIGHT), TextAlign::Left, None, window, cx);
                }
                if cursor && bar {
                    let mut rect = self.caret(layout.width);
                    rect.origin += position;
                    window.paint_quad(fill(rect, rgb(CURSOR)));
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct Layout {
    pub font: Font,
    width: f32,
}

impl Layout {
    pub fn new(window: &Window, cx: &App) -> Self {
        let names = cx.text_system().all_font_names();
        let family = [
            "Maple Mono NR NF",
            "Maple Mono NF",
            "Berkeley Mono",
            "Menlo",
            "Consolas",
            "DejaVu Sans Mono",
        ]
        .into_iter()
        .find(|name| names.iter().any(|n| n == name))
        .unwrap_or("monospace");
        let font = font(family);
        let system = window.text_system();
        let width =
            f32::from(system.em_layout_width(system.resolve_font(&font), px(FONT_SIZE))).max(1.);
        Self { font, width }
    }

    pub fn columns(&self) -> usize {
        ((704. - 2. * LEFT) / self.width) as usize
    }

    pub fn cell(&self, point: Point<Pixels>) -> (usize, usize) {
        let row = ((f32::from(point.y) - TOP) / LINE_HEIGHT) as usize;
        let col = ((f32::from(point.x) - LEFT) / self.width) as usize;
        (row.min(ROWS - 1), col.min(self.columns() - 1))
    }
}
