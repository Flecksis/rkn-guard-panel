use super::*;
use egui::{Align2, FontId, Rect, Sense, pos2, vec2};

pub(super) struct Line<'a> {
    pub label: &'a str,
    pub values: &'a [Option<f64>],
    pub color: C,
}

pub(super) fn number(value: i64) -> String {
    let digits = value.to_string();
    let mut result = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(' ');
        }
        result.push(ch);
    }
    result
}

pub(super) struct Traffic {
    pub start: i64,
    pub end: i64,
    pub packets: Vec<Option<f64>>,
    pub bytes: Option<i64>,
}

impl Traffic {
    pub fn load(db: &Connection, hours: i64, end: i64) -> rusqlite::Result<Self> {
        let start = end - hours * 3600;
        let bins = match hours {
            1 => 30,
            24 => 24,
            _ => 42,
        };
        let step = (end - start) / bins;
        let mut packets = vec![None; bins as usize];
        let mut bytes = None;
        let mut query = db.prepare(
            "SELECT (time-?1)/?3, sum(dropped_packets), sum(dropped_bytes)
             FROM samples WHERE time>=?1 AND time<?2 GROUP BY 1",
        )?;
        let mut rows = query.query(params![start, end, step])?;
        while let Some(row) = rows.next()? {
            packets[row.get::<_, usize>(0)?] = row.get(1)?;
            if let Some(value) = row.get::<_, Option<i64>>(2)? {
                *bytes.get_or_insert(0) += value;
            }
        }
        Ok(Self {
            start,
            end,
            packets,
            bytes,
        })
    }
}

impl App {
    pub(super) fn traffic_chart(&mut self, ui: &mut Ui, day: Option<&Traffic>) -> Result<()> {
        card()
            .show(ui, |ui| -> Result<()> {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(display("Отброшенные пакеты", 20.));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for (hours, label) in [(168, "7 дней"), (24, "24 часа"), (1, "1 час")]
                        {
                            ui.selectable_value(&mut self.chart_hours, hours, label);
                        }
                    });
                });
                let loaded;
                let data = if let Some(summary) = day.filter(|_| self.chart_hours == 24) {
                    summary
                } else {
                    loaded = Traffic::load(
                        &self.db,
                        self.chart_hours,
                        chrono::Utc::now().timestamp() + 1,
                    )?;
                    &loaded
                };
                let step = match self.chart_hours {
                    1 => "За 2 минуты",
                    24 => "За час",
                    _ => "За 4 часа",
                };
                plot(
                    ui,
                    &[Line {
                        label: step,
                        values: &data.packets,
                        color: glass::ACCENT,
                    }],
                    data.start,
                    data.end,
                    "пакеты",
                );
                Ok(())
            })
            .inner
    }
}

