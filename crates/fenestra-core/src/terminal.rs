//! The terminal's screen state, kept apart from any drawing code. A front
//! end feeds it bytes from the shell and draws [`Screen`] however it likes.

use std::num::NonZeroU16;
pub use vt100::Color;

fn nz(n: u16, min: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(min)).unwrap_or(NonZeroU16::MIN)
}

pub struct Terminal {
    parser: vt100::Parser,
    /// How many lines the view is scrolled back into history.
    scroll: usize,
}

/// One cell, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub wide: bool,
}

pub struct Snapshot {
    pub rows: Vec<Vec<Cell>>,
    /// Row and column of the cursor, when it should show.
    pub cursor: Option<(u16, u16)>,
}

impl Terminal {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: vt100::Parser::new(nz(rows, 2), nz(cols, 10), 5000),
            scroll: 0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        if self.scroll > 0 {
            // New output pulls the view back to the bottom, like most terminals.
            self.scroll = 0;
            self.parser.screen_mut().set_scrollback(0);
        }
    }

    pub fn size(&self) -> (u16, u16) {
        let (r, c) = self.parser.screen().size();
        (r.get(), c.get())
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(nz(rows, 2), nz(cols, 10));
    }

    /// Scrolls the view by `lines` (positive goes back in history).
    pub fn scroll_by(&mut self, lines: i32) {
        let next = (self.scroll as i64 + lines as i64).max(0) as usize;
        self.parser.screen_mut().set_scrollback(next);
        self.scroll = self.parser.screen().scrollback();
    }

    pub fn scrolled(&self) -> bool {
        self.scroll > 0
    }

    /// Arrow keys send different bytes when an app like `vim` asks for it.
    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    pub fn contents(&self) -> String {
        self.parser.screen().contents()
    }

    pub fn snapshot(&self) -> Snapshot {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let mut out = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut line = Vec::with_capacity(cols as usize);
            for c in 0..cols {
                match screen.cell(r, c) {
                    Some(cell) if cell.is_wide_continuation() => continue,
                    Some(cell) => line.push(Cell {
                        text: if cell.has_contents() {
                            cell.contents().to_string()
                        } else {
                            " ".into()
                        },
                        fg: cell.fgcolor(),
                        bg: cell.bgcolor(),
                        bold: cell.bold(),
                        italic: cell.italic(),
                        underline: cell.underline(),
                        inverse: cell.inverse(),
                        wide: cell.is_wide(),
                    }),
                    None => {}
                }
            }
            out.push(line);
        }
        let cursor = if screen.hide_cursor() || self.scroll > 0 {
            None
        } else {
            Some(screen.cursor_position())
        };
        Snapshot { rows: out, cursor }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_text_and_colours() {
        let mut t = Terminal::new(4, 20);
        t.feed(b"hello\r\n\x1b[31mred\x1b[0m");
        let s = t.snapshot();
        assert_eq!(s.rows.len(), 4);
        assert_eq!(s.rows[0][0].text, "h");
        assert_eq!(s.rows[1][0].fg, Color::Idx(1));
        assert_eq!(s.cursor, Some((1, 3)));
        t.resize(10, 40);
        assert_eq!(t.size(), (10, 40));
    }

    #[test]
    fn scrolls_back() {
        let mut t = Terminal::new(3, 10);
        for i in 0..10 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        t.scroll_by(2);
        assert!(t.scrolled());
        assert!(t.snapshot().cursor.is_none());
        t.feed(b"x");
        assert!(!t.scrolled());
    }
}
