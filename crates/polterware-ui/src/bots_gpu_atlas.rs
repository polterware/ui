//! The per-window texture atlas the bot shaders sample (feature `gpu-bots`).
//!
//! Every card image and every glyph piece is uploaded once into a shared atlas page, keyed by
//! `(image id, generation, kind)`. Instances carry the rectangle's origin in their header, so a
//! shader samples `atlas[origin + local texel]` and every bot binds the same texture: the
//! renderer can then merge their instances into one instanced draw instead of one per part.
//! The side buffers a card stack needs for more than [`crate::bots_gpu::MAX_INLINE_SLICES`]
//! slices go into a second, per-window data atlas the same way, one row per stack.
//!
//! Packing is a fixed-cell grid: an image takes as many [`CELL`]-sized cells as it needs, and a
//! page is a square of them. When an image does not fit, entries no frame is painting right
//! now are evicted and the pages are repacked around the entries that are; a page that is
//! empty after the sweep is reused from its first cell. Nothing ever moves an entry the frame
//! being painted already referenced (`Window::frame_id`), so the bytes already copied into the
//! scene keep pointing at their own pixels.

use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{CustomTextureId, Window};

/// Cells per atlas edge. An image rounds its width and height up to whole cells.
pub(crate) const CELL: u32 = 64;
/// The images' page side, in texels. A 40px bot's card is a single cell.
pub(crate) const IMAGE_PAGE_SIDE: u32 = 2048;
/// The overflow-slice data page side, in texels. A stack row is at most a few hundred texels.
pub(crate) const DATA_PAGE_SIDE: u32 = 1024;
/// How long an atlas rectangle stays after its last use.
pub(crate) const ATLAS_TTL: Duration = Duration::from_secs(3);

/// Which kind of pixels a key names, so a card and a glyph piece with the same numeric id do
/// not share a rectangle.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ImageKind {
    Card,
    GlyphPiece,
    SliceRow,
}

/// One image in the atlas.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct AtlasKey {
    pub(crate) image_id: u64,
    pub(crate) generation: u64,
    pub(crate) kind: ImageKind,
}

/// A page's renderer-owned texture, and the cell grid laid over it.
pub(crate) trait AtlasSink {
    type Id: Copy + Eq;

    /// Allocate a `side` × `side` RGBA8 texture, zeroed.
    fn create_page(&mut self, side: u32) -> Self::Id;
    /// Upload `height` tightly packed rows of `width` RGBA8 texels at `(x, y)`.
    fn upload(&mut self, id: Self::Id, rect: [u32; 4], pixels: &[u8]);
    /// Release a page the atlas no longer uses.
    fn drop_page(&mut self, id: Self::Id);
}

/// A [`Window`]'s renderer as an atlas sink.
pub(crate) struct WindowSink<'a> {
    pub(crate) window: &'a mut Window,
}

impl AtlasSink for WindowSink<'_> {
    type Id = CustomTextureId;

    fn create_page(&mut self, side: u32) -> Self::Id {
        let pixels = vec![0; side as usize * side as usize * 4];
        self.window.create_texture(side, side, &pixels)
    }

    fn upload(&mut self, id: Self::Id, [x, y, width, height]: [u32; 4], pixels: &[u8]) {
        self.window
            .update_texture_region(id, x, y, width, height, pixels);
    }

    fn drop_page(&mut self, id: Self::Id) {
        self.window.drop_texture(id);
    }
}

/// An in-memory sink, so the parity check packs with the same atlas the window does.
#[derive(Default)]
pub(crate) struct MemorySink {
    pub(crate) pages: Vec<MemoryPage>,
}

pub(crate) struct MemoryPage {
    pub(crate) side: u32,
    pub(crate) pixels: Vec<u8>,
}

impl AtlasSink for MemorySink {
    type Id = usize;

    fn create_page(&mut self, side: u32) -> Self::Id {
        self.pages.push(MemoryPage {
            side,
            pixels: vec![0; side as usize * side as usize * 4],
        });
        self.pages.len() - 1
    }

