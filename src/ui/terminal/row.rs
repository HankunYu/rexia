//! Terminal rows in cached bands of a few rows each: an update that changes a few rows
//! repaints only their bands, and the rest replay what they drew last frame. A view per
//! row would cost more in layout every frame than it saves. The painting helpers also serve
//! panes that draw Kitty images, whose layers sit between rows' backgrounds and text.
use super::{Background, CellSize, Look, Segment, SpriteCell, paint_shine, segments};
use crate::rex::stream::{Cell, flags};
use gpui::{
    App, Bounds, Context, Font, FontStyle, FontWeight, IntoElement, Pixels, Point, Render,
    SharedString, StrikethroughStyle, Styled, TextAlign, TextRun, UnderlineStyle, Window, canvas,
    fill, point, px, size,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Rows per band.
pub(super) const BAND: usize = 16;

/// Everything a band of rows draws from.
#[derive(Clone)]
pub(super) struct BandContent {
    pub rows: Vec<Arc<[Cell]>>,
    /// The rows just above and below the band, which shape a selection's rounded corners;
    /// none unless the band has a rounded selection.
    pub neighbors: [Option<Arc<[Cell]>>; 2],
    pub look: Look,
    pub font: Font,
    pub font_size: Pixels,
    pub cell: CellSize,
    /// Whether selections draw with rounded corners.
    pub rounded: bool,
    /// The copy shine's progress and the selection's columns, while it sweeps the band.
    pub shine: Option<(f32, Option<(u16, u16)>)>,
}

fn same_row(a: &Option<Arc<[Cell]>>, b: &Option<Arc<[Cell]>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Rows compare by identity: the stream shares a row it didn't change between frames.
impl PartialEq for BandContent {
    fn eq(&self, other: &Self) -> bool {
        self.rows.len() == other.rows.len()
            && self
                .rows
                .iter()
                .zip(&other.rows)
                .all(|(a, b)| Arc::ptr_eq(a, b))
            && same_row(&self.neighbors[0], &other.neighbors[0])
            && same_row(&self.neighbors[1], &other.neighbors[1])
            && self.look == other.look
            && self.font == other.font
            && self.font_size == other.font_size
            && self.cell == other.cell
            && self.rounded == other.rounded
            && self.shine == other.shine
    }
}

#[derive(Default)]
pub(super) struct RowBand {
    content: Option<BandContent>,
    version: u64,
}

/// The next band version; no two bands ever share one.
static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

impl RowBand {
    /// Draw `content` from now on. Returns the band's version, which changes whenever what
    /// it draws does.
    ///
    /// Bands are set while their pane renders, and GPUI holds a notification sent during a
    /// draw until the next one, so notifying here would leave the band replaying its old
    /// rows for a frame, or for as long as nothing else redraws. The version goes into the
    /// id the band's cached view is kept under instead: a changed band misses its cache in
    /// the draw that changed it.
    pub fn set(&mut self, content: BandContent) -> u64 {
        if self.content.as_ref() != Some(&content) {
            self.content = Some(content);
            self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        self.version
    }
}

impl Render for RowBand {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content = self.content.clone();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                let Some(content) = content else { return };
                let cell = content.cell;
                let row_at = |index: usize| {
                    point(
                        bounds.origin.x,
                        bounds.origin.y + cell.height * index as f32,
                    )
                };
                let draws: Vec<_> = content
                    .rows
                    .iter()
                    .map(|cells| segments(cells, &content.look))
                    .collect();
                if draws
                    .iter()
                    .any(|(_, backgrounds, _)| !backgrounds.is_empty())
                {
                    window.paint_layer(bounds, |window| {
                        let row = |index: isize| -> Option<&[Cell]> {
                            match index {
                                -1 => content.neighbors[0].as_deref(),
                                i if i as usize == content.rows.len() => {
                                    content.neighbors[1].as_deref()
                                }
                                i => content.rows.get(i as usize).map(|r| &**r),
                            }
                        };
                        for (index, (_, backgrounds, _)) in draws.iter().enumerate() {
                            let at = index as isize;
                            paint_backgrounds(
                                window,
                                row_at(index),
                                backgrounds,
                                [row(at - 1), row(at), row(at + 1)],
                                cell,
                                content.rounded,
                                content.shine,
                            );
                        }
                    });
                }
                window.paint_layer(bounds, |window| {
                    let stroke = draws
                        .iter()
                        .any(|(_, _, sprites)| sprites.iter().any(|(_, s, _)| s.is_box()))
                        .then(|| box_stroke(window, cx, &content.font, content.font_size));
                    for (index, (segments, _, sprites)) in draws.into_iter().enumerate() {
                        let text = RowText {
                            segments,
                            sprites,
                            font: &content.font,
                            font_size: content.font_size,
                            cell,
                        };
                        text.paint(window, cx, row_at(index), stroke);
                    }
                });
            },
        )
        .size_full()
    }
}

