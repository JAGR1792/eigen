//! Visualizador de espectro FFT en tiempo real alimentado por el plugin `spectrum` de GStreamer.

use egui::{pos2, vec2, Color32, Rect, Rounding, Sense, Ui, Vec2};

pub struct VisualizerState {
    pub bars: [f32; 32],
    pub peaks: [f32; 32],
}

impl Default for VisualizerState {
    fn default() -> Self {
        Self {
            bars: [0.0; 32],
            peaks: [0.0; 32],
        }
    }
}

impl VisualizerState {
    pub fn push_spectrum(&mut self, raw: &[f32]) {
        for i in 0..32 {
            let target = raw.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            if target >= self.bars[i] {
                self.bars[i] = self.bars[i] * 0.35 + target * 0.65;
            } else {
                self.bars[i] = self.bars[i] * 0.78 + target * 0.22;
            }
            if self.bars[i] >= self.peaks[i] {
                self.peaks[i] = self.bars[i];
            } else {
                self.peaks[i] = (self.peaks[i] - 0.015).max(0.0);
            }
        }
    }

    pub fn decay(&mut self) {
        for i in 0..32 {
            self.bars[i] *= 0.88;
            self.peaks[i] = (self.peaks[i] - 0.018).max(self.bars[i]);
        }
    }

    pub fn render_spectrum(&self, ui: &mut Ui, size: Vec2, accent: Color32) {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter();
        let count = self.bars.len();
        let gap = 3.0_f32;
        let bar_w = ((rect.width() - gap * (count as f32 - 1.0)) / count as f32).max(2.0);
        for i in 0..count {
            let x = rect.left() + i as f32 * (bar_w + gap);
            let h = (self.bars[i] * (rect.height() - 4.0)).max(2.0);
            let bar_rect = Rect::from_min_max(
                pos2(x, rect.bottom() - h),
                pos2(x + bar_w, rect.bottom()),
            );
            let alpha = (110.0 + self.bars[i] * 145.0).clamp(0.0, 255.0) as u8;
            let col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), alpha);
            p.rect_filled(bar_rect, Rounding::same(2.5), col);

            let peak_y = rect.bottom() - (self.peaks[i] * (rect.height() - 4.0)).max(2.0) - 2.0;
            p.rect_filled(
                Rect::from_min_size(pos2(x, peak_y.max(rect.top())), vec2(bar_w, 2.0)),
                Rounding::same(1.0),
                Color32::from_white_alpha(180),
            );
        }
    }
}