    fn upload(&mut self, id: Self::Id, [x, y, width, height]: [u32; 4], pixels: &[u8]) {
        let page = &mut self.pages[id];
        for row in 0..height {
            let source = row as usize * width as usize * 4;
            let target = ((y + row) as usize * page.side as usize + x as usize) * 4;
            page.pixels[target..target + width as usize * 4]
                .copy_from_slice(&pixels[source..source + width as usize * 4]);
        }
    }

    fn drop_page(&mut self, _id: Self::Id) {}
}

/// A cell grid over one page.
struct Grid {
    columns: u32,
    rows: u32,
    used: Vec<bool>,
}

impl Grid {
    fn new(side: u32) -> Self {
        let columns = side.div_ceil(CELL);
        Self {
            columns,
            rows: columns,
            used: vec![false; (columns * columns) as usize],
        }
    }

    fn clear(&mut self) {
        self.used.fill(false);
    }

    /// The first free run of `width` × `height` cells, scanning row by row.
    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        if width > self.columns || height > self.rows {
            return None;
        }
        for y in 0..=self.rows - height {
            for x in 0..=self.columns - width {
                if self.is_free(x, y, width, height) {
                    self.reserve(x, y, width, height);
                    return Some((x, y));
                }
            }
        }
        None
    }

    fn is_free(&self, x: u32, y: u32, width: u32, height: u32) -> bool {
        (y..y + height).all(|row| {
            (x..x + width).all(|column| !self.used[(row * self.columns + column) as usize])
        })
    }

    fn reserve(&mut self, x: u32, y: u32, width: u32, height: u32) {
        for row in y..y + height {
            for column in x..x + width {
                self.used[(row * self.columns + column) as usize] = true;
            }
        }
    }

    fn release(&mut self, x: u32, y: u32, width: u32, height: u32) {
        for row in y..y + height {
            for column in x..x + width {
                self.used[(row * self.columns + column) as usize] = false;
            }
        }
    }
}

/// One rectangle in a page: its pixel box and the cells it holds.
struct Entry {
    rect: [u32; 4],
    cells: [u32; 4],
    last_used: Instant,
    last_frame: u64,
}

struct Page<Id> {
    texture: Id,
    side: u32,
    grid: Grid,
    entries: HashMap<AtlasKey, Entry>,
}

/// The atlas rectangles of one window, over pages of `page_side` texels.
pub(crate) struct Atlas<Id> {
    page_side: u32,
    pages: Vec<Page<Id>>,
    last_sweep: Option<Instant>,
}

impl<Id> Atlas<Id> {
    pub(crate) fn new(page_side: u32) -> Self {
        Self {
            page_side,
            pages: Vec::new(),
            last_sweep: None,
        }
    }
}

impl<Id: Copy + Eq> Atlas<Id> {
    /// The rectangle `key` already owns, refreshing its eviction clock and frame, without
    /// asking for the pixels. This is the no-upload path a reused frame takes.
    pub fn touch(&mut self, key: &AtlasKey, now: Instant, frame: u64) -> Option<(Id, [u32; 2])> {
        for page in &mut self.pages {
            if let Some(entry) = page.entries.get_mut(key) {
                entry.last_used = now;
                entry.last_frame = frame;
                return Some((page.texture, [entry.rect[0], entry.rect[1]]));
            }
        }
        None
    }

    /// The rectangle for `key`, uploading it into a page when it is new, and the page texture it
    /// lives in. `None` when the image is larger than a page, which the caller treats as an
    /// image it cannot draw this frame.
    pub fn image(
        &mut self,
        sink: &mut impl AtlasSink<Id = Id>,
        key: AtlasKey,
        size: [u32; 2],
        pixels: &[u8],
        now: Instant,
        frame: u64,
    ) -> Option<(Id, [u32; 2])> {
        let [width, height] = size;
        if width == 0 || height == 0 || width > self.page_side || height > self.page_side {
            return None;
        }
        let cells = (width.div_ceil(CELL), height.div_ceil(CELL));
        for page in &mut self.pages {
            if let Some(entry) = page.entries.get_mut(&key) {
                entry.last_used = now;
                entry.last_frame = frame;
                return Some((page.texture, [entry.rect[0], entry.rect[1]]));
            }
        }
        let (index, x, y) = self.allocate(sink, cells, now, frame)?;
        let page = &mut self.pages[index];
        let rect = [x, y, width, height];
        sink.upload(page.texture, rect, pixels);
        page.entries.insert(
            key,
            Entry {
                rect,
                cells: [
                    x / CELL,
                    y / CELL,
                    width.div_ceil(CELL),
                    height.div_ceil(CELL),
                ],
                last_used: now,
                last_frame: frame,
            },
        );
        Some((page.texture, [x, y]))
    }

