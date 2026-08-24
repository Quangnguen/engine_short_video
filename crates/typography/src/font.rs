use rustybuzz::{Face, UnicodeBuffer};

pub struct Font {
    data: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    pub cap_height: f32,
    pub x_height: f32,
    pub line_gap: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct PlacedGlyph {
    pub gid: u16,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
    pub cluster: u32,
}

impl Font {
    pub fn load(bytes: &[u8]) -> Option<Font> {
        // validate parseable up front
        Face::from_slice(bytes, 0)?;
        Some(Font { data: bytes.to_vec() })
    }

    fn face(&self) -> Face<'_> {
        Face::from_slice(&self.data, 0).expect("validated in load")
    }

    /// Re-parse as a raw ttf_parser::Face (for outlining). Cheap; validated in `load`.
    pub fn parse_face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.data, 0).expect("validated in load")
    }

    pub fn metrics(&self, size: f32) -> Metrics {
        let face = self.face();
        let s = size / face.units_per_em() as f32;
        // cap/x height may be absent from OS/2; fall back to ascent ratios.
        let cap = face.capital_height().map(|v| v as f32).unwrap_or(face.ascender() as f32 * 0.7);
        let xh = face.x_height().map(|v| v as f32).unwrap_or(face.ascender() as f32 * 0.5);
        Metrics {
            ascent: face.ascender() as f32 * s,
            descent: (-face.descender() as f32) * s, // descender is negative in font units
            cap_height: cap * s,
            x_height: xh * s,
            line_gap: face.line_gap() as f32 * s,
        }
    }

    /// Shape `text` at `size` via rustybuzz. Returns placed glyphs with pen x + shaping offsets,
    /// Y flipped so +Y is downward (screen space).
    pub fn shape(&self, text: &str, size: f32) -> Vec<PlacedGlyph> {
        let face = self.face();
        let scale = size / face.units_per_em() as f32;
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let glyphs = rustybuzz::shape(&face, &[], buffer);
        let infos = glyphs.glyph_infos();
        let positions = glyphs.glyph_positions();
        let mut pen_x = 0.0f32;
        let mut out = Vec::with_capacity(infos.len());
        for (info, pos) in infos.iter().zip(positions.iter()) {
            out.push(PlacedGlyph {
                gid: info.glyph_id as u16,
                x: pen_x + pos.x_offset as f32 * scale,
                y: -(pos.y_offset as f32) * scale, // flip Y to screen space
                advance: pos.x_advance as f32 * scale,
                cluster: info.cluster,
            });
            pen_x += pos.x_advance as f32 * scale;
        }
        out
    }
}
