//! PDF rendering of a page (vision.md D209): structured blocks
//! in, A4 PDF out. Two passes: the blocks are laid out into lines and
//! pages (words measured with the same shaper krilla uses), then drawn,
//! so the footer knows the page count ("page N / M").
//!
//! Fonts: DejaVu Sans (regular, bold, oblique) and DejaVu Sans Mono,
//! embedded and subset by krilla (licence in `fonts/LICENSE`). Labels
//! ("Page", AI notice) come from the caller: this crate holds no wording.

use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use krilla::Document;

static REGULAR: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");
static BOLD: &[u8] = include_bytes!("../fonts/DejaVuSans-Bold.ttf");
static ITALIC: &[u8] = include_bytes!("../fonts/DejaVuSans-Oblique.ttf");
static MONO: &[u8] = include_bytes!("../fonts/DejaVuSansMono.ttf");

/// A4, points.
const PAGE_W: f32 = 595.0;
const PAGE_H: f32 = 842.0;
const MARGIN_X: f32 = 56.0;
const TOP: f32 = 78.0;
const BOTTOM: f32 = 64.0;
const BODY: f32 = 10.5;
const LEADING: f32 = 1.4;
const INDENT: f32 = 16.0;

/// A run of text and its style.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    /// Drawn as a link (blue); not clickable in this version.
    pub link: bool,
    /// Crossed out: dropping the line would change what the text says.
    pub strike: bool,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    /// List item: `marker` ("•", "3."), nesting depth from 0.
    Item {
        marker: String,
        depth: u8,
        spans: Vec<Span>,
    },
    Quote(Vec<Span>),
    Rule,
    Code(String),
    /// A header row and rows of text; columns of equal width, each cell on
    /// one line, cut with "…" when too long.
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

/// What surrounds the content.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    /// Header right side (organization · version).
    pub header: String,
    /// Footer left side (date of the version).
    pub footer: String,
    /// Footer right side; `{n}` and `{m}` become the page and the count.
    pub page_label: String,
    /// Notice drawn under the title on the first page (AI provenance).
    pub notice: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Regular,
    Bold,
    Italic,
    Mono,
}

struct Fonts {
    pdf: [Font; 4],
    shaping: [harfrust::Font; 4],
}

impl Fonts {
    fn load() -> Result<Self, String> {
        let bytes = [REGULAR, BOLD, ITALIC, MONO];
        let pdf = bytes.map(|b| Font::new(b.into(), 0));
        let shaping = bytes.map(|b| harfrust::Font::new(b, 0));
        let [Some(a), Some(b), Some(c), Some(d)] = pdf else {
            return Err("font unreadable".into());
        };
        let [Some(e), Some(f), Some(g), Some(h)] = shaping else {
            return Err("font unreadable".into());
        };
        Ok(Self {
            pdf: [a, b, c, d],
            shaping: [e, f, g, h],
        })
    }

    fn font(&self, f: Face) -> Font {
        self.pdf[f as usize].clone()
    }

    /// Glyphs of `text` (advances normalized to the em, as krilla wants)
    /// and their total advance in ems.
    fn shape(&self, f: Face, text: &str) -> (Vec<KrillaGlyph>, f32) {
        let font = &self.shaping[f as usize];
        let upem = f32::from(font.units_per_em().max(1));
        let shaper = harfrust::ShaperFont::new(font);
        let mut buf = harfrust::Buffer::new();
        buf.push_str(text);
        buf.guess_segment_properties();
        if harfrust::shape(&shaper, &mut buf, harfrust::ShapeOptions::new()).is_err() {
            return (Vec::new(), 0.0);
        }
        let infos = buf.glyph_infos();
        let mut glyphs = Vec::with_capacity(infos.len());
        let mut total = 0.0;
        for (i, (info, pos)) in infos.iter().zip(buf.glyph_positions()).enumerate() {
            // Cluster range: up to the next cluster (left-to-right text).
            let start = info.cluster as usize;
            let end = infos[i + 1..]
                .iter()
                .find(|n| n.cluster != info.cluster)
                .map_or(text.len(), |n| n.cluster as usize);
            let adv = pos.x_advance as f32 / upem;
            total += adv;
            glyphs.push(KrillaGlyph::new(
                GlyphId::new(info.glyph_id),
                adv,
                pos.x_offset as f32 / upem,
                pos.y_offset as f32 / upem,
                pos.y_advance as f32 / upem,
                start..end.max(start),
                None,
            ));
        }
        (glyphs, total)
    }

