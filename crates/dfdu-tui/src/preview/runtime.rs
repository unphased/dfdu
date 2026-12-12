//! Image work stays off the UI thread. Only the loop writes the completed stream.

use std::io::{self, IsTerminal, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crossbeam_channel::{Receiver, Sender, bounded, never};
use ratatui::layout::Rect;

use super::{PreviewState, Request, clip, fit, is_image, starts_on};
use crate::app::App;
use crate::app::views::{self, View};

/// One id for this browser's image and all its placements.
const IMAGE_ID: u32 = 0x6466_6475;
pub(crate) const THREAD_NAME: &str = "dfdu-image-preview";

/// Whether previews are on for this process: `DFDU_IMAGE_PREVIEW` at first, then `P`. Kept
/// here so a browser reopened (go to a folder, another root) keeps the choice.
pub(crate) fn wanted() -> bool {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let on = starts_on(std::env::var("DFDU_IMAGE_PREVIEW").ok().as_deref());
        WANTED.store(on, std::sync::atomic::Ordering::Relaxed);
    });
    WANTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Records `P`'s choice for browsers opened later.
pub(crate) fn set_wanted(on: bool) {
    let _ = wanted();
    WANTED.store(on, std::sync::atomic::Ordering::Relaxed);
}

static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Also used by terminal restoration and the panic hook, before leaving the screen.
pub(crate) fn delete_terminal_image() {
    if io::stdout().is_terminal() {
        let mut out = io::stdout().lock();
        let _ = out.write_all(&kitty_preview::delete_image(IMAGE_ID));
        let _ = out.flush();
    }
}

/// Beside the selected row's rendered name. No remote paths are opened.
pub(crate) fn request(app: &App, screen: Rect) -> Option<Request> {
    if !app.preview
        || !app.session.outside.local
        || app.session.from_file.is_some()
        || views::current(app) != View::Files
        || app.areas.overlay.is_some()
        || app.areas.debug.is_some()
        || app.quit
        || app.reopen.is_some()
    {
        return None;
    }
    let (path, is_dir) = dfdu_session::selected_path::selected(&app.session)?;
    let path = path.to_local();
    if is_dir || !is_image(&path) {
        return None;
    }
    // Keep the selection alive even when the frame has no room for its placement.
    let (x, y) = app.areas.preview_anchor.unwrap_or_default();
    let area = clip(app.areas.preview_bounds, screen)
        .filter(|bounds| {
            x >= bounds.x && x < bounds.right() && y >= bounds.y && y < bounds.bottom()
        })
        .filter(|_| app.areas.preview_anchor.is_some())
        .map(|bounds| Rect::new(x, bounds.y, bounds.right() - x, bounds.height))
        .unwrap_or_default();
    let cell_pixels = ratatui::crossterm::terminal::window_size()
        .ok()
        .and_then(|size| {
            let width = size.width.checked_div(size.columns)?;
            let height = size.height.checked_div(size.rows)?;
            (width > 0 && height > 0).then_some((width, height))
        })
        .unwrap_or((10, 20));
    Some(Request {
        path,
        area,
        row: y,
        cell_pixels,
    })
}

struct Job {
    generation: u64,
    request: Request,
}

pub(crate) struct Decoded {
    job: Job,
    upload: Option<kitty_preview::ImageUpload>,
}

/// One in-flight decode, no queued obsolete work, and one stream awaiting a draw. Dropping never
/// waits for a decoder: it cannot write to the terminal, even after the browser has left.
pub(crate) struct Preview<W: Write> {
    out: W,
    state: PreviewState,
    work: Option<Sender<Job>>,
    results: Receiver<Decoded>,
    busy: bool,
    attempted: bool,
    cached: Option<kitty_preview::ImageUpload>,
    dimensions: Option<(u32, u32)>,
    uploaded: bool,
    placement: Option<Rect>,
}

impl<W: Write> Preview<W> {
    pub(crate) fn new(out: W, enabled: bool) -> io::Result<Self> {
        if enabled {
            Self::with_decoder(out, |request| {
                kitty_preview::upload_image(&request.path, IMAGE_ID).ok()
            })
        } else {
            Ok(Self {
                out,
                state: PreviewState::default(),
                work: None,
                results: never(),
                busy: false,
                attempted: false,
                cached: None,
                dimensions: None,
                uploaded: false,
                placement: None,
            })
        }
    }

