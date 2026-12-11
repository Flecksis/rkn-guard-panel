use super::*;

const PAGE: usize = 50;
const AMBER: C = C::from_rgb(248, 194, 127);

#[derive(Default)]
pub(super) struct View {
    pub events: bool,
    scans: bool,
    dates: bool,
    cache: Option<(Query, Summary)>,
}

#[derive(PartialEq)]
struct Query {
    host: String,
    term: String,
    start: i64,
    end: i64,
    revision: (i64, u64),
}

#[derive(Default)]
struct Summary {
    sources: Vec<Source>,
    packets: usize,
    unique: usize,
    scans: usize,
}

struct Source {
    host: String,
    ip: String,
    last: i64,
    count: usize,
    syn: usize,
    ports: HashSet<i64>,
    latest: String,
    kind: &'static str,
    window: Vec<(i64, i64)>,
    scan: bool,
}

fn flag(raw: &str, name: &str) -> bool {
    raw.split_ascii_whitespace().any(|token| token == name)
}

fn kind(protocol: &str, raw: &str) -> &'static str {
    match protocol {
        "TCP" if flag(raw, "SYN") && !flag(raw, "ACK") => "Начало TCP-соединения",
        "TCP" if flag(raw, "RST") => "Сброс соединения",
        "TCP" if flag(raw, "FIN") => "Завершение соединения",
        "TCP" if flag(raw, "SYN") && flag(raw, "ACK") => "Ответ на запрос TCP",
        "TCP" if flag(raw, "ACK") => "Подтверждение TCP",
        "UDP" => "Датаграмма UDP",
        "ICMP" | "ICMPv6" => "Служебный пакет",
        _ => "Пакет",
    }
}

fn destination(protocol: &str, port: Option<i64>) -> String {
    port.map_or_else(|| protocol.to_owned(), |p| format!("{protocol}  {p}"))
}

const FILTER: &str = " FROM events WHERE (?1='' OR host=?1)
 AND (?2='' OR source=?2 OR (?5=0 AND (instr(source,?2)>0 OR lower(protocol)=lower(?2) OR CAST(port AS TEXT)=?2)))
 AND time>=?3 AND time<?4 ORDER BY time DESC,rowid DESC";

impl Query {
    fn summary(&self, db: &Connection) -> Result<Summary> {
        let mut stmt = db.prepare(&format!(
            "SELECT time,host,source,protocol,port,raw{FILTER}"
        ))?;
        let mut rows = stmt.query(params![
            self.host,
            self.term,
            self.start,
            self.end,
            self.term.parse::<std::net::IpAddr>().is_ok()
        ])?;
        let mut result = Summary::default();
        let mut index = HashMap::new();
        let mut unique = HashSet::new();
        while let Some(row) = rows.next()? {
            let time: i64 = row.get(0)?;
            let host: String = row.get(1)?;
            let ip: String = row.get(2)?;
            let proto: String = row.get(3)?;
            let port: Option<i64> = row.get(4)?;
            let raw: Option<String> = row.get(5)?;
            let raw = raw.as_deref().unwrap_or_default();
            let id = *index.entry((host.clone(), ip.clone())).or_insert_with(|| {
                unique.insert(ip.clone());
                result.sources.push(Source {
                    host,
                    ip,
                    last: time,
                    count: 0,
                    syn: 0,
                    ports: HashSet::new(),
                    latest: destination(&proto, port),
                    kind: kind(&proto, raw),
                    window: Vec::new(),
                    scan: false,
                });
                result.sources.len() - 1
            });
            let source = &mut result.sources[id];
            source.count += 1;
            result.packets += 1;
            let syn = proto == "TCP" && flag(raw, "SYN") && !flag(raw, "ACK");
            source.syn += usize::from(syn);
            if let Some(port) = port {
                source.ports.insert(port);
                // Newest first. Keep only the nearest observation for each distinct port.
                if (syn || proto == "UDP") && !source.scan {
                    source.window.retain(|&(t, p)| t - time <= 300 && p != port);
                    source.window.push((time, port));
                    if source.window.len() >= 5 {
                        source.scan = true;
                        result.scans += 1;
                    }
                }
            }
        }
        result.unique = unique.len();
        result.sources.sort_by_key(|s| !s.scan);
        Ok(result)
    }
}

fn tag(ui: &mut Ui, label: &str, color: C) {
    Frame::new()
        .fill(color.gamma_multiply(0.12))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.label(T::new(label).size(13.).color(color));
        });
}

fn network(db: &Connection, ui: &mut Ui, host: &str, ip: &str) {
    if let Ok((asn, net)) = db.query_row(
        "SELECT asn,network FROM panel_attack_sources WHERE host=? AND ip=?",
        params![host, ip],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ) {
        if !net.is_empty() || !asn.is_empty() {
            hint(ui, &format!("{asn}  {net}"));
        }
    }
}

