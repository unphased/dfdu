//! Decisions for terminal image previews. The private runtime decodes off-thread and writes
//! graphics after the UI frame.

use std::path::{Path, PathBuf};

use ratatui::layout::Rect;

pub(crate) mod runtime;

/// Intersects a requested placement with the available terminal area.
pub fn clip(requested: Rect, screen: Rect) -> Option<Rect> {
    let left = u32::from(requested.x).max(u32::from(screen.x));
    let top = u32::from(requested.y).max(u32::from(screen.y));
    let right = (u32::from(requested.x) + u32::from(requested.width))
        .min(u32::from(screen.x) + u32::from(screen.width));
    let bottom = (u32::from(requested.y) + u32::from(requested.height))
        .min(u32::from(screen.y) + u32::from(screen.height));
    (right > left && bottom > top).then(|| {
        Rect::new(
            left as u16,
            top as u16,
            (right - left) as u16,
            (bottom - top) as u16,
        )
    })
}

/// Fits on either side of the selected row, including that row on both sides.
/// Never upscales past one image pixel per screen pixel. The cell envelope rounds up
/// inside the region. Equal image scales prefer down.
pub fn fit(bounds: Rect, row: u16, image: (u32, u32), cell: (u16, u16)) -> Option<Rect> {
    if bounds.width < 2
        || row < bounds.y
        || row >= bounds.bottom()
        || image.0 == 0
        || image.1 == 0
        || cell.0 == 0
        || cell.1 == 0
    {
        return None;
    }
    let candidate = |height: u16, up: bool| {
        if height < 2 {
            return None;
        }
        let scale = (f64::from(bounds.width) * f64::from(cell.0) / f64::from(image.0))
            .min(f64::from(height) * f64::from(cell.1) / f64::from(image.1))
            .min(1.0);
        let width = ((f64::from(image.0) * scale / f64::from(cell.0))
            .ceil()
            .max(1.0) as u16)
            .min(bounds.width);
        let height = ((f64::from(image.1) * scale / f64::from(cell.1))
            .ceil()
            .max(1.0) as u16)
            .min(height);
        let y = if up { row + 1 - height } else { row };
        Some((scale, Rect::new(bounds.x, y, width, height)))
    };
    let down = candidate(bounds.bottom() - row, false);
    let up = candidate(row - bounds.y + 1, true);
    match (down, up) {
        (Some(down), Some(up)) => Some(if up.0 > down.0 { up.1 } else { down.1 }),
        (Some(value), None) | (None, Some(value)) => Some(value.1),
        (None, None) => None,
    }
}

/// Whether previews start on: in every terminal, since detection from the environment misses
/// capable terminals over ssh, unless `DFDU_IMAGE_PREVIEW` is `0`. `P` turns them off where the
/// terminal cannot show them.
pub fn starts_on(override_value: Option<&str>) -> bool {
    override_value != Some("0")
}

/// Checks the filename extension, not the contents.
pub fn is_image(path: &Path) -> bool {
    kitty_preview::is_supported_image(path)
}

/// A selected image and its placement in terminal cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    path: PathBuf,
    area: Rect,
    row: u16,
    cell_pixels: (u16, u16),
}

impl Request {
    /// The image file to show.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Request {
    pub fn new(path: PathBuf, area: Rect) -> Self {
        Self {
            path,
            area,
            row: area.y,
            cell_pixels: (10, 20),
        }
    }
}

/// What the caller should do after a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Render,
    Delete,
}

/// Tracks the current selection and invalidates work from previous selections.
#[derive(Default)]
pub struct PreviewState {
    current: Option<Request>,
    generation: u64,
}