pub(super) fn plot(ui: &mut Ui, lines: &[Line<'_>], start: i64, end: i64, unit: &str) {
    let bars = unit == "пакеты";
    let count = lines[0].values.len();
    let step = (end - start) / count as i64;
    let peak = lines
        .iter()
        .flat_map(|line| line.values.iter().flatten().copied())
        .reduce(f64::max);
    let max = peak.unwrap_or_default().max(1.);
    let limit = if unit == "%" {
        1.
    } else {
        (max / 4.).ceil() * 4.
    };
    let format_value = |value: f64| match unit {
        "%" => format!("{:.1}%", value * 100.),
        "сеть" => format!("{}/с", data_size(value)),
        _ => number(value.round() as i64),
    };
    ui.horizontal_wrapped(|ui| {
        if bars && lines.len() == 1 {
            let measured = lines[0].values.iter().flatten().count();
            let total = lines[0].values.iter().flatten().sum::<f64>();
            hint(
                ui,
                &format!(
                    "Всего   {}     ·     Максимум   {}     ·     Интервал   {}",
                    peak.map_or("—".into(), |_| format_value(total)),
                    peak.map_or("—".into(), format_value),
                    match step {
                        120 => "2 мин",
                        3600 => "1 ч",
                        _ => "4 ч",
                    }
                ),
            );
            if measured < count && measured > 0 {
                hint(ui, &format!("  ·     С замерами   {measured} из {count}"));
            }
        } else {
            for line in lines {
                let mut values = line.values.iter().flatten().copied();
                let value = if bars {
                    values.reduce(|a, b| a + b)
                } else {
                    values.next_back()
                };
                ui.label(
                    T::new(format!(
                        "{}   {}",
                        line.label,
                        value.map_or("—".into(), format_value)
                    ))
                    .color(line.color),
                );
            }
        }
    });
    let height = if bars { 168. } else { 142. };
    let (area, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let p = ui.painter();
    let font = FontId::proportional(12.);
    let gutter = p
        .layout_no_wrap(format_value(limit), font.clone(), MUTED)
        .size()
        .x
        + 14.;
    let plot = Rect::from_min_max(area.min + vec2(gutter, 10.), area.max - vec2(4., 28.));
    if plot.width() < 60. {
        return;
    }
    let width = plot.width() / count as f32;
    let center = |i: usize| plot.left() + (i as f32 + 0.5) * width;
    let hovered = response
        .hover_pos()
        .filter(|pos| plot.contains(*pos))
        .map(|pos| (((pos.x - plot.left()) / width) as usize).min(count - 1));
    for i in 0..=4 {
        let fraction = i as f32 / 4.;
        let y = plot.bottom() - plot.height() * fraction;
        p.hline(plot.x_range(), y, (1., LINE));
        if peak.is_some() {
            p.text(
                pos2(plot.left() - 10., y),
                Align2::RIGHT_CENTER,
                format_value(limit * fraction as f64),
                font.clone(),
                MUTED,
            );
        }
    }
    let ticks = if plot.width() < 440. { 2 } else { 4 };
    for i in 0..=ticks {
        let fraction = i as f32 / ticks as f32;
        let stamp = start + (end - start) * i / ticks;
        let date = chrono::DateTime::from_timestamp(stamp, 0)
            .unwrap()
            .with_timezone(&chrono::Local);
        let align = if i == 0 {
            Align2::LEFT_BOTTOM
        } else if i == ticks {
            Align2::RIGHT_BOTTOM
        } else {
            Align2::CENTER_BOTTOM
        };
        let fmt = if end - start > 86400 {
            "%d.%m %H:%M"
        } else {
            "%H:%M"
        };
        p.text(
            pos2(egui::lerp(plot.x_range(), fraction), area.bottom()),
            align,
            date.format(fmt),
            font.clone(),
            MUTED,
        );
    }
    if peak.is_none() {
        p.rect_filled(
            Rect::from_center_size(plot.center(), vec2(170., 32.)),
            12.,
            CARD,
        );
        p.text(
            plot.center(),
            Align2::CENTER_CENTER,
            "Пока нет замеров",
            FontId::proportional(14.),
            MUTED,
        );
        return;
    }
    if let Some(i) = hovered {
        p.vline(center(i), plot.y_range(), (1., MUTED));
    }
    for (row, line) in lines.iter().enumerate() {
        let mut previous = None;
        for (i, value) in line.values.iter().enumerate() {
            let Some(value) = value else {
                previous = None;
                continue;
            };
            let x = center(i);
            let y = plot.bottom() - plot.height() * (*value / limit).clamp(0., 1.) as f32;
            let point = pos2(x, y);
            if bars {
                let paired = lines.len() > 1 && lines.iter().all(|l| l.values[i].is_some());
                let w = if paired { width * 0.38 } else { width * 0.68 };
                let offset = if paired {
                    (row as f32 - 0.5) * width * 0.44
                } else {
                    0.
                };
                let color = if hovered == Some(i) {
                    TEXT
                } else if lines.len() == 1 && Some(*value) == peak && *value > 0. {
                    glass::CYAN
                } else {
                    line.color
                };
                if *value == 0. {
                    p.circle_filled(pos2(x + offset, plot.bottom()), 1.8, color);
                } else {
                    let rect = Rect::from_min_max(
                        pos2(x + offset - w / 2., y.min(plot.bottom() - 2.)),
                        pos2(x + offset + w / 2., plot.bottom()),
                    );
                    p.rect_filled(
                        rect,
                        egui::CornerRadius {
                            nw: 4,
                            ne: 4,
                            sw: 0,
                            se: 0,
                        },
                        color,
                    );
                }
            } else {
                if let Some(last) = previous {
                    p.line_segment([last, point], (2., line.color));
                }
                if previous.is_none()
                    || hovered == Some(i)
                    || line.values.get(i + 1).is_none_or(Option::is_none)
                {
                    p.circle_filled(point, 3., line.color);
                }
                previous = Some(point);
            }
        }
    }
    if let Some(i) = hovered {
        let stamp = start + step * i as i64;
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(display(
                format!("{}  —  {}", when(stamp), when(stamp + step - 1)),
                13.,
            ));
            for line in lines {
                ui.colored_label(
                    line.color,
                    format!(
                        "{}   {}",
                        line.label,
                        line.values[i].map_or("Нет замера".into(), format_value)
                    ),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rolling_window_preserves_gaps_and_zeroes() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        for hours in [1, 24, 168] {
            db.execute("DELETE FROM samples", [])?;
            let end = 1_800_001_337;
            let start = end - hours * 3600;
            for (time, n) in [
                (start - 1, 99),
                (start, 3),
                (start + 1, 5),
                (end - 1, 0),
                (end, 99),
            ] {
                db.execute(
                    "INSERT INTO samples VALUES('host',?1,'4','boot',0,0,?2,?2)",
                    params![time, n],
                )?;
            }
            let data = Traffic::load(&db, hours, end)?;
            assert_eq!(data.packets[0], Some(8.));
            assert_eq!(data.packets[1], None);
            assert_eq!(data.packets.last(), Some(&Some(0.)));
            assert_eq!(data.bytes, Some(8));
        }
        Ok(())
    }
}