impl App {
    pub(super) fn journal(&mut self, ui: &mut Ui) -> Result<()> {
        let names=self.db.prepare("SELECT name FROM panel_hosts UNION SELECT host FROM events ORDER BY 1 COLLATE NOCASE")?
            .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let view = &mut self.journal_view;
        let old = (view.events, view.scans);
        card().inner_margin(16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("journal-server")
                    .width(166.)
                    .selected_text(if self.scope.is_empty() {
                        "Все серверы"
                    } else {
                        &self.scope
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.scope, String::new(), "Все серверы");
                        for name in names {
                            ui.selectable_value(&mut self.scope, name.clone(), name);
                        }
                    });
                let w = (ui.available_rect_before_wrap().width() - 218.).max(164.);
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("IP, протокол или порт")
                        .margin(egui::Margin::symmetric(10, 7))
                        .desired_width(w),
                );
                if ui
                    .selectable_label(
                        view.dates || self.journal_dates.bounds != (None, None),
                        "Период",
                    )
                    .clicked()
                {
                    view.dates = !view.dates;
                }
                if ui.button("Сбросить").clicked() {
                    self.scope.clear();
                    self.filter.clear();
                    self.journal_dates = Default::default();
                    view.scans = false;
                    view.dates = false;
                    self.offset = 0;
                }
            });
            if view.dates || self.journal_dates.bounds != (None, None) {
                self.journal_dates.show(ui);
            }
        });
        let (start, end) = self.journal_dates.bounds;
        let key = Query {
            host: self.scope.clone(),
            term: self.filter.trim().into(),
            start: start.unwrap_or(i64::MIN),
            end: end.unwrap_or(i64::MAX),
            revision: (
                self.db.query_row("PRAGMA data_version", [], |r| r.get(0))?,
                self.db.total_changes(),
            ),
        };
        if view.cache.as_ref().is_none_or(|(prev, _)| prev != &key) {
            if view.cache.as_ref().is_none_or(|(q, _)| {
                q.host != key.host || q.term != key.term || q.start != key.start || q.end != key.end
            }) {
                self.offset = 0;
            }
            let summary = key.summary(&self.db)?;
            view.cache = Some((key, summary));
        }
        let (key, summary) = view.cache.as_ref().unwrap();
        ui.horizontal_wrapped(|ui| {
            for (events, scans, name, count) in [
                (false, false, "Уникальные IP", summary.unique),
                (false, true, "Возможные сканирования", summary.scans),
                (true, false, "Все пакеты", summary.packets),
            ] {
                let active = (view.events, view.scans) == (events, scans);
                let tab = ui.selectable_label(active, display(format!("{name}   {count}"), 15.));
                if tab.clicked() {
                    view.events = events;
                    view.scans = scans;
                }
                if scans {
                    tab.on_hover_text("От 5 портов одного сервера за 5 минут с одного IP.");
                }
            }
        });
        if old != (view.events, view.scans) {
            self.offset = 0;
        }
        let importing: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM panel_log_archive a
             JOIN panel_hosts h ON h.name=a.host
             WHERE a.cursor IS NOT NULL AND (?1='' OR a.host=?1))",
            [&self.scope],
            |r| r.get(0),
        )?;
        if importing {
            hint(ui, "Загружаются сохранённые журналы…");
        }
        let count = if view.events {
            summary.packets
        } else if view.scans {
            summary.scans
        } else {
            summary.sources.len()
        };
        self.offset = self.offset.min(count.saturating_sub(1) / PAGE * PAGE);
        let mut drill = None;
        let heading = if view.events {
            "Пакеты по времени"
        } else if view.scans {
            "Обращения к разным портам"
        } else {
            "Кто обращался к серверам"
        };
        card()
            .inner_margin(18)
            .show(ui, |ui| -> Result<()> {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(display(heading, 19.));
                    if count > PAGE {
                        let end = (self.offset + PAGE).min(count);
                        hint(ui, &format!("{}–{end} из {count}", self.offset + 1));
                        if ui
                            .add_enabled(self.offset > 0, egui::Button::new("Назад"))
                            .clicked()
                        {
                            self.offset = self.offset.saturating_sub(PAGE);
                        }
                        if ui
                            .add_enabled(end < count, egui::Button::new("Далее"))
                            .clicked()
                        {
                            self.offset += PAGE;
                        }
                    }
                });
                if view.scans {
                    hint(ui, "От 5 портов одного сервера за 5 минут с одного IP.");
                    hint(ui, "Учитываем TCP SYN без ACK и UDP в выборке.");
                }
                if count == 0 {
                    let message = if view.scans {
                        "В выборке нет таких обращений."
                    } else {
                        "Пакетов нет. Проверьте фильтры и период."
                    };
                    hint(ui, message);
                    return Ok(());
                }
                let scroll_id = (
                    "journal-rows",
                    view.events,
                    view.scans,
                    self.offset,
                    &key.host,
                    &key.term,
                    key.start,
                    key.end,
                );
                egui::ScrollArea::vertical()
                    .id_salt(scroll_id)
                    .auto_shrink([false, true])
                    .show(ui, |ui| -> Result<()> {
                        ui.spacing_mut().item_spacing.y = 6.;
                        if view.events {
                            packet_rows(ui, &self.db, key, self.offset)?;
                        } else {
                            drill = source_rows(ui, &self.db, summary, self.offset);
                        }
                        Ok(())
                    })
                    .inner
            })
            .inner?;
        if let Some((host, ip)) = drill {
            self.scope = host;
            self.filter = ip;
            view.events = true;
            view.scans = false;
            self.offset = 0;
        }
        Ok(())
    }
}