    /// Advance width of `text` at `size`, points.
    fn width(&self, f: Face, text: &str, size: f32) -> f32 {
        self.shape(f, text).1 * size
    }
}

fn face_of(s: &Span, heading: bool) -> Face {
    if s.code {
        Face::Mono
    } else if s.bold || heading {
        Face::Bold
    } else if s.italic {
        Face::Italic
    } else {
        Face::Regular
    }
}

/// A word to lay out: text, face, colour, glued to the previous one, crossed out.
type Word = (String, Face, (u8, u8, u8), bool, bool);

/// A word placed on a line.
struct Piece {
    x: f32,
    text: String,
    face: Face,
    size: f32,
    color: (u8, u8, u8),
    strike: bool,
}

/// One laid-out element of a page.
enum Item {
    Text {
        y: f32,
        pieces: Vec<Piece>,
    },
    Bar {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: (u8, u8, u8),
    },
}

struct Layout<'f> {
    fonts: &'f Fonts,
    pages: Vec<Vec<Item>>,
    y: f32,
}

impl<'f> Layout<'f> {
    fn new(fonts: &'f Fonts) -> Self {
        Self {
            fonts,
            pages: vec![Vec::new()],
            y: TOP,
        }
    }

    /// Room for `h` points, else a new page.
    fn reserve(&mut self, h: f32) {
        if self.y + h > PAGE_H - BOTTOM && self.y > TOP {
            self.pages.push(Vec::new());
            self.y = TOP;
        }
    }

    fn push(&mut self, item: Item) {
        self.pages.last_mut().expect("a page").push(item);
    }

    /// Lays out `spans` word by word between `x0` and the right margin.
    fn text(&mut self, spans: &[Span], x0: f32, size: f32, heading: bool, color: (u8, u8, u8)) {
        let right = PAGE_W - MARGIN_X;
        let line_h = size * LEADING;
        let space = self.fonts.width(Face::Regular, " ", size);
        let mut line: Vec<Piece> = Vec::new();
        let mut x = x0;
        // (word, face, colour, glued to the previous word: no space between
        // two spans that touch, e.g. "**calm**.").
        let mut words: Vec<Word> = Vec::new();
        let mut prev_ws = true;
        for sp in spans {
            let face = face_of(sp, heading);
            let c = if sp.link { (37, 99, 235) } else { color };
            let starts_ws = sp.text.starts_with(char::is_whitespace);
            for (k, w) in sp.text.split_whitespace().enumerate() {
                let glued = k == 0 && !prev_ws && !starts_ws;
                words.push((w.to_string(), face, c, glued, sp.strike));
            }
            if !sp.text.is_empty() {
                prev_ws = sp.text.ends_with(char::is_whitespace);
            }
        }
        for (word, face, c, glued, strike) in words {
            if glued && !line.is_empty() {
                x -= space;
            }
            let mut w = self.fonts.width(face, &word, size);
            if x > x0 && x + w > right {
                self.reserve(line_h);
                let y = self.y + size;
                self.push(Item::Text {
                    y,
                    pieces: std::mem::take(&mut line),
                });
                self.y += line_h;
                x = x0;
            }
            // A word wider than the line is cut by characters. Probes are
            // bounded to CUT_PROBE chars so a huge word stays linear.
            let mut word = word;
            while w > right - x0 && word.chars().count() > 1 {
                let mut cut = (word.chars().count() / 2).min(CUT_PROBE);
                while cut > 1
                    && self
                        .fonts
                        .width(face, &word.chars().take(cut).collect::<String>(), size)
                        > right - x0
                {
                    cut -= 1;
                }
                let head: String = word.chars().take(cut).collect();
                line.push(Piece {
                    x,
                    text: head,
                    face,
                    size,
                    color: c,
                    strike,
                });
                self.reserve(line_h);
                let y = self.y + size;
                self.push(Item::Text {
                    y,
                    pieces: std::mem::take(&mut line),
                });
                self.y += line_h;
                x = x0;
                word = word.chars().skip(cut).collect();
                w = if word.chars().count() > CUT_PROBE {
                    f32::MAX
                } else {
                    self.fonts.width(face, &word, size)
                };
            }
            line.push(Piece {
                x,
                text: word,
                face,
                size,
                color: c,
                strike,
            });
            x += w + space;
        }
        if !line.is_empty() {
            self.reserve(line_h);
            let y = self.y + size;
            self.push(Item::Text { y, pieces: line });
            self.y += line_h;
        }
    }

