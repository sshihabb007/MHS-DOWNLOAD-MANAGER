//! 60fps 120-sample speed sparkline ring buffer with auto-scaled peak & gradient polygon fill.

use std::fmt::Write as _;

use mhs_core::format::{
    SPEED_UNIT_BITS_PER_SEC, SPEED_UNIT_BYTES_PER_SEC, format_speed_with_suffix,
};

use super::{DrawList, PointF, RectF, TextDrawStyle, ThemeColor};
use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

/// Fixed ring-buffer sample count (`120` samples = 2 seconds at 60 Hz or 2 minutes at 1 Hz).
pub const SPARKLINE_SAMPLE_CAPACITY: usize = 120;

/// Display unit toggle for speed labels across sparkline and grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SpeedUnit {
    #[default]
    MegaBytesPerSec,
    MegaBitsPerSec,
}

impl SpeedUnit {
    #[inline]
    pub const fn as_mhs_unit_str(self) -> &'static str {
        match self {
            Self::MegaBytesPerSec => SPEED_UNIT_BYTES_PER_SEC,
            Self::MegaBitsPerSec => SPEED_UNIT_BITS_PER_SEC,
        }
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::MegaBytesPerSec => "MBps",
            Self::MegaBitsPerSec => "Mbps",
        }
    }

    #[inline]
    pub const fn toggled(self) -> Self {
        match self {
            Self::MegaBytesPerSec => Self::MegaBitsPerSec,
            Self::MegaBitsPerSec => Self::MegaBytesPerSec,
        }
    }
}

/// Zero-allocation byte-per-second formatter matching `mhs_core::format::format_speed_with_suffix`.
pub fn write_formatted_speed(out: &mut impl std::fmt::Write, bps: f64, unit: SpeedUnit) {
    if !bps.is_finite() || bps <= 1.0 {
        let _ = out.write_str(match unit {
            SpeedUnit::MegaBytesPerSec => "0 B/s",
            SpeedUnit::MegaBitsPerSec => "0 bps",
        });
        return;
    }
    match unit {
        SpeedUnit::MegaBitsPerSec => {
            let bits = bps * 8.0;
            if bits < 1000.0 {
                let _ = write!(out, "{bits:.0} bps");
            } else {
                let kbps = bits / 1000.0;
                if kbps < 1000.0 {
                    let _ = write!(out, "{kbps:.1} Kbps");
                } else {
                    let mbps = kbps / 1000.0;
                    if mbps < 1000.0 {
                        let _ = write!(out, "{mbps:.2} Mbps");
                    } else {
                        let gbps = mbps / 1000.0;
                        let _ = write!(out, "{gbps:.2} Gbps");
                    }
                }
            }
        }
        SpeedUnit::MegaBytesPerSec => {
            if bps < 1024.0 {
                let _ = write!(out, "{bps:.0} B/s");
            } else {
                let kb = bps / 1024.0;
                if kb < 1024.0 {
                    let _ = write!(out, "{kb:.1} KB/s");
                } else {
                    let mb = kb / 1024.0;
                    if mb < 1024.0 {
                        let _ = write!(out, "{mb:.2} MB/s");
                    } else {
                        let gb = mb / 1024.0;
                        let _ = write!(out, "{gb:.2} GB/s");
                    }
                }
            }
        }
    }
}

/// Fixed-capacity 120-sample ring buffer & retained sparkline visualizer.
#[derive(Debug, Clone)]
pub struct SpeedSparkline {
    samples: [f64; SPARKLINE_SAMPLE_CAPACITY],
    write_idx: usize,
    len: usize,
    unit: SpeedUnit,
}

impl Default for SpeedSparkline {
    fn default() -> Self {
        Self::new(SpeedUnit::MegaBytesPerSec)
    }
}