fn source_rows(
    ui: &mut Ui,
    db: &Connection,
    summary: &Summary,
    offset: usize,
) -> Option<(String, String)> {
    let mut drill = None;
    for s in summary.sources.iter().skip(offset).take(PAGE) {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .link(display(&s.ip, 16.).color(glass::ACCENT))
                .on_hover_text("Показать пакеты этого IP на сервере")
                .clicked()
            {
                drill = Some((s.host.clone(), s.ip.clone()));
            }
            hint(ui, "→");
            ui.label(display(&s.host, 15.));
            if s.scan {
                tag(ui, "Возможно сканирование", AMBER);
            } else if s.syn > 0 {
                tag(ui, &format!("Запросы TCP · {}", s.syn), glass::BLUE);
            } else {
                tag(ui, s.kind, glass::ACCENT);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                hint(ui, &when(s.last));
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "Пакетов   {}     ·     Портов   {}     ·     Последний пакет   {}",
                s.count,
                s.ports.len(),
                s.latest
            ));
            network(db, ui, &s.host, &s.ip);
        });
    }
    drill
}

fn packet_rows(ui: &mut Ui, db: &Connection, key: &Query, offset: usize) -> Result<()> {
    let mut stmt = db.prepare(&format!(
        "SELECT rowid,time,host,source,protocol,port,raw{FILTER} LIMIT 50 OFFSET ?6"
    ))?;
    let mut rows = stmt.query(params![
        key.host,
        key.term,
        key.start,
        key.end,
        key.term.parse::<std::net::IpAddr>().is_ok(),
        offset
    ])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let stamp = when(row.get(1)?);
        let host: String = row.get(2)?;
        let ip: String = row.get(3)?;
        let proto: String = row.get(4)?;
        let port: Option<i64> = row.get(5)?;
        let raw = row.get::<_, Option<String>>(6)?.unwrap_or_default();
        ui.separator();
        let expanded = ui.make_persistent_id(("packet", id));
        let mut open = ui.data(|d| d.get_temp::<bool>(expanded).unwrap_or(false));
        ui.horizontal_wrapped(|ui| {
            ui.label(display(&ip, 15.));
            hint(ui, "→");
            ui.label(&host);
            tag(ui, &destination(&proto, port), glass::BLUE);
            ui.label(kind(&proto, &raw));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(if open { "Скрыть" } else { "Детали" })
                    .clicked()
                {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(expanded, open));
                }
                hint(ui, &stamp);
            });
        });
        if open {
            ui.push_id(id, |ui| {
                let details = Frame::new().fill(BG).corner_radius(12).inner_margin(14);
                details.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let sport = raw
                            .split_ascii_whitespace()
                            .find_map(|v| v.strip_prefix("SPT="))
                            .unwrap_or("—");
                        let dport = port.map_or("—".into(), |v| v.to_string());
                        ui.label(format!(
                            "Порт источника   {sport}     →     Порт сервера   {dport}"
                        ));
                        if ui.button("Копировать IP").clicked() {
                            ui.ctx().copy_text(ip.clone());
                        }
                    });
                    network(db, ui, &host, &ip);
                    if flag(&raw, "ACK") {
                        hint(ui, "Флаг ACK сам по себе не указывает на сканирование.");
                    }
                    if !raw.is_empty() {
                        ui.collapsing("Исходная запись", |ui| {
                            let text = T::new(&raw).monospace().small();
                            ui.add(egui::Label::new(text).wrap().selectable(true));
                        });
                    }
                });
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_needs_distinct_ports_on_one_host_in_a_sliding_window() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        for (host, time, port, flags) in [
            ("a", 298, 1, "SYN"),
            ("a", 299, 2, "SYN"),
            ("a", 301, 3, "SYN"),
            ("a", 302, 4, "SYN"),
            ("a", 303, 4, "SYN"),
            ("b", 304, 5, "SYN"),
            ("a", 305, 5, "SYN ACK"),
            ("a", 606, 6, "SYN"),
        ] {
            db.execute(
                "INSERT INTO events VALUES(?,?,'192.0.2.1','TCP',?,?)",
                params![host, time, port, flags],
            )?;
        }
        let q = Query {
            host: String::new(),
            term: String::new(),
            start: 0,
            end: 700,
            revision: (0, 0),
        };
        assert_eq!(q.summary(&db)?.scans, 0);
        db.execute(
            "INSERT INTO events VALUES('a',306,'192.0.2.1','UDP',5,NULL)",
            [],
        )?;
        assert_eq!(q.summary(&db)?.scans, 1);
        assert_eq!(kind("TCP", "ACK PSH FIN URGP=0"), "Завершение соединения");
        Ok(())
    }
}