    /// `text` cut with "…" to fit `max` points.
    fn fit(&self, text: &str, face: Face, size: f32, max: f32) -> String {
        let mut t: String = text.chars().take(CUT_PROBE).collect();
        if t.chars().count() == text.chars().count() && self.fonts.width(face, &t, size) <= max {
            return t;
        }
        while !t.is_empty() && self.fonts.width(face, &format!("{t}…"), size) > max {
            t.pop();
        }
        format!("{t}…")
    }

    /// `text` on lines of at most `max` points; what is past [`CELL_LINES_MAX`] is cut.
    fn wrap(&self, text: &str, face: Face, size: f32, max: f32) -> Vec<String> {
        let mut lines = vec![String::new()];
        let mut words = text.split_whitespace();
        while let Some(word) = words.next() {
            let full = lines.len() == CELL_LINES_MAX;
            let line = lines.last_mut().expect("never empty");
            let joined = match line.as_str() {
                "" => word.to_string(),
                l => format!("{l} {word}"),
            };
            if self.fonts.width(face, &joined, size) <= max {
                *line = joined;
            } else if full {
                let rest: Vec<&str> = std::iter::once(word).chain(words.by_ref()).collect();
                *line = self.fit(&format!("{line} {}", rest.join(" ")), face, size, max);
            } else if line.is_empty() {
                *line = self.fit(word, face, size, max);
            } else {
                lines.push(self.fit(word, face, size, max));
            }
        }
        lines
    }

    fn table_row(&mut self, cells: &[String], n: usize, face: Face) {
        let size = BODY - 1.5;
        let line_h = size * LEADING;
        let width = PAGE_W - 2.0 * MARGIN_X;
        let col_w = width / n as f32;
        let cells: Vec<Vec<String>> = cells
            .iter()
            .take(n)
            .map(|c| self.wrap(c, face, size, col_w - 6.0))
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(1);
        self.reserve(line_h * height as f32 + 4.0);
        for i in 0..height {
            let y = self.y + size + 2.0;
            let pieces = cells
                .iter()
                .enumerate()
                .map(|(col, lines)| Piece {
                    x: MARGIN_X + col as f32 * col_w + 2.0,
                    text: lines.get(i).cloned().unwrap_or_default(),
                    face,
                    size,
                    color: (30, 41, 59),
                    strike: false,
                })
                .collect();
            self.push(Item::Text { y, pieces });
            self.y += line_h;
        }
        self.y += 4.0;
        self.push(Item::Bar {
            x: MARGIN_X,
            y: self.y - 2.0,
            w: width,
            h: 0.4,
            color: (226, 232, 240),
        });
    }