impl PreviewState {
    pub fn select(&mut self, request: Option<Request>) -> Action {
        if self.current.as_ref().map(|r| &r.path) != request.as_ref().map(|r| &r.path) {
            self.generation = self
                .generation
                .checked_add(1)
                .expect("preview generation exhausted");
            let had_preview = self.current.is_some();
            self.current = request;
            if self.current.is_some() {
                Action::Render
            } else if had_preview {
                Action::Delete
            } else {
                Action::None
            }
        } else {
            let changed = self.current != request;
            self.current = request;
            if changed {
                Action::Render
            } else {
                Action::None
            }
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current(&self, generation: u64, request: &Request) -> bool {
        self.generation == generation
            && self
                .current
                .as_ref()
                .is_some_and(|current| current.path == request.path)
    }
}

/// Draws a thick box one cell outside `image`, kept on `buf`: the slave's sign that the image
/// shown is a near miss, not the master's file.
pub fn frame(buf: &mut ratatui::buffer::Buffer, image: Rect, style: ratatui::style::Style) {
    use ratatui::widgets::{Block, BorderType, Widget};
    let x = image.x.saturating_sub(1);
    let y = image.y.saturating_sub(1);
    let around = Rect::new(
        x,
        y,
        image.right().saturating_add(1) - x,
        image.bottom().saturating_add(1) - y,
    )
    .intersection(buf.area);
    Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(style)
        .render(around, buf);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_frame_surrounds_the_image_and_stays_on_screen() {
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;
        use ratatui::style::Style;
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 10));
        super::frame(&mut buf, Rect::new(5, 3, 4, 2), Style::default());
        let at = |buf: &Buffer, x, y| buf[(x, y)].symbol().to_string();
        assert_eq!(at(&buf, 4, 2), "┏");
        assert_eq!(at(&buf, 9, 2), "┓");
        assert_eq!(at(&buf, 4, 5), "┗");
        assert_eq!(at(&buf, 9, 5), "┛");
        assert_eq!(at(&buf, 6, 2), "━");
        assert_eq!(at(&buf, 4, 3), "┃");
        assert_eq!(at(&buf, 6, 3), " ", "the image's own cells are left alone");
        // An image in the corner: no panic, the box stays on the buffer.
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 10));
        super::frame(&mut buf, Rect::new(0, 0, 3, 2), Style::default());
        assert_eq!(at(&buf, 3, 2), "┛");
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 10));
        super::frame(&mut buf, Rect::new(17, 8, 3, 2), Style::default());
        assert_eq!(at(&buf, 16, 7), "┏");
    }

    use std::path::Path;

    use ratatui::layout::Rect;

    use super::{Action, PreviewState, Request, clip, is_image, starts_on};

    #[test]
    fn fits_pixels_and_chooses_larger_side_with_downward_ties() {
        let bounds = Rect::new(40, 2, 40, 20);
        let fit = |row, image| super::fit(bounds, row, image, (10, 20));
        // Wide images fill the width on either side, so down wins the tie.
        assert_eq!(fit(12, (800, 200)), Some(Rect::new(40, 12, 40, 5)));
        assert_eq!(fit(3, (200, 800)), Some(Rect::new(40, 3, 10, 19)));
        let up = fit(20, (200, 800)).unwrap();
        assert_eq!(up, Rect::new(40, 2, 10, 19));
        assert_eq!(up.bottom() - 1, 20, "bottom-left touches selected row");
        let down = fit(3, (800, 800)).unwrap();
        assert_eq!(down, Rect::new(40, 3, 38, 19));
        assert_eq!(down.y, 3, "top-left touches selected row");
        // Small images keep their pixel size instead of blowing up.
        assert_eq!(fit(12, (40, 40)), Some(Rect::new(40, 12, 4, 2)));
        assert_eq!(fit(20, (40, 40)), Some(Rect::new(40, 20, 4, 2)));
        assert_eq!(fit(12, (0, 800)), None);
        assert_eq!(
            super::fit(Rect::new(40, 2, 1, 20), 3, (20, 20), (10, 20)),
            None
        );
        assert_eq!(
            super::fit(Rect::new(40, 2, 40, 1), 2, (20, 20), (10, 20)),
            None
        );
    }

    #[test]
    fn clips_to_terminal_and_rejects_empty_or_offscreen() {
        let screen = Rect::new(0, 0, 80, 24);
        assert_eq!(
            clip(Rect::new(70, 20, 20, 10), screen),
            Some(Rect::new(70, 20, 10, 4))
        );
        assert_eq!(clip(Rect::new(80, 0, 1, 1), screen), None);
        assert_eq!(clip(Rect::new(0, 0, 0, 1), screen), None);
        assert_eq!(clip(Rect::new(u16::MAX, 0, 2, 1), screen), None);
    }

    #[test]
    fn previews_start_on_unless_turned_off() {
        // On everywhere, as over ssh: `P` turns it off where the terminal cannot.
        for value in [None, Some("1"), Some("other")] {
            assert!(starts_on(value));
        }
        assert!(!starts_on(Some("0")));
    }

    #[test]
    fn detects_supported_extensions() {
        for name in ["a.JPG", "a.jpeg", "a.PnG", "a.ARW", "a.PDF"] {
            assert!(is_image(Path::new(name)), "{name}");
        }
        assert!(!is_image(Path::new("a.gif")));
        assert!(!is_image(Path::new("jpg")));
    }

    #[test]
    fn state_redraws_and_deletes_and_rejects_stale_results() {
        let mut state = PreviewState::default();
        let area = Rect::new(1, 2, 10, 5);
        let first = Request::new("a.jpg".into(), area);
        let second = Request::new("b.png".into(), area);
        assert_eq!(state.select(Some(first.clone())), Action::Render);
        let token = state.generation();
        assert!(state.is_current(token, &first));
        assert_eq!(state.select(Some(first.clone())), Action::None);
        assert_eq!(state.generation(), token);
        let resized = Request::new(first.path.clone(), Rect::new(2, 3, 20, 6));
        assert_eq!(state.select(Some(resized.clone())), Action::Render);
        let resized_token = state.generation();
        assert!(state.is_current(token, &first));
        assert_eq!(resized_token, token);
        assert_eq!(state.select(Some(resized)), Action::None);
        assert_eq!(state.generation(), resized_token);
        assert_eq!(state.select(Some(second.clone())), Action::Render);
        assert!(!state.is_current(token, &first));
        let token = state.generation();
        assert_eq!(state.select(None), Action::Delete);
        assert!(!state.is_current(token, &second));
        assert_eq!(state.select(None), Action::None);
        state.select(Some(first.clone()));
        assert!(!state.is_current(1, &first));
    }
}