    /// A free pixel box for `cells` cells, growing the page list when every page is full and
    /// reclaiming first: entries this frame already painted stay where they are, older ones are
    /// dropped and the pages repacked around them.
    fn allocate(
        &mut self,
        sink: &mut impl AtlasSink<Id = Id>,
        cells: (u32, u32),
        now: Instant,
        frame: u64,
    ) -> Option<(usize, u32, u32)> {
        if let Some(found) = self.fit(cells) {
            return Some(found);
        }
        self.reclaim(now, frame);
        if let Some(found) = self.fit(cells) {
            return Some(found);
        }
        let texture = sink.create_page(self.page_side);
        self.pages.push(Page {
            texture,
            side: self.page_side,
            grid: Grid::new(self.page_side),
            entries: HashMap::new(),
        });
        let index = self.pages.len() - 1;
        let (column, row) = self.pages[index].grid.allocate(cells.0, cells.1)?;
        Some((index, column * CELL, row * CELL))
    }

    fn fit(&mut self, cells: (u32, u32)) -> Option<(usize, u32, u32)> {
        for (index, page) in self.pages.iter_mut().enumerate() {
            if let Some((column, row)) = page.grid.allocate(cells.0, cells.1) {
                return Some((index, column * CELL, row * CELL));
            }
        }
        None
    }

    /// Drop every entry that is not in the frame being painted and has been idle for the TTL,
    /// then repack each page's grid around the entries the frame still references. A page left
    /// empty is reused from its first cell.
    fn reclaim(&mut self, now: Instant, frame: u64) {
        for page in &mut self.pages {
            page.entries.retain(|_, entry| {
                entry.last_frame == frame
                    || now.saturating_duration_since(entry.last_used) < ATLAS_TTL
            });
            page.grid.clear();
            let mut cells: Vec<[u32; 4]> = page.entries.values().map(|entry| entry.cells).collect();
            // Reserve bigger rectangles first so a repack has the best chance of fitting.
            cells.sort_by_key(|cells| std::cmp::Reverse(cells[2] * cells[3]));
            for [x, y, width, height] in cells {
                page.grid.reserve(x, y, width, height);
            }
        }
    }

    /// Release idle textures at most once a second, so a paint of the same slot does not walk
    /// every entry.
    pub fn sweep(
        &mut self,
        sink: &mut impl AtlasSink<Id = Id>,
        now: Instant,
        ttl: Duration,
        frame: u64,
    ) {
        let due = self
            .last_sweep
            .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(1));
        if !due {
            return;
        }
        self.last_sweep = Some(now);
        for page in &mut self.pages {
            let Page { grid, entries, .. } = page;
            entries.retain(|_, entry| {
                if entry.last_frame != frame
                    && now.saturating_duration_since(entry.last_used) >= ttl
                {
                    grid.release(
                        entry.cells[0],
                        entry.cells[1],
                        entry.cells[2],
                        entry.cells[3],
                    );
                    false
                } else {
                    true
                }
            });
        }
        // A page with nothing left is released; the next image that needs room allocates a new
        // one, and the packer starts from its first cell again.
        self.pages.retain(|page| {
            if page.entries.is_empty() {
                sink.drop_page(page.texture);
                false
            } else {
                true
            }
        });
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.pages.iter().map(|page| page.entries.len()).sum()
    }

    #[cfg(test)]
    fn page_count(&self) -> usize {
        self.pages.len()
    }
}

thread_local! {
    /// One atlas pair per window id. The paint thread owns it; textures belong to the window's
    /// renderer and are dropped through that window.
    static WINDOWS: RefCell<HashMap<u64, WindowAtlases>> = RefCell::new(HashMap::new());
}