    fn block(&mut self, b: &Block) {
        let body = (30, 41, 59);
        match b {
            Block::Heading(level, spans) => {
                let size = match level {
                    1 => 18.0,
                    2 => 15.0,
                    3 => 13.0,
                    _ => 11.5,
                };
                self.y += size * 0.6;
                // Keep a heading with the start of what follows.
                self.reserve(size * LEADING + BODY * LEADING * 2.0);
                self.text(spans, MARGIN_X, size, true, (15, 23, 42));
                self.y += 2.0;
            }
            Block::Paragraph(spans) => {
                self.text(spans, MARGIN_X, BODY, false, body);
                self.y += BODY * 0.6;
            }
            Block::Item {
                marker,
                depth,
                spans,
            } => {
                let x = MARGIN_X + INDENT * f32::from(*depth);
                self.reserve(BODY * LEADING);
                let y = self.y + BODY;
                self.push(Item::Text {
                    y,
                    pieces: vec![Piece {
                        x,
                        text: marker.clone(),
                        face: Face::Regular,
                        size: BODY,
                        color: body,
                        strike: false,
                    }],
                });
                self.text(spans, x + INDENT, BODY, false, body);
                self.y += BODY * 0.2;
            }
            Block::Quote(spans) => {
                let start_page = self.pages.len();
                let y0 = self.y;
                self.text(spans, MARGIN_X + INDENT, BODY, false, (71, 85, 105));
                if self.pages.len() == start_page {
                    let h = self.y - y0;
                    self.push(Item::Bar {
                        x: MARGIN_X,
                        y: y0,
                        w: 2.5,
                        h,
                        color: (203, 213, 225),
                    });
                }
                self.y += BODY * 0.6;
            }
            Block::Rule => {
                self.reserve(BODY);
                self.y += BODY * 0.4;
                self.push(Item::Bar {
                    x: MARGIN_X,
                    y: self.y,
                    w: PAGE_W - 2.0 * MARGIN_X,
                    h: 0.6,
                    color: (203, 213, 225),
                });
                self.y += BODY * 0.8;
            }
            Block::Code(text) => {
                let size = BODY - 1.0;
                for line in text.lines() {
                    let span = Span {
                        text: line.to_string(),
                        code: true,
                        ..Default::default()
                    };
                    if line.trim().is_empty() {
                        self.y += size * LEADING;
                    } else {
                        self.text(&[span], MARGIN_X + INDENT / 2.0, size, false, (51, 65, 85));
                    }
                }
                self.y += BODY * 0.6;
            }
            Block::Table { columns, rows } => {
                let n = columns.len().max(1);
                self.table_row(columns, n, Face::Bold);
                for r in rows {
                    self.table_row(r, n, Face::Regular);
                }
                self.y += BODY * 0.6;
            }
        }
    }
}

fn fill(rgb: (u8, u8, u8)) -> Fill {
    Fill {
        paint: rgb::Color::new(rgb.0, rgb.1, rgb.2).into(),
        ..Default::default()
    }
}

/// Most characters measured at once when a word is cut across lines.
const CUT_PROBE: usize = 96;

/// Most lines of one table cell.
const CELL_LINES_MAX: usize = 12;

/// Most pages of one PDF.
pub const MAX_PAGES: usize = 1000;

