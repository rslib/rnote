//! A board as Typst source: its lines are pictures and its cards are text of the page.

use std::fmt::Write;

use rnote_core::plot::Paint;

use super::{File, MAX_EMBEDS, MM, Parts, Piece, Setup, Writer, is_outside_link, quoted};
use crate::wire::Job;

/// The px of the text of a card.
const TEXT: f32 = 14.0;
/// Smaller words are not good to read, in pt.
const SMALLEST: f32 = 6.0;
/// The pt of a px on a page of its own, at most.
const LARGEST: f32 = 1.0;
/// The margin of the pages of a board in mm.
const SIDE: f32 = 12.0;
/// The line with the name under a board, in pt.
const NAME: f32 = 24.0;
/// Around a group on its own page, in px.
const AROUND: f32 = 8.0;

/// A board on paper. Its lengths are px of the board, from the top left of what it shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    pub title: String,
    /// It says which board it is, so it is not put in itself.
    pub place: String,
    pub size: [f32; 2],
    /// The lines under the cards, as an SVG of the whole board.
    pub under: Vec<u8>,
    pub cards: Vec<Card>,
    /// The lines over the cards.
    pub over: Vec<u8>,
    /// The name of each group and its x, y, width and height.
    pub groups: Vec<(String, [f32; 4])>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    /// x, y, width and height.
    pub at: [f32; 4],
    pub fill: Option<Paint>,
    pub border: Option<(Paint, f32)>,
    pub round: f32,
    /// An SVG between the fill and the text.
    pub back: Option<Vec<u8>>,
    pub pad: f32,
    pub is_centered: bool,
    pub parts: Vec<CardPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CardPart {
    Title(String),
    /// Small muted words.
    Small(String),
    /// Words on the fill of the page.
    Label(String),
    Text(String),
    Link(String),
    /// The Markdown of the board, or of the note at `place`.
    Markdown {
        place: String,
        text: String,
        size: f32,
    },
    Fence {
        lang: String,
        source: String,
    },
    /// The bytes of the picture and the name of its file. It takes the room that is left.
    Picture(Vec<u8>, String),
    /// The name of a file that is too much for one board.
    TooMuch(String),
}

impl CardPart {
    /// What it says, or its file.
    fn words(&self) -> &str {
        match self {
            CardPart::Title(text)
            | CardPart::Small(text)
            | CardPart::Label(text)
            | CardPart::Text(text)
            | CardPart::Link(text)
            | CardPart::Markdown { text, .. }
            | CardPart::Fence { source: text, .. }
            | CardPart::Picture(_, text)
            | CardPart::TooMuch(text) => text,
        }
    }

    /// The bytes it holds.
    pub fn weight(&self) -> usize {
        match self {
            CardPart::Picture(bytes, _) => bytes.len(),
            part => part.words().len(),
        }
    }
}

impl Sheet {
    /// All its lines, and the cards that show in this x, y, width and height.
    fn part(&self, [x, y, w, h]: [f32; 4]) -> Sheet {
        let shows = |card: &&Card| {
            let [left, top, wide, high] = card.at;
            left < x + w && left + wide > x && top < y + h && top + high > y
        };
        Sheet {
            cards: self.cards.iter().filter(shows).cloned().collect(),
            ..self.clone()
        }
    }
}

/// Where a board goes in a note.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Spot {
    Text,
    /// At the top or the bottom of a page, over all columns.
    Wide,
    /// A page of its own, turned when `true`.
    Page(bool),
}

/// The pt of a px of a board of this size in this room.
fn scale([w, h]: [f32; 2], room: [f32; 2]) -> f32 {
    (room[0] / w.max(1.0)).min(room[1] / h.max(1.0))
}

