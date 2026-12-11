use super::*;

impl App {
    pub(super) fn analytics(&mut self, ui: &mut Ui) -> Result<()> {
        self.traffic_chart(ui, None)?;
        let start = chrono::Utc::now().timestamp() - self.chart_hours * 3600;
        let mut stmt = self.db.prepare(
            "SELECT protocol,port,count(*),count(DISTINCT source)
             FROM events WHERE time>?1 AND port IS NOT NULL
             GROUP BY protocol,port ORDER BY 3 DESC,1,2 LIMIT 5",
        )?;
        let ports = stmt
            .query_map([start], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let mut stmt = self.db.prepare(
            "SELECT host,count(*),count(DISTINCT source)
             FROM events WHERE time>?1 GROUP BY host ORDER BY 2 DESC,host LIMIT 5",
        )?;
        let hosts = stmt
            .query_map([start], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let period = match self.chart_hours {
            1 => "час",
            24 => "сутки",
            _ => "7 дней",
        };
        ui.add_space(4.);
        ui.columns(2, |cols| {
            ranking(
                &mut cols[0],
                &format!("Порты за {period}"),
                ports
                    .into_iter()
                    .map(|(proto, port, n, ips)| (format!("{proto}  {port}"), n, ips)),
            );
            ranking(
                &mut cols[1],
                &format!("Серверы за {period}"),
                hosts.into_iter(),
            );
        });
        ui.add_space(4.);
        self.attack_table(ui, None)
    }
}

fn ranking(ui: &mut Ui, title: &str, rows: impl Iterator<Item = (String, i64, i64)>) {
    card().inner_margin(18).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(display(title, 18.));
        hint(ui, "По записям журнала");
        let mut max = 0;
        for (label, n, ips) in rows {
            max = max.max(n);
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(display(&label, 14.)).truncate())
                    .on_hover_text(&label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    hint(ui, &format!("{} IP", charts::number(ips)));
                    ui.label(display(charts::number(n), 15.));
                });
            });
            ui.add(
                egui::ProgressBar::new(n as f32 / max as f32)
                    .desired_height(5.)
                    .fill(glass::BLUE),
            );
        }
        if max == 0 {
            hint(ui, "За этот период записей нет.");
        }
    });
}
