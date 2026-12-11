use super::*;
use egui::{Align, Layout, Rect, Sense, pos2, vec2};

impl App {
    pub(super) fn overview(&mut self, ui: &mut Ui) -> Result<()> {
        if !self.hosts.is_empty() {
            let width = ((ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.).min(280.);
            egui::ScrollArea::horizontal()
                .id_salt("quick-hosts")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for host in &self.hosts {
                            let online = self.status.get(&host.name).is_some_and(|s| is_online(s));
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(width, 66.), Sense::click());
                            let p = ui.painter();
                            let active = response.hovered() || response.has_focus();
                            p.rect_filled(rect, 15., if active { SIDE } else { CARD });
                            p.rect_stroke(
                                rect,
                                15.,
                                (1., if active { TEXT } else { LINE }),
                                egui::StrokeKind::Inside,
                            );
                            let text = p.with_clip_rect(rect.shrink2(vec2(16., 3.)));
                            text.text(
                                rect.min + vec2(16., 10.),
                                egui::Align2::LEFT_TOP,
                                &host.name,
                                egui::FontId::new(16., egui::FontFamily::Name(DISPLAY_FONT.into())),
                                TEXT,
                            );
                            let (status, color) = if online {
                                ("На связи", glass::CYAN)
                            } else if !host.active {
                                ("Опрос выключен", MUTED)
                            } else if self
                                .status
                                .get(&host.name)
                                .is_none_or(|s| s.starts_with("Подключение"))
                            {
                                ("Подключение…", MUTED)
                            } else {
                                ("Проверить статус", C::from_rgb(240, 191, 135))
                            };
                            p.circle_filled(rect.min + vec2(20., 46.), 3.5, color);
                            text.text(
                                rect.min + vec2(31., 46.),
                                egui::Align2::LEFT_CENTER,
                                status,
                                egui::FontId::proportional(14.),
                                MUTED,
                            );
                            if response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!("Статистика · {}", host.name))
                                .clicked()
                            {
                                self.detail = Some(host.name.clone());
                            }
                        }
                    });
                });
            ui.add_space(5.);
        }
        let data = charts::Traffic::load(&self.db, 24, chrono::Utc::now().timestamp() + 1)?;
        let total = data.packets.iter().flatten().copied().reduce(|a, b| a + b);
        let packets = total.map_or("—".into(), |n| charts::number(n as i64));
        let traffic = data.bytes.map_or("—".into(), |n| data_size(n as f64));
        let width = ui.available_width();
        let side = (width * 0.33).clamp(242., 420.);
        ui.horizontal_top(|ui| {
            let gap = ui.spacing().item_spacing.x;
            ui.allocate_ui_with_layout(
                vec2(width - side - gap, 0.),
                Layout::top_down(Align::Min),
                |ui| self.connection_card(ui),
            );
            ui.allocate_ui_with_layout(vec2(side, 0.), Layout::top_down(Align::Min), |ui| {
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(207.);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(20., 24.), Sense::hover());
                        glass::glyph(ui.painter(), rect.center(), 0, glass::CYAN);
                        ui.label(display("За 24 часа", 17.));
                    });
                    ui.add_space(4.);
                    for (i, (label, value)) in
                        [("Отброшено пакетов", packets), ("Заблокировано", traffic)]
                            .into_iter()
                            .enumerate()
                    {
                        if i == 1 {
                            ui.separator();
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            hint(ui, label);
                            let size = (ui.available_width()
                                / (value.chars().count() as f32 * 0.58))
                                .clamp(18., 30.);
                            ui.label(display(value, size));
                        });
                    }
                });
            });
        });
        ui.add_space(5.);
        self.traffic_chart(ui, Some(&data))?;
        if !self.hosts.is_empty() {
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.label(display("Состояние серверов", 21.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Все серверы").clicked() {
                        self.page = Page::Servers;
                    }
                });
            });
            for host in self.hosts.clone() {
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.node_metrics(ui, &host);
                });
            }
        }
        ui.add_space(6.);
        self.attack_table(ui, None)
    }

    fn connection_card(&mut self, ui: &mut Ui) {
        let online = self
            .hosts
            .iter()
            .filter(|h| self.status.get(&h.name).is_some_and(|s| is_online(s)))
            .count();
        let total = self.hosts.len();
        let polling = self.hosts.iter().filter(|h| h.active).count();
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 251.), Sense::hover());
        // Keep the moon round and in the same position as the window resizes.
        let image_width = rect.height() * 1600. / 520.;
        let visible = (width / image_width).min(1.);
        let u = (1. - visible) * 0.766;
        let mut art = rect;
        art.min.x = (rect.right() - image_width).max(rect.left());
        let mut corners = egui::CornerRadius::same(21);
        if width > image_width {
            ui.painter().rect_filled(rect, 21., C::from_rgb(20, 24, 32));
            corners.nw = 0;
            corners.sw = 0;
        }
        egui::Image::new(&self.landscape)
            .uv(Rect::from_min_max(pos2(u, 0.), pos2(u + visible, 1.)))
            .corner_radius(corners)
            .paint_at(ui, art);
        let painter = ui.painter();
        painter.rect_stroke(
            rect,
            21.,
            (1., C::from_rgb(64, 73, 89)),
            egui::StrokeKind::Inside,
        );
        let left = rect.left() + 25.;
        let top = rect.top();
        let bold = |size| egui::FontId::new(size, egui::FontFamily::Name(DISPLAY_FONT.into()));
        painter.text(
            pos2(left, top + 22.),
            egui::Align2::LEFT_TOP,
            "Серверы на связи",
            bold(20.),
            TEXT,
        );
        let count = painter.text(
            pos2(left - 2., top + 48.),
            egui::Align2::LEFT_TOP,
            online,
            bold(57.),
            TEXT,
        );
        painter.text(
            pos2(count.right() + 10., count.bottom() - 9.),
            egui::Align2::LEFT_BOTTOM,
            format!("из {total}"),
            bold(25.),
            glass::ACCENT,
        );
        let track = Rect::from_min_size(pos2(left, top + 129.), vec2((width * 0.53).min(410.), 6.));
        painter.rect_filled(track, 3., C::from_white_alpha(48));
        if online > 0 {
            painter.rect_filled(
                Rect::from_min_size(
                    track.min,
                    vec2(track.width() * online as f32 / total as f32, 6.),
                ),
                3.,
                TEXT,
            );
        }
        let info = if total == 0 {
            "Добавьте сервер по коду из rkn".into()
        } else {
            format!("Опрос включён для {polling} из {total}")
        };
        painter.text(
            pos2(left, top + 146.),
            egui::Align2::LEFT_TOP,
            info,
            egui::FontId::proportional(15.),
            glass::ACCENT,
        );
        let button = Rect::from_min_size(pos2(left, rect.bottom() - 65.), vec2(184., 42.));
        let label = if total == 0 {
            "Добавить по коду"
        } else {
            "Открыть серверы"
        };
        if ui
            .put(
                button,
                egui::Button::new(display(label, 15.).color(BG))
                    .fill(TEXT)
                    .corner_radius(12.),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            if total == 0 {
                self.pair_open = true;
            } else {
                self.page = Page::Servers;
            }
        }
    }
}