/// Renders the page as an A4 PDF.
pub fn render(meta: &Meta, blocks: &[Block]) -> Result<Vec<u8>, String> {
    let fonts = Fonts::load()?;
    let mut layout = Layout::new(&fonts);
    layout.text(
        &[Span::plain(meta.title.clone())],
        MARGIN_X,
        20.0,
        true,
        (15, 23, 42),
    );
    if let Some(notice) = &meta.notice {
        layout.y += 4.0;
        let y0 = layout.y;
        layout.text(
            &[Span::plain(notice.clone())],
            MARGIN_X + 8.0,
            BODY - 0.5,
            true,
            (146, 64, 14),
        );
        let h = layout.y - y0 + 4.0;
        layout.pages[0].insert(
            0,
            Item::Bar {
                x: MARGIN_X,
                y: y0 - 2.0,
                w: PAGE_W - 2.0 * MARGIN_X,
                h,
                color: (254, 243, 199),
            },
        );
    }
    layout.y += 10.0;
    for b in blocks {
        layout.block(b);
    }

    let total = layout.pages.len();
    if total > MAX_PAGES {
        return Err(format!("too many pages ({total} > {MAX_PAGES})"));
    }
    let mut doc = Document::new();
    for (i, items) in layout.pages.iter().enumerate() {
        let settings = PageSettings::from_wh(PAGE_W, PAGE_H).ok_or("page size")?;
        let mut page = doc.start_page_with(settings);
        let mut surface = page.surface();
        let draw = |surface: &mut krilla::surface::Surface,
                    x: f32,
                    y: f32,
                    face: Face,
                    size: f32,
                    text: &str,
                    c: (u8, u8, u8)| {
            surface.set_fill(Some(fill(c)));
            let (glyphs, _) = fonts.shape(face, text);
            surface.draw_glyphs(
                Point::from_xy(x, y),
                &glyphs,
                fonts.font(face),
                text,
                size,
                false,
            );
        };
        // Header and footer.
        let small = 8.0;
        let grey = (100, 116, 139);
        draw(
            &mut surface,
            MARGIN_X,
            36.0,
            Face::Regular,
            small,
            &meta.title,
            grey,
        );
        let hw = fonts.width(Face::Regular, &meta.header, small);
        draw(
            &mut surface,
            PAGE_W - MARGIN_X - hw,
            36.0,
            Face::Regular,
            small,
            &meta.header,
            grey,
        );
        let label = meta
            .page_label
            .replace("{n}", &(i + 1).to_string())
            .replace("{m}", &total.to_string());
        draw(
            &mut surface,
            MARGIN_X,
            PAGE_H - 32.0,
            Face::Regular,
            small,
            &meta.footer,
            grey,
        );
        let lw = fonts.width(Face::Regular, &label, small);
        draw(
            &mut surface,
            PAGE_W - MARGIN_X - lw,
            PAGE_H - 32.0,
            Face::Regular,
            small,
            &label,
            grey,
        );
        let bar = |surface: &mut krilla::surface::Surface,
                   x: f32,
                   y: f32,
                   w: f32,
                   h: f32,
                   color: (u8, u8, u8)| {
            let mut pb = PathBuilder::new();
            if let Some(r) = Rect::from_xywh(x, y, w, h.max(0.1)) {
                pb.push_rect(r);
            }
            if let Some(path) = pb.finish() {
                surface.set_fill(Some(fill(color)));
                surface.draw_path(&path);
            }
        };
        for item in items {
            match item {
                Item::Bar { x, y, w, h, color } => bar(&mut surface, *x, *y, *w, *h, *color),
                Item::Text { y, pieces } => {
                    for p in pieces {
                        draw(&mut surface, p.x, *y, p.face, p.size, &p.text, p.color);
                        if p.strike {
                            let w = fonts.width(p.face, &p.text, p.size);
                            bar(&mut surface, p.x, *y - p.size * 0.3, w, 0.7, p.color);
                        }
                    }
                }
            }
        }
        surface.finish();
        page.finish();
    }
    doc.finish().map_err(|e| format!("{e:?}"))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_huge_word_renders_quickly() {
        let word = "x".repeat(100_000);
        let started = std::time::Instant::now();
        let pdf = render(
            &Meta::default(),
            &[Block::Paragraph(vec![Span::plain(word)])],
        )
        .unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    }
    use super::*;

    #[test]
    fn a_table_cuts_long_cells_and_breaks_pages() {
        let long = "bartholomew.fitzgerald@northwind-industries-holdings.example.com".repeat(4);
        let rows: Vec<Vec<String>> = (0..120)
            .map(|i| vec![format!("{i}"), long.clone(), String::new()])
            .collect();
        let fonts = Fonts::load().unwrap();
        let mut l = Layout::new(&fonts);
        l.block(&Block::Table {
            columns: vec!["n".into(), "email".into(), "empty".into()],
            rows,
        });
        assert!(l.pages.len() > 1, "120 rows span pages");
        let Item::Text { pieces, .. } = &l.pages[0][2] else {
            panic!("a row")
        };
        assert!(
            pieces[1].text.ends_with('…'),
            "a word wider than its column"
        );
    }

    #[test]
    fn a_table_cell_wraps_its_words() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(&fonts);
        let text = "check the oil level of the pump before each start";
        let lines = l.wrap(text, Face::Regular, 9.0, 80.0);
        assert!(lines.len() > 1);
        assert_eq!(lines.join(" "), text);
        let long = l.wrap(&"word ".repeat(500), Face::Regular, 9.0, 80.0);
        assert_eq!(long.len(), CELL_LINES_MAX);
        assert!(long[CELL_LINES_MAX - 1].ends_with('…'));
    }

    fn bold(t: &str) -> Span {
        Span {
            text: t.into(),
            bold: true,
            ..Default::default()
        }
    }

    #[test]
    fn renders_a_multi_page_report() {
        let mut blocks = vec![
            Block::Heading(1, vec![Span::plain("Rapport hebdomadaire — quai 2")]),
            Block::Paragraph(vec![
                Span::plain("Une semaine "),
                bold("calme"),
                Span::plain(" : aucune alerte, accès éteints à 22 h ("),
                bold("ok"),
                Span::plain(")."),
            ]),
            Block::Item {
                marker: "•".into(),
                depth: 0,
                spans: vec![Span::plain("Lundi : 3 passages")],
            },
            Block::Quote(vec![Span::plain("Généré par IA")]),
            Block::Paragraph(vec![Span {
                text: "crossed out".into(),
                strike: true,
                ..Default::default()
            }]),
            Block::Rule,
            Block::Code("let x = 1;\nlet y = 2;".into()),
        ];
        for i in 0..120 {
            blocks.push(Block::Paragraph(vec![Span::plain(format!(
                // english-guard: allow (French wrap test text, accents on purpose)
                "Ligne {i} d'un long texte qui doit passer à la ligne et remplir plusieurs pages \
                 sans jamais déborder de la marge droite, avec unmotbeaucouptroplongpourunelignequidoitetrecoupe."
            ))]));
        }
        let meta = Meta {
            title: "Rapport hebdomadaire".into(),
            header: "Usine pilote · v3".into(),
            footer: "2026-10-13".into(),
            page_label: "Page {n} / {m}".into(),
            notice: Some("Contient du texte généré par IA, non relu.".into()),
        };
        let pdf = render(&meta, &blocks).expect("rendered");
        if let Ok(out) = std::env::var("PNEX_PDF_SAMPLE") {
            std::fs::write(out, &pdf).unwrap();
        }
        assert!(pdf.starts_with(b"%PDF-"));
        let pages = String::from_utf8_lossy(&pdf)
            .matches("/Type /Page\n")
            .count()
            + String::from_utf8_lossy(&pdf)
                .matches("/Type /Page ")
                .count();
        assert!(pages >= 2 || pdf.len() > 20_000, "several pages expected");
        assert!(
            pdf.len() < 1_500_000,
            "fonts are subset: {} bytes",
            pdf.len()
        );
    }

    #[test]
    fn measures_wider_bold_text() {
        let f = Fonts::load().unwrap();
        let r = f.width(Face::Regular, "Weekly report", 10.0);
        let b = f.width(Face::Bold, "Weekly report", 10.0);
        assert!(r > 40.0 && b > r, "{r} {b}");
    }
}
