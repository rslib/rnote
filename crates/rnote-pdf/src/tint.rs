/// Tinting mode for rendered PDF pages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TintMode {
    /// Original PDF colors on opaque white paper.
    #[default]
    Paper,
    /// Smart dark-mode tint: maps neutral paper/ink while preserving saturated colors.
    Tint,
    /// Full RGB inversion keeping alpha at 255.
    Invert,
}

/// Applies `mode` in-place to a BGRA pixel buffer.
pub fn apply_tint(bgra: &mut [u8], mode: TintMode) {
    match mode {
        TintMode::Paper => {}
        TintMode::Invert => {
            for px in bgra.as_chunks_mut::<4>().0 {
                px[0] = 255 - px[0];
                px[1] = 255 - px[1];
                px[2] = 255 - px[2];
                px[3] = 255;
            }
        }
        TintMode::Tint => {
            for px in bgra.as_chunks_mut::<4>().0 {
                let b = px[0];
                let g = px[1];
                let r = px[2];
                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let chroma = max_c - min_c;

                if chroma < 28 {
                    let lum = (r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8;
                    let mapped = (228 - ((lum * 198 + 127) / 255)) as u8;
                    px[0] = mapped;
                    px[1] = mapped;
                    px[2] = mapped;
                } else if min_c > 205 {
                    let scale = 220.0 / (max_c as f32);
                    px[0] = (b as f32 * scale).round() as u8;
                    px[1] = (g as f32 * scale).round() as u8;
                    px[2] = (r as f32 * scale).round() as u8;
                }
                px[3] = 255;
            }
        }
    }
}