// Render the moonlit ridges once at high resolution, then reuse the texture.
pub(super) fn landscape() -> egui::ColorImage {
    let (w, h) = (1600, 520);
    let mut image = egui::ColorImage::new([w, h], BG);
    let mut seed = 173u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.
    };
    let mut noise = [0.; 2048];
    for n in &mut noise {
        *n = random() - 0.5;
    }
    let rough = |x: f32| {
        let i = x as usize;
        egui::lerp(noise[i % 2048]..=noise[(i + 1) % 2048], x.fract())
    };
    for x in 0..w {
        let u = x as f32 / w as f32;
        let fade = ((u - 0.18) * 1.85).clamp(0., 1.);
        let fade = fade * fade * (3. - 2. * fade);
        let mut ridges = [0.; 6];
        for (i, ridge) in ridges.iter_mut().enumerate() {
            let phase = i as f32 * 117.;
            let mut height = 0.;
            for octave in 0..9 {
                let freq = (1 << octave) as f32;
                height += rough(u * freq * 7. + phase) * 0.28 / freq.powf(0.82);
            }
            *ridge = 0.36 + i as f32 * 0.081 + height;
            if i >= 3 {
                *ridge -= (u - 0.74).abs() * 0.43;
            }
        }
        for y in 0..h {
            let v = y as f32 / h as f32;
            let d = ((u - 0.766).powi(2) * 9.4 + (v - 0.295).powi(2)).sqrt();
            let glow = (-d * 4.4).exp();
            let mut light = 0.13 + v * 0.85 + glow * 0.54;
            if d < 0.107 {
                light = 1.42;
            } else if v < 0.46 && random() > 0.9988 {
                light += random() * 0.68;
            }
            for (i, ridge) in ridges.iter().enumerate() {
                if v >= *ridge {
                    light = 0.39 - i as f32 * 0.067 + (v - ridge) * 0.42 + glow * 0.18;
                }
            }
            if v > 0.779 {
                let ripple = rough(y as f32 * 0.75 + u * 5.) * 0.048
                    + rough(u * 70. + y as f32 * 9.) * 0.025;
                let reflection = (1. - (u - 0.766 + ripple).abs() * 19.).max(0.);
                light = 0.22 - (v - 0.779) * 0.67 + ripple * 2. + reflection * random() * 0.43;
                if v > 0.84 + rough(u * 9.) * 0.09 - (u - 0.8).abs() * 0.72
                    + rough(u * 120.) * 0.013
                {
                    light = 0.025;
                }
            }
            let grain = (random() - 0.5) * 5.;
            let channel = |base: f32, bias: f32, scale: f32| {
                (base + fade * (bias + scale * light - base) + grain) as u8
            };
            image[(x, y)] = C::from_rgb(
                channel(20., 7., 166.),
                channel(24., 12., 185.),
                channel(32., 22., 218.),
            );
        }
    }
    image
}