struct WindowAtlases {
    images: Atlas<CustomTextureId>,
    rows: Atlas<CustomTextureId>,
}

impl Default for WindowAtlases {
    fn default() -> Self {
        Self {
            images: Atlas::new(IMAGE_PAGE_SIDE),
            rows: Atlas::new(DATA_PAGE_SIDE),
        }
    }
}

/// The image atlas rectangle for `key`, uploading only the new `(id, generation)` sub-rect.
pub(crate) fn image(
    window: &mut Window,
    key: AtlasKey,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Option<(CustomTextureId, [u32; 2])> {
    with_images(window, |atlas, sink, now, frame| {
        atlas.image(sink, key, [width, height], pixels, now, frame)
    })
}

/// The rectangle `key` already owns in the image atlas, without resolving its pixels.
pub(crate) fn touch_image(
    window: &mut Window,
    key: AtlasKey,
) -> Option<(CustomTextureId, [u32; 2])> {
    with_images(window, |atlas, _, now, frame| atlas.touch(&key, now, frame))
}

/// The overflow-slice data atlas rectangle for `key`, one row of RGBA texels.
pub(crate) fn row(
    window: &mut Window,
    key: AtlasKey,
    width: u32,
    pixels: &[u8],
) -> Option<(CustomTextureId, [u32; 2])> {
    with_rows(window, |atlas, sink, now, frame| {
        atlas.image(sink, key, [width, 1], pixels, now, frame)
    })
}

/// The rectangle `key` already owns in the data atlas, without resolving its bytes.
pub(crate) fn touch_row(window: &mut Window, key: AtlasKey) -> Option<(CustomTextureId, [u32; 2])> {
    with_rows(window, |atlas, _, now, frame| atlas.touch(&key, now, frame))
}

fn with_images<R>(
    window: &mut Window,
    f: impl FnOnce(&mut Atlas<CustomTextureId>, &mut WindowSink<'_>, Instant, u64) -> R,
) -> R {
    let window_key = window.window_handle().window_id().as_u64();
    let frame = window.frame_id();
    let now = Instant::now();
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let atlases = windows.entry(window_key).or_default();
        f(&mut atlases.images, &mut WindowSink { window }, now, frame)
    })
}

fn with_rows<R>(
    window: &mut Window,
    f: impl FnOnce(&mut Atlas<CustomTextureId>, &mut WindowSink<'_>, Instant, u64) -> R,
) -> R {
    let window_key = window.window_handle().window_id().as_u64();
    let frame = window.frame_id();
    let now = Instant::now();
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let atlases = windows.entry(window_key).or_default();
        f(&mut atlases.rows, &mut WindowSink { window }, now, frame)
    })
}

