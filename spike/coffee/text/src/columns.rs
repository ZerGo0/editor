use unicode_segmentation::UnicodeSegmentation;

pub const TAB_COLUMNS: usize = 4;

pub struct Columns<F> {
    pub cell: f32,
    pub measure: F,
}

impl Columns<fn(&str) -> f32> {
    pub fn counted() -> Self {
        Self { cell: 1.0, measure: |text| text.graphemes(true).count() as f32 }
    }
}

impl<F: Fn(&str) -> f32> Columns<F> {
    pub fn advance(&self, mut pen: f32, text: &str) -> f32 {
        for (i, part) in text.split('\t').enumerate() {
            if i > 0 {
                let stop = self.cell * TAB_COLUMNS as f32;
                pen = ((pen / stop + 0.001).floor() + 1.0) * stop;
            }
            pen += self.width(part);
        }
        pen
    }

    pub fn x_at(&self, text: &str, byte: usize) -> f32 {
        self.advance(0.0, &text[..byte])
    }

    pub fn byte_at(&self, text: &str, x: f32) -> usize {
        let mut pen = 0.0;
        for (at, grapheme) in text.grapheme_indices(true) {
            let next = self.advance(pen, grapheme);
            if x < (pen + next) / 2.0 {
                return at;
            }
            pen = next;
        }
        text.len()
    }

    fn width(&self, text: &str) -> f32 {
        if text.is_ascii() { text.len() as f32 * self.cell } else { (self.measure)(text) }
    }
}
