use super::*;

const PAGE_SIZE: usize = 25;

struct DeviceText {
    search: String,
    routes: String,
}

// Both the text and the matched offsets belong to a single helper snapshot.
pub(super) struct DeviceIndex {
    fields: Vec<DeviceText>,
    query: String,
    matches: Vec<usize>,
}

impl DeviceIndex {
    fn new(peers: &[session::Peer]) -> Self {
        Self {
            fields: peers
                .iter()
                .map(|p| {
                    let routes = p.routes.join(", ");
                    DeviceText {
                        search: format!("{}\n{}\n{routes}", p.name, p.ip).to_lowercase(),
                        routes: if routes.is_empty() {
                            routes
                        } else {
                            format!("Private routes  ·  {routes}")
                        },
                    }
                })
                .collect(),
            query: String::new(),
            matches: (0..peers.len()).collect(),
        }
    }

    fn filter(&mut self, search: &str, account: &str, network: &str) {
        let search = search.trim();
        if search != self.query {
            self.query.clear();
            self.query.push_str(search);
            let query = search.to_lowercase();
            let all = query.is_empty()
                || account.to_lowercase().contains(&query)
                || network.to_lowercase().contains(&query);
            self.matches.clear();
            self.matches.extend(
                self.fields
                    .iter()
                    .enumerate()
                    .filter(|(_, field)| all || field.search.contains(&query))
                    .map(|(i, _)| i),
            );
        }
    }
}

impl Panel {
    pub(super) fn devices(&mut self, ui: &mut Ui, id: &str, edit: &mut Editor) {
        let Some(n) = self.nodes.get_mut(id).filter(|n| n.running()) else {
            return;
        };
        let profile = self.profiles.iter().find(|p| p.id == id).unwrap();
        let status = &mut n.status;
        let index = status
            .devices
            .get_or_insert_with(|| Box::new(DeviceIndex::new(&status.peers)));
        index.filter(&edit.search, &profile.name, &status.network);
        let matches = &index.matches;
        let page = widgets::pagination(ui, &mut edit.device_page, matches.len(), PAGE_SIZE);
        let mut choice = None;
        for &i in &matches[page] {
            let d = &status.peers[i];
            ui.add_space(4.);
            widgets::divider(ui);
            ui.push_id((id, &d.router_id, &d.ip), |ui| {
                let wide = ui.available_width() >= 720.;
                ui.horizontal(|ui| {
                    let cell = |ui: &mut Ui, width: f32, value: RichText, tip: &str| {
                        ui.allocate_ui_with_layout(
                            vec2(width, 26.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                label(ui, value).on_hover_text(tip);
                            },
                        );
                    };
                    let width = ui.available_width();

                    let name = (width - if wide { 407. } else { 287. }).max(68.);
                    let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
                    ui.painter().circle_filled(
                        r.center(),
                        3.5,
                        if d.online { SUCCESS } else { TEXT_3 },
                    );
                    cell(
                        ui,
                        name,
                        text(&d.name, 13., Weight::Semibold, TEXT),
                        &format!(
                            "{} · {}",
                            d.name,
                            if d.online { "Online" } else { "Offline" }
                        ),
                    );
                    cell(ui, 115., mono_text(&d.ip, 12., TEXT_2), &d.ip);
                    if wide {
                        let path = if !d.online {
                            "Offline"
                        } else if d.path.is_empty() {
                            "Online"
                        } else {
                            &d.path
                        };
                        cell(ui, 112., text(path, 12., Weight::Regular, TEXT_2), path);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::new("Use")
                            .size(Size::Small)
                            .enabled(d.online)
                            .show(ui)
                            .clicked()
                        {
                            choice = Some((d.ip.clone(), false));
                        }
                        if Button::ghost("Ping")
                            .size(Size::Small)
                            .enabled(d.online)
                            .show(ui)
                            .clicked()
                        {
                            choice = Some((d.ip.clone(), true));
                        }
                    });
                });
                if !d.routes.is_empty() {
                    description(ui, &index.fields[i].routes);
                }
            });
        }
        if matches.is_empty() {
            description(ui, "No matching devices.")
        }
        if let Some((ip, ping)) = choice {
            edit.mode = ViewMode::Routes;
            edit.route_confirm = None;
            edit.book = HostBook::default();
            edit.target.clone_from(&ip);
            if ping && n.start_ping(&ip, json!({"op":"watch","target":ip})) {
                edit.mode = ViewMode::Traffic;
            }
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)),
                Some(Align::Min),
            );
        }
    }
}
