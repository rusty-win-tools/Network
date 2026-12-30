use crate::{
    checks::{Phase, Trial, ms},
    monitor::{Track, WINDOW, rate},
};
use pulse_ui::{
    Palette, bold,
    egui::{Align2, Color32, FontId, RichText, Sense, Stroke, Ui, pos2, vec2},
    small,
};
use std::{collections::VecDeque, time::Duration};

struct Sample {
    x: f32,
    values: [Option<u64>; 2],
    failed: bool,
}

pub fn metric(ui: &mut Ui, t: Palette, name: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.;
        ui.label(small(t, name));
        ui.label(RichText::new(value).font(bold(22.)).color(color));
    });
}

pub fn traffic(ui: &mut Ui, t: Palette, track: &Track) {
    let Some(latest) = track.points.back() else {
        return;
    };
    let seconds = track
        .points
        .front()
        .map_or(0., |p| {
            latest.at.saturating_duration_since(p.at).as_secs_f32()
        })
        .ceil()
        .clamp(15., WINDOW.as_secs_f32());
    let left = format!("{seconds:.0} seconds ago");
    let samples: Vec<_> = track
        .points
        .iter()
        .map(|point| {
            let age = latest.at.saturating_duration_since(point.at);
            let values = [point.rate.map(|r| r.rx), point.rate.map(|r| r.tx)];
            Sample {
                x: 1. - age.as_secs_f32() / seconds,
                values,
                failed: false,
            }
        })
        .collect();
    let peak = samples.iter().flat_map(|s| s.values).flatten().max();
    let current = |v: Option<u64>| v.map(rate).unwrap_or_else(|| "—".into());
    ui.columns(3, |cols| {
        metric(
            &mut cols[0],
            t,
            "Receive",
            &current(latest.rate.map(|v| v.rx)),
            t.series[0],
        );
        metric(
            &mut cols[1],
            t,
            "Send",
            &current(latest.rate.map(|v| v.tx)),
            t.series[1],
        );
        metric(
            &mut cols[2],
            t,
            "Peak · either direction",
            &current(peak),
            t.ink,
        );
    });
    if peak.is_none() {
        let message = if track.adapter.up() {
            "Measuring traffic… Two consecutive readings are needed."
        } else {
            "No traffic to plot while this link is down."
        };
        ui.label(small(t, message));
        return;
    }
    plot(ui, t, &samples, [&left, "Latest sample"], rate, |i| {
        let point = &track.points[i];
        let value = match point.rate {
            Some(v) => format!("Receive {}  ·  Send {}", rate(v.rx), rate(v.tx)),
            None => "No comparable readings".into(),
        };
        format!("{}  ·  {value}", point.stamp.format("%H:%M:%S"))
    });
}

pub fn trend(ui: &mut Ui, t: Palette, history: &VecDeque<Trial>) {
    let samples: Vec<_> = history
        .iter()
        .enumerate()
        .map(|(i, trial)| {
            let elapsed = trial.secure_time();
            Sample {
                x: if history.len() < 2 {
                    0.5
                } else {
                    i as f32 / (history.len() - 1) as f32
                },
                values: [elapsed.map(|d| d.as_micros() as u64), None],
                failed: elapsed.is_none(),
            }
        })
        .collect();
    plot(
        ui,
        t,
        &samples,
        ["Oldest round", "Newest round"],
        |us| ms(Duration::from_micros(us)),
        |i| {
            let trial = &history[i];
            let value = trial.get(Phase::Https).map_or_else(
                || "Not run".into(),
                |m| format!("{}  ·  {}", m.outcome.label(), m.time()),
            );
            format!("{}  ·  {value}", trial.stamp.format("%H:%M:%S"))
        },
    );
}

fn plot(
    ui: &mut Ui,
    t: Palette,
    samples: &[Sample],
    bounds: [&str; 2],
    unit: impl Fn(u64) -> String,
    tip: impl Fn(usize) -> String,
) {
    let (outer, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 154.), Sense::hover());
    if !ui.is_rect_visible(outer) {
        return;
    }
    let paint = ui.painter();
    paint.rect_filled(outer, 8, t.surface);
    let mut area = outer.shrink2(vec2(14., 15.));
    area.min.x += 82.;
    area.max.y -= 20.;
    let peak = samples
        .iter()
        .flat_map(|s| s.values)
        .flatten()
        .max()
        .unwrap_or(0);
    for step in 0..=4 {
        let y = area.bottom() - area.height() * (step as f32 / 4.);
        paint.line_segment(
            [pos2(area.left(), y), pos2(area.right(), y)],
            Stroke::new(1_f32, t.line),
        );
        if step % 2 == 0 && (step == 0 || peak > 0) {
            let value = peak as u128 * step as u128 / 4;
            let label = if step == 0 {
                "0".into()
            } else {
                unit(value as u64)
            };
            paint.text(
                pos2(area.left() - 10., y),
                Align2::RIGHT_CENTER,
                label,
                FontId::proportional(12.),
                t.sub,
            );
        }
    }
    for (x, align, label) in [
        (area.left(), Align2::LEFT_TOP, bounds[0]),
        (area.right(), Align2::RIGHT_TOP, bounds[1]),
    ] {
        paint.text(
            pos2(x, area.bottom() + 6.),
            align,
            label,
            FontId::proportional(12.),
            t.sub,
        );
    }
    let x_at = |s: &Sample| area.left() + area.width() * s.x;
    let mut last = [None; 2];
    for (index, sample) in samples.iter().enumerate() {
        let x = x_at(sample);
        if sample.failed {
            let at = pos2(x, area.bottom() - 4.);
            for slope in [-1., 1.] {
                let delta = vec2(3.5, 3.5 * slope);
                paint.line_segment([at - delta, at + delta], Stroke::new(1.8_f32, t.warning));
            }
        }
        for (line, previous) in last.iter_mut().enumerate() {
            let color = t.series[line];
            let Some(value) = sample.values[line] else {
                *previous = None;
                continue;
            };
            let ratio = value as f64 / peak.max(1) as f64;
            let point = pos2(x, area.bottom() - area.height() * ratio as f32);
            if let Some(from) = previous {
                paint.line_segment([*from, point], Stroke::new(2_f32, color));
            }
            if previous.is_none() || index + 1 == samples.len() || samples.len() <= 30 {
                paint.circle_filled(point, 3., color);
            }
            *previous = Some(point);
        }
    }
    if let Some(pointer) = response.hover_pos().filter(|p| area.contains(*p))
        && let Some((index, nearest)) = samples.iter().enumerate().min_by(|(_, a), (_, b)| {
            (x_at(a) - pointer.x)
                .abs()
                .total_cmp(&(x_at(b) - pointer.x).abs())
        })
    {
        let x = x_at(nearest);
        paint.line_segment(
            [pos2(x, area.top()), pos2(x, area.bottom())],
            Stroke::new(1_f32, t.sub),
        );
        response.on_hover_text_at_pointer(tip(index));
    }
}
