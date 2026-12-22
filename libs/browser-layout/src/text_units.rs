fn is_combining_or_extend(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
    )
}

pub(crate) fn grapheme_indices(s: &str) -> GraphemeIndices<'_> {
    GraphemeIndices { s, pos: 0 }
}

pub(crate) struct GraphemeIndices<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Iterator for GraphemeIndices<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.s.len() {
            return None;
        }
        let start = self.pos;
        let first = self.s[start..].chars().next()?;
        let mut end = start + first.len_utf8();
        while end < self.s.len() {
            let next_ch = self.s[end..].chars().next()?;
            if next_ch == '\u{200D}' {
                end += next_ch.len_utf8();
                if end < self.s.len() {
                    if let Some(after) = self.s[end..].chars().next() {
                        end += after.len_utf8();
                    }
                }
            } else if is_combining_or_extend(next_ch) {
                end += next_ch.len_utf8();
            } else {
                break;
            }
        }
        self.pos = end;
        Some((start, &self.s[start..end]))
    }
}