impl SpeedSparkline {
    pub fn new(unit: SpeedUnit) -> Self {
        Self {
            samples: [0.0; SPARKLINE_SAMPLE_CAPACITY],
            write_idx: 0,
            len: 0,
            unit,
        }
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        SPARKLINE_SAMPLE_CAPACITY
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub const fn unit(&self) -> SpeedUnit {
        self.unit
    }

    #[inline]
    pub fn set_unit(&mut self, unit: SpeedUnit) {
        self.unit = unit;
    }

    #[inline]
    pub fn toggle_unit(&mut self) -> SpeedUnit {
        self.unit = self.unit.toggled();
        self.unit
    }

    /// Pushes one instantaneous throughput reading (bytes/sec) into the 120-sample ring buffer.
    #[inline]
    pub fn push_sample(&mut self, bps: f64) {
        let safe = if bps.is_finite() && bps > 0.0 {
            bps
        } else {
            0.0
        };
        self.samples[self.write_idx] = safe;
        self.write_idx = (self.write_idx + 1) % SPARKLINE_SAMPLE_CAPACITY;
        if self.len < SPARKLINE_SAMPLE_CAPACITY {
            self.len += 1;
        }
    }

    /// Returns the most recently pushed speed in bytes/sec (`0.0` when empty).
    #[inline]
    pub fn latest_bps(&self) -> f64 {
        if self.len == 0 {
            return 0.0;
        }
        let prev = if self.write_idx == 0 {
            SPARKLINE_SAMPLE_CAPACITY - 1
        } else {
            self.write_idx - 1
        };
        self.samples[prev]
    }

    /// Returns the maximum speed sample currently retained in the ring buffer.
    pub fn peak_bps(&self) -> f64 {
        let mut peak = 0.0f64;
        for i in 0..self.len {
            let idx = self.oldest_offset(i);
            if self.samples[idx] > peak {
                peak = self.samples[idx];
            }
        }
        peak
    }

    /// Auto-scaled chart ceiling (never below `1024.0` B/s so zero-throughput graphs stay well-defined).
    #[inline]
    pub fn scaled_peak_bps(&self) -> f64 {
        self.peak_bps().max(1024.0)
    }

    #[inline]
    fn oldest_offset(&self, chronological_idx: usize) -> usize {
        if self.len < SPARKLINE_SAMPLE_CAPACITY {
            chronological_idx
        } else {
            (self.write_idx + chronological_idx) % SPARKLINE_SAMPLE_CAPACITY
        }
    }

    /// Returns retained samples in chronological order (oldest -> newest).
    pub fn samples_chronological(&self) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.len);
        for i in 0..self.len {
            out.push(self.samples[self.oldest_offset(i)]);
        }
        out
    }

    /// Formats a throughput value in the selected [`SpeedUnit`].
    pub fn format_speed(bps: f64, unit: SpeedUnit) -> String {
        if !bps.is_finite() || bps <= 1.0 {
            return match unit {
                SpeedUnit::MegaBytesPerSec => "0 B/s".to_string(),
                SpeedUnit::MegaBitsPerSec => "0 bps".to_string(),
            };
        }
        let formatted = format_speed_with_suffix(bps, unit.as_mhs_unit_str(), true);
        if formatted.is_empty() {
            "0 B/s".to_string()
        } else {
            formatted
        }
    }

    /// Formats `"Peak: <value>"` using the active [`SpeedUnit`].
    pub fn format_peak_label(&self) -> String {
        let mut s = String::with_capacity(28);
        let _ = write!(s, "Peak: ");
        write_formatted_speed(&mut s, self.peak_bps(), self.unit);
        s
    }

    /// Returns the clickable unit-toggle pill rectangle within `bounds`.
    pub fn unit_toggle_rect(&self, bounds: RectF) -> RectF {
        let pill_w = 64.0f32.min((bounds.width - 16.0).max(0.0));
        RectF::new(
            (bounds.right() - pill_w - 10.0).max(bounds.x),
            bounds.y + 8.0,
            pill_w,
            20.0,
        )
    }

    /// Emits card background, gridlines, gradient-layered filled area polygon, polyline, and labels.
    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 12.0 || bounds.height < 12.0 {
            return;
        }

        draw_list.fill_rounded_rect(bounds, 8.0, ColorToken::BackgroundCard);
        draw_list.stroke_rounded_rect(bounds, 8.0, 1.0, ColorToken::Border);

        let header_h = 28.0f32.min(bounds.height * 0.35);
        let plot = RectF::from_ltrb(
            bounds.x + 10.0,
            bounds.y + header_h + 4.0,
            (bounds.right() - 10.0).max(bounds.x + 12.0),
            (bounds.bottom() - 10.0).max(bounds.y + header_h + 6.0),
        );

        let peak = self.scaled_peak_bps();

        // Header labels: current speed + peak + unit pill
        let label_style = TextDrawStyle::default()
            .with_size(11.5)
            .with_weight(600)
            .with_alignment(TextAlignment::Leading);
        let peak_style = TextDrawStyle::default()
            .with_size(11.0)
            .with_weight(500)
            .with_alignment(TextAlignment::Trailing);

        let toggle_rect = self.unit_toggle_rect(bounds);
        let cur_rect = RectF::new(
            bounds.x + 10.0,
            bounds.y + 6.0,
            (bounds.width * 0.42).max(40.0),
            22.0,
        );
        let peak_rect = RectF::from_ltrb(
            cur_rect.right() + 4.0,
            bounds.y + 6.0,
            (toggle_rect.x - 6.0).max(cur_rect.right() + 8.0),
            bounds.y + 28.0,
        );

        draw_list.draw_text_fmt(
            cur_rect,
            label_style,
            ColorToken::TextPrimary,
            format_args!(
                "Speed: {}",
                Self::format_speed(self.latest_bps(), self.unit)
            ),
        );
        draw_list.draw_text(
            peak_rect,
            &self.format_peak_label(),
            peak_style,
            ColorToken::TextSecondary,
        );

        draw_list.fill_rounded_rect(toggle_rect, 5.0, ColorToken::CaptionButtonHover);
        draw_list.stroke_rounded_rect(toggle_rect, 5.0, 1.0, ColorToken::Border);
        draw_list.draw_text(
            toggle_rect,
            self.unit.short_label(),
            TextDrawStyle::default()
                .with_size(10.5)
                .with_weight(600)
                .with_alignment(TextAlignment::Center),
            ColorToken::AccentCyan,
        );

        if plot.width < 8.0 || plot.height < 8.0 {
            return;
        }

        // Subtle horizontal reference gridlines (25%, 50%, 75%)
        for frac in [0.25f32, 0.50, 0.75] {
            let gy = plot.y + plot.height * frac;
            draw_list.draw_line(
                PointF::new(plot.x, gy),
                PointF::new(plot.right(), gy),
                1.0,
                ThemeColor::with_alpha(ColorToken::BorderInactive, 0.45),
            );
        }

        if self.len == 0 {
            return;
        }

        // Stack-allocated coordinate buffers (capacity 120 -> ZERO heap allocation per frame!)
        let mut line_pts = [PointF::default(); SPARKLINE_SAMPLE_CAPACITY];
        let mut poly_pts = [PointF::default(); SPARKLINE_SAMPLE_CAPACITY + 2];
        let sample_count = self.len.min(SPARKLINE_SAMPLE_CAPACITY);

        if sample_count == 1 {
            let v = (self.samples[self.oldest_offset(0)] / peak).clamp(0.0, 1.0) as f32;
            let py = plot.bottom() - v * plot.height;
            line_pts[0] = PointF::new(plot.x, py);
            line_pts[1] = PointF::new(plot.right(), py);
            poly_pts[0] = PointF::new(plot.x, plot.bottom());
            poly_pts[1] = line_pts[0];
            poly_pts[2] = line_pts[1];
            poly_pts[3] = PointF::new(plot.right(), plot.bottom());
            draw_list.fill_polygon(
                &poly_pts[..4],
                ThemeColor::with_alpha(ColorToken::AccentCyan, 0.20),
            );
            draw_list.draw_polyline(&line_pts[..2], 2.0, ColorToken::AccentCyan);
            return;
        }

        let denom = (sample_count - 1) as f32;
        poly_pts[0] = PointF::new(plot.x, plot.bottom());
        for i in 0..sample_count {
            let val = self.samples[self.oldest_offset(i)];
            let norm = (val / peak).clamp(0.0, 1.0) as f32;
            let px = plot.x + (i as f32 / denom) * plot.width;
            let py = plot.bottom() - norm * plot.height;
            let pt = PointF::new(px, py);
            line_pts[i] = pt;
            poly_pts[i + 1] = pt;
        }
        poly_pts[sample_count + 1] = PointF::new(plot.right(), plot.bottom());

        draw_list.push_clip(plot);
        // Layered translucent fills simulate vertical gradient fade without hardcoded RGBs.
        draw_list.fill_polygon(
            &poly_pts[..sample_count + 2],
            ThemeColor::with_alpha(ColorToken::AccentCyan, 0.18),
        );
        let lower_clip = RectF::new(
            plot.x,
            plot.y + plot.height * 0.45,
            plot.width,
            plot.height * 0.55,
        );
        draw_list.push_clip(lower_clip);
        draw_list.fill_polygon(
            &poly_pts[..sample_count + 2],
            ThemeColor::with_alpha(ColorToken::AccentPrimary, 0.14),
        );
        draw_list.pop_clip();

        draw_list.draw_polyline(&line_pts[..sample_count], 2.0, ColorToken::AccentCyan);
        draw_list.pop_clip();
    }
}