    fn with_decoder(
        out: W,
        decode: impl Fn(&Request) -> Option<kitty_preview::ImageUpload> + Send + 'static,
    ) -> io::Result<Self> {
        let (work, jobs) = bounded::<Job>(1);
        let (done, results) = bounded(1);
        std::thread::Builder::new()
            .name(THREAD_NAME.into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    // The decoder has no terminal or preview-state access.
                    let upload = catch_unwind(AssertUnwindSafe(|| decode(&job.request)))
                        .ok()
                        .flatten();
                    if done.send(Decoded { job, upload }).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            out,
            state: PreviewState::default(),
            work: Some(work),
            results,
            busy: false,
            attempted: false,
            cached: None,
            dimensions: None,
            uploaded: false,
            placement: None,
        })
    }

    pub(crate) fn results(&self) -> &Receiver<Decoded> {
        &self.results
    }

    /// Completion wakes the loop but never writes before the next terminal draw.
    pub(crate) fn complete(&mut self, decoded: Decoded) {
        self.busy = false;
        if self
            .state
            .is_current(decoded.job.generation, &decoded.job.request)
        {
            self.cached = decoded.upload;
        }
    }

    /// Where the image for `request` sits: only once it is uploaded for that same path.
    pub(crate) fn planned(&self, request: &Request) -> Option<Rect> {
        let current = self.state.current.as_ref()?;
        if !self.uploaded || current.path != request.path {
            return None;
        }
        fit(
            request.area,
            request.row,
            self.dimensions?,
            request.cell_pixels,
        )
    }

    /// Where the image was last placed.
    pub(crate) fn placement(&self) -> Option<Rect> {
        self.placement
    }

    pub(crate) fn after_draw(&mut self, request: Option<Request>) -> io::Result<()> {
        let request = request.filter(|_| self.work.is_some());
        let generation = self.state.generation();
        self.state.select(request.clone());
        if self.state.generation() != generation {
            self.cached = None;
            self.attempted = false;
            self.delete_uploaded()?;
        }
        if let Some(upload) = self.cached.take() {
            // A partial upload still needs cleanup if writing fails.
            self.uploaded = true;
            self.out.write_all(&upload.stream)?;
            self.out.flush()?;
            self.dimensions = Some(upload.dimensions);
        }
        let placement = request.as_ref().and_then(|request| {
            fit(
                request.area,
                request.row,
                self.dimensions?,
                request.cell_pixels,
            )
        });
        if placement != self.placement {
            if let Some(area) = placement {
                let stream = kitty_preview::place_image(
                    usize::from(area.width),
                    usize::from(area.height),
                    usize::from(area.x),
                    usize::from(area.y),
                    IMAGE_ID,
                )
                .map_err(|err| io::Error::other(err.to_string()))?;
                self.out.write_all(&stream)?;
            } else {
                self.out.write_all(&kitty_preview::hide_image(IMAGE_ID))?;
            }
            self.out.flush()?;
            self.placement = placement;
        }
        if !self.busy
            && !self.attempted
            && let Some(request) = request
        {
            let job = Job {
                generation: self.state.generation(),
                request,
            };
            if self
                .work
                .as_ref()
                .is_some_and(|work| work.send(job).is_ok())
            {
                self.busy = true;
                self.attempted = true;
            } else {
                self.work = None;
                self.results = never();
            }
        }
        Ok(())
    }

    pub(crate) fn disable(&mut self) -> io::Result<()> {
        self.work = None;
        self.results = never();
        self.clear()
    }

    /// Invalidate unfinished work as well as deleting a visible placement.
    pub(crate) fn clear(&mut self) -> io::Result<()> {
        self.state.select(None);
        self.cached = None;
        self.attempted = false;
        self.delete_uploaded()
    }

    fn delete_uploaded(&mut self) -> io::Result<()> {
        self.dimensions = None;
        self.placement = None;
        if self.uploaded {
            self.out.write_all(&kitty_preview::delete_image(IMAGE_ID))?;
            self.out.flush()?;
            self.uploaded = false;
        }
        Ok(())
    }
}

impl<W: Write> Drop for Preview<W> {
    fn drop(&mut self) {
        // The panic hook clears graphics before restoring the alternate screen.
        if !std::thread::panicking() {
            let _ = self.clear();
        }
    }
}

#[cfg(test)]
mod tests;