/// Release the atlas rectangles no paint has used for the TTL.
pub(crate) fn sweep(window: &mut Window, now: Instant) {
    let window_key = window.window_handle().window_id().as_u64();
    let frame = window.frame_id();
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let Some(atlases) = windows.get_mut(&window_key) else {
            return;
        };
        let mut sink = WindowSink { window };
        atlases.images.sweep(&mut sink, now, ATLAS_TTL, frame);
        atlases.rows.sweep(&mut sink, now, ATLAS_TTL, frame);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(image_id: u64, kind: ImageKind) -> AtlasKey {
        AtlasKey {
            image_id,
            generation: 1,
            kind,
        }
    }

    fn pixels(width: u32, height: u32) -> Vec<u8> {
        vec![7; width as usize * height as usize * 4]
    }

    fn acquire(
        atlas: &mut Atlas<usize>,
        sink: &mut MemorySink,
        key: AtlasKey,
        width: u32,
        height: u32,
        now: Instant,
        frame: u64,
    ) -> Option<(usize, [u32; 2])> {
        atlas.image(
            sink,
            key,
            [width, height],
            &pixels(width, height),
            now,
            frame,
        )
    }

    #[test]
    fn cells_pack_side_by_side_and_upload_only_once() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let now = Instant::now();
        let first = acquire(
            &mut atlas,
            &mut sink,
            key(1, ImageKind::Card),
            80,
            80,
            now,
            1,
        )
        .expect("first");
        let second = acquire(
            &mut atlas,
            &mut sink,
            key(2, ImageKind::Card),
            80,
            80,
            now,
            1,
        )
        .expect("second");
        assert_eq!(sink.pages.len(), 1);
        assert_eq!(first.1, [0, 0]);
        assert_eq!(second.1, [128, 0]);
        // A second frame with the same key reuses the rectangle without a new page.
        let again = acquire(
            &mut atlas,
            &mut sink,
            key(1, ImageKind::Card),
            80,
            80,
            now,
            2,
        )
        .expect("again");
        assert_eq!(again, first);
        assert_eq!(sink.pages.len(), 1);
        assert_eq!(atlas.len(), 2);
        // The pixels landed in the page.
        assert_eq!(sink.pages[0].pixels[0], 7);
        assert_eq!(
            sink.pages[0].pixels[(128 * 4) as usize],
            7,
            "the second image starts one cell to the right"
        );
    }

    #[test]
    fn a_larger_image_takes_several_cells() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let now = Instant::now();
        let first = acquire(
            &mut atlas,
            &mut sink,
            key(1, ImageKind::Card),
            128,
            64,
            now,
            1,
        )
        .expect("first");
        let second = acquire(
            &mut atlas,
            &mut sink,
            key(2, ImageKind::Card),
            64,
            64,
            now,
            1,
        )
        .expect("second");
        assert_eq!(first.1, [0, 0]);
        assert_eq!(second.1, [128, 0], "the next free cell in the first row");
    }

    #[test]
    fn a_full_page_evicts_entries_older_frames_used_and_keeps_the_current_frame() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let start = Instant::now();
        let side = IMAGE_PAGE_SIDE.div_ceil(CELL);
        // Fill the first page with one image in every cell.
        for index in 0..side * side {
            acquire(
                &mut atlas,
                &mut sink,
                key(u64::from(index) + 1, ImageKind::Card),
                CELL,
                CELL,
                start,
                1,
            )
            .expect("fills the page");
        }
        assert_eq!(atlas.page_count(), 1);
        // Older frames' entries go when the TTL has passed, and the page is reused.
        let later = start + ATLAS_TTL;
        let last = acquire(
            &mut atlas,
            &mut sink,
            key(9999, ImageKind::Card),
            CELL,
            CELL,
            later,
            2,
        )
        .expect("after reclaim");
        assert_eq!(atlas.page_count(), 1, "the page was repacked, not appended");
        assert_eq!(last.1, [0, 0]);
        // The entry painted this frame is never moved or dropped.
        let kept = acquire(
            &mut atlas,
            &mut sink,
            key(9999, ImageKind::Card),
            CELL,
            CELL,
            later,
            2,
        )
        .expect("kept");
        assert_eq!(kept, last);
    }

    #[test]
    fn pages_grow_when_a_frame_needs_more_than_one() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let start = Instant::now();
        let side = IMAGE_PAGE_SIDE.div_ceil(CELL);
        for index in 0..side * side + 1 {
            acquire(
                &mut atlas,
                &mut sink,
                key(u64::from(index) + 1, ImageKind::Card),
                CELL,
                CELL,
                start,
                1,
            )
            .expect("same frame fills the first page");
        }
        assert_eq!(atlas.page_count(), 2);
        assert_eq!(sink.pages.len(), 2);
    }

    #[test]
    fn idle_pages_are_dropped_after_the_ttl() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let start = Instant::now();
        acquire(
            &mut atlas,
            &mut sink,
            key(1, ImageKind::Card),
            64,
            64,
            start,
            1,
        );
        atlas.sweep(&mut sink, start + Duration::from_secs(4), ATLAS_TTL, 2);
        assert_eq!(atlas.page_count(), 0);
        assert_eq!(atlas.len(), 0);
    }

    #[test]
    fn an_oversized_image_is_refused() {
        let mut sink = MemorySink::default();
        let mut atlas = Atlas::new(IMAGE_PAGE_SIDE);
        let now = Instant::now();
        assert!(
            acquire(
                &mut atlas,
                &mut sink,
                key(1, ImageKind::Card),
                IMAGE_PAGE_SIDE + 1,
                64,
                now,
                1
            )
            .is_none()
        );
    }
}