/// A row's background runs at `at`, the row's left edge on the grid. `rows` are the rows
/// above, this one, and below, which a `rounded` selection's corners follow.
pub(super) fn paint_backgrounds(
    window: &mut Window,
    at: Point<Pixels>,
    backgrounds: &[Background],
    rows: [Option<&[Cell]>; 3],
    cell: CellSize,
    rounded: bool,
    shine: Option<(f32, Option<(u16, u16)>)>,
) {
    for &(start, end, bg, selected) in backgrounds {
        let area = Bounds::new(
            point(at.x + cell.width * f32::from(start), at.y),
            size(cell.width * f32::from(end - start), cell.height),
        );
        if selected && rounded {
            let corners = selection_corners(rows, start, end, cell);
            window.paint_quad(fill(area, bg).corner_radii(corners));
        } else {
            window.paint_quad(fill(area, bg));
        }
        if selected && let Some((t, span)) = shine {
            paint_shine(window, area, at.x, span, t, cell);
        }
    }
}

/// Whether column `col` of `row` is selected.
fn selected(row: Option<&[Cell]>, col: u16) -> bool {
    row.and_then(|cells| cells.get(usize::from(col)))
        .is_some_and(|cell| cell.has(flags::SELECTED))
}

/// Rounded corners for a selected run of the middle of `rows`: only the selection's outer
/// corners round, so rows that touch stay joined.
pub(super) fn selection_corners(
    rows: [Option<&[Cell]>; 3],
    start: u16,
    end: u16,
    cell: CellSize,
) -> gpui::Corners<Pixels> {
    let radius = (cell.height * 0.3).min(px(6.));
    let last = end.saturating_sub(1);
    let open = |row: Option<&[Cell]>, col: u16| {
        if selected(row, col) { px(0.) } else { radius }
    };
    gpui::Corners {
        top_left: open(rows[0], start),
        top_right: open(rows[0], last),
        bottom_left: open(rows[2], start),
        bottom_right: open(rows[2], last),
    }
}

/// A row's text and sprite cells, and the font they draw with.
pub(super) struct RowText<'a> {
    pub segments: Vec<Segment>,
    pub sprites: Vec<SpriteCell>,
    pub font: &'a Font,
    pub font_size: Pixels,
    pub cell: CellSize,
}

impl RowText<'_> {
    /// Paint at `at`, the row's left edge on the grid, with the box stroke if it's known.
    pub fn paint(self, window: &mut Window, cx: &mut App, at: Point<Pixels>, stroke: Option<f32>) {
        let cell = self.cell;
        let cell_at = |col: u16| {
            Bounds::new(
                point(at.x + cell.width * f32::from(col), at.y),
                size(cell.width, cell.height),
            )
        };
        for segment in self.segments {
            let runs: Vec<TextRun> = segment
                .runs
                .iter()
                .map(|(len, style)| TextRun {
                    len: *len,
                    font: Font {
                        // Bold is heavier than the chosen weight.
                        weight: if style.bold {
                            FontWeight((self.font.weight.0 + 300.).min(900.))
                        } else {
                            self.font.weight
                        },
                        style: if style.italic {
                            FontStyle::Italic
                        } else {
                            FontStyle::Normal
                        },
                        ..self.font.clone()
                    },
                    color: style.fg,
                    background_color: None,
                    underline: style.underline.map(|wavy| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(style.fg),
                        wavy,
                    }),
                    strikethrough: style.strike.then_some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(style.fg),
                    }),
                })
                .collect();
            let force = segment.forced.map(|_| cell.width);
            let text: SharedString = segment.text.into();
            let mut line =
                window
                    .text_system()
                    .shape_line(text.clone(), self.font_size, &runs, force);
            let bounds = cell_at(segment.col);
            if segment.fit_cell {
                if line.width > cell.width {
                    let fitted_size = self.font_size * (cell.width / line.width);
                    line = window
                        .text_system()
                        .shape_line(text, fitted_size, &runs, None);
                }
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let _ = line.paint(
                        bounds.origin,
                        cell.height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                });
            } else {
                let _ = line.paint(
                    bounds.origin,
                    cell.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
        if self.sprites.is_empty() {
            return;
        }
        let stroke = match stroke {
            Some(stroke) if self.sprites.iter().any(|(_, sprite, _)| sprite.is_box()) => stroke,
            None if self.sprites.iter().any(|(_, sprite, _)| sprite.is_box()) => {
                box_stroke(window, cx, self.font, self.font_size)
            }
            _ => 1.,
        };
        for (col, sprite, fg) in self.sprites {
            sprite.paint(cell_at(col), stroke, fg, window);
        }
    }
}

/// The width in device pixels of a light box-drawing line in `font`: Ghostty's is the
/// font's underline thickness.
pub(super) fn box_stroke(window: &Window, cx: &App, font: &Font, font_size: Pixels) -> f32 {
    let text = window.text_system();
    let resolved = text.resolve_font(font);
    let thickness = cx
        .try_global::<crate::ui::fonts::TerminalFontMetrics>()
        .map_or(0., |metrics| {
            metrics.underline_thickness(resolved, font_size)
        });
    let thickness = if thickness > 0. {
        thickness
    } else {
        f32::from(text.x_height(resolved, font_size)) * 0.15
    };
    (thickness * window.scale_factor()).ceil().max(1.)
}
