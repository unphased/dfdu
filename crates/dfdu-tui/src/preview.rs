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

/// Recognizes kitty graphics terminals, with an explicit user override.
pub fn supported_terminal(
    term: Option<&str>,
    term_program: Option<&str>,
    kitty_window_id: Option<&str>,
    override_value: Option<&str>,
) -> bool {
    match override_value {
        Some("0") => false,
        Some("1") => true,
        _ => {
            term.is_some_and(|term| term.contains("kitty") || term.contains("ghostty"))
                // herdr hides the outer terminal but passes kitty graphics through.
                || matches!(term_program, Some("ghostty" | "herdr"))
                || kitty_window_id.is_some()
        }
    }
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ratatui::layout::Rect;

    use super::{Action, PreviewState, Request, clip, is_image, supported_terminal};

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
    fn capability_recognizes_terminals_and_honors_overrides() {
        for (term, program, kitty) in [
            (Some("xterm-kitty"), None, None),
            (Some("kitty-custom"), None, None),
            (Some("xterm-ghostty"), None, None),
            (Some("tmux-256color"), Some("ghostty"), None),
            (Some("xterm-256color"), Some("herdr"), None),
            (Some("screen"), None, Some("1")),
            (None, None, Some("")),
        ] {
            assert!(supported_terminal(term, program, kitty, None));
            assert!(!supported_terminal(term, program, kitty, Some("0")));
        }
        // On by default everywhere, as over ssh: `P` turns it off where the terminal cannot.
        assert!(supported_terminal(Some("xterm-256color"), None, None, None));
        assert!(supported_terminal(None, None, None, Some("1")));
        assert!(supported_terminal(None, None, None, Some("other")));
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