fn color(paint: Paint) -> String {
    let alpha = (paint.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("rgb(\"#{:06x}{alpha:02x}\")", paint.rgb & 0xff_ffff)
}

impl Setup {
    /// The width and height of the text of a page in pt.
    fn room(&self) -> [f32; 2] {
        let (side, top) = self.margins();
        let (w, h) = self.paper.size();
        [(w - 2.0 * side) * MM, (h - 2.0 * top - 2.0) * MM]
    }

    fn spot(&self, size: [f32; 2]) -> Spot {
        let is_good = |scale: f32| scale * TEXT >= SMALLEST;
        let [w, h] = self.room();
        let low = 0.8 * h;
        if is_good(scale(size, [self.text_width(), low])) {
            return Spot::Text;
        }
        if self.columns() > 1 && is_good(scale(size, [w, low])) {
            return Spot::Wide;
        }
        Spot::Page(scale(size, [h, w - NAME]) > scale(size, [w, h - NAME]))
    }
}

/// The pages of a board: all of it on one, and then one for each group when the setup says so.
pub fn board_to_typst(sheet: &Sheet, setup: &Setup, parts: &mut dyn Parts) -> Job {
    let mut writer = Writer::start(&sheet.title, setup, parts);
    writer.cites.level = 2;
    let whole = (String::new(), [0.0, 0.0, sheet.size[0], sheet.size[1]]);
    let groups = sheet.groups.iter().filter(|_| setup.board_groups);
    let groups = groups.map(|(name, [x, y, w, h])| {
        let at = [x - AROUND, y - AROUND, w + 2.0 * AROUND, h + 2.0 * AROUND];
        (name.clone(), at)
    });
    for (name, at @ [x, y, w, h]) in std::iter::once(whole).chain(groups) {
        let (paper_w, paper_h) = setup.paper.size();
        let [short, long] = [paper_w, paper_h].map(|mm| (mm - 2.0 * SIDE) * MM);
        let name_h = if name.is_empty() { 0.0 } else { NAME };
        let (up, side) = ([short, long - name_h], [long, short - name_h]);
        let is_flipped = scale([w, h], side) >= scale([w, h], up);
        let room = if is_flipped { side } else { up };
        let _ = write!(
            writer.out,
            "#sheet-page({is_flipped}, {SIDE}mm, {}, crop({x}, {y}, {w}, {h}, {}, [",
            quoted(&name),
            scale([w, h], room).min(LARGEST),
        );
        // The limit is for each page, as they show the same cards.
        writer.embeds = 0;
        let part = sheet.part(at);
        writer.item(0, None, &sheet.title, |w| w.sheet(0, &part));
        writer.out.push_str("]))\n");
    }
    writer.references();
    writer.job()
}

impl Writer<'_> {
    /// Puts a board in the text, or leaves it for [`Writer::put_sheets`].
    pub(super) fn board(&mut self, line: usize, sheet: &Sheet) {
        if self.places.len() >= MAX_EMBEDS || self.places.contains(&sheet.place) {
            return self.missing(line, &sheet.title);
        }
        let name = quoted(&sheet.title);
        let spot = match self.in_card {
            true => Spot::Text,
            false => self.setup.spot(sheet.size),
        };
        if spot == Spot::Text {
            let _ = write!(self.out, "#sheet-in-text({name}, ");
            self.fitted(line, sheet);
            self.out.push_str(");");
            return;
        }
        let number = self.sheets;
        self.sheets += 1;
        let _ = write!(self.out, "#sheet-at({name}, {number});");
        let piece = self.apart(|w| {
            let _ = match spot {
                Spot::Page(is_turned) => {
                    let [wide, high] = w.setup.room();
                    write!(
                        w.out,
                        "#sheet-alone({name}, {number}, {line}, {is_turned}, {wide}pt, {high}pt, "
                    )
                }
                _ => write!(w.out, "#sheet-wide({name}, {number}, {line}, "),
            };
            w.fitted(line, sheet);
            w.out.push_str(");\n\n");
        });
        self.later.push(piece);
    }

    /// Writes the boards that take a page. They stand between the blocks of the first note.
    pub(super) fn put_sheets(&mut self) {
        for piece in std::mem::take(&mut self.later) {
            self.put(&piece);
        }
    }

    /// The width, the height and the content of a board.
    fn fitted(&mut self, line: usize, sheet: &Sheet) {
        let [w, h] = sheet.size;
        let _ = write!(self.out, "{w}, {h}, [");
        let source = format!("![[{}]]", sheet.title);
        self.item(line, None, &source, |writer| writer.sheet(line, sheet));
        self.out.push(']');
    }

    fn sheet(&mut self, line: usize, sheet: &Sheet) {
        self.places.push(sheet.place.clone());
        let outer = (
            std::mem::replace(&mut self.in_card, true),
            std::mem::take(&mut self.styles),
            std::mem::take(&mut self.blocks),
            self.tall.take(),
        );
        self.lines(&sheet.under, sheet.size);
        for card in &sheet.cards {
            self.card(line, card);
        }
        self.lines(&sheet.over, sheet.size);
        (self.in_card, self.styles, self.blocks, self.tall) = outer;
        self.places.pop();
    }

    fn lines(&mut self, svg: &[u8], [w, h]: [f32; 2]) {
        if !svg.is_empty() {
            let file = self.file(svg.to_vec());
            let _ = write!(self.out, "#lines({file}, {w}, {h});");
        }
    }

    fn card(&mut self, line: usize, card: &Card) {
        let [x, y, w, h] = card.at;
        let back = card.back.clone().map(|back| self.file(back).to_string());
        let border = card.border.map(|(paint, width)| {
            let color = color(paint);
            format!("{width}pt + {color}")
        });
        let or_none = |text: Option<String>| text.unwrap_or_else(|| "none".into());
        let _ = write!(
            self.out,
            "#card({x}, {y}, {w}, {h}, fill: {}, border: {}, round: {}, back: {}, pad: {}, \
             centered: {}, fits: {})[",
            or_none(card.fill.map(color)),
            or_none(border),
            card.round,
            or_none(back),
            card.pad,
            card.is_centered,
            card.is_centered
                || card
                    .parts
                    .iter()
                    .any(|p| matches!(p, CardPart::Picture(..))),
        );
        let words: Vec<&str> = card.parts.iter().map(CardPart::words).collect();
        self.item(line, None, &words.join("\n"), |writer| {
            for part in &card.parts {
                writer.card_part(line, part, (h - 2.0 * card.pad).max(1.0));
            }
        });
        self.out.push_str("];");
    }

    fn card_part(&mut self, line: usize, part: &CardPart, room: f32) {
        let is_big = match part {
            // It is a note, not a text of the board.
            CardPart::Markdown { place, .. } => self.places.last() != Some(place),
            CardPart::Picture(..) => true,
            _ => false,
        };
        if matches!(part, CardPart::TooMuch(_)) || (is_big && self.is_full()) {
            self.failed.push(line);
            self.out.push_str("#card-small(\"Not shown\");");
            return;
        }
        let mut call = |name: &str, text: &str| {
            let _ = write!(self.out, "#{name}({});", quoted(text));
        };
        match part {
            CardPart::Title(text) => call("card-title", text),
            CardPart::Small(text) => call("card-small", text),
            CardPart::Label(text) => call("card-label", text),
            CardPart::Text(text) | CardPart::TooMuch(text) => self.text(text),
            CardPart::Link(url) if is_outside_link(url) => call("link", url),
            CardPart::Link(url) => self.text(url),
            CardPart::Markdown { place, text, size } => {
                let _ = write!(self.out, "#card-text({size})[");
                if is_big {
                    self.embeds += 1;
                    self.places.push(place.clone());
                }
                self.note(text, Some(line), None);
                if is_big {
                    self.places.pop();
                }
                self.out.push_str("];");
            }
            CardPart::Fence { lang, source } => {
                let outer = self.tall.replace(room);
                self.fence(line, lang, source, source);
                self.tall = outer;
            }
            CardPart::Picture(bytes, name) => {
                let file = self.file(bytes.clone());
                self.item(line, Some(File::Picture(file)), name, |w| {
                    let _ = write!(w.out, "#card-picture({file});");
                });
            }
        }
    }

    /// What `write` gives, not yet in its place.
    pub(super) fn apart(&mut self, write: impl FnOnce(&mut Self)) -> Piece {
        let (at, first) = (self.out.len(), self.items.len());
        write(self);
        Piece {
            source: self.out.split_off(at),
            items: first..self.items.len(),
            at,
        }
    }

    pub(super) fn put(&mut self, piece: &Piece) {
        let to = self.out.len();
        for number in piece.items.clone() {
            let item = &mut self.items[number];
            // A paper is in the list, and a board on its own page has its place later.
            if item.range.is_empty() || self.later.iter().any(|p| p.items.contains(&number)) {
                continue;
            }
            let place = |at: usize| at - piece.at + to;
            item.range = place(item.range.start)..place(item.range.end);
        }
        self.out.push_str(&piece.source);
    }
}
