use super::*;

const RELEASES: &str = "https://downloads.hak5.org/pineapple/mk7";
// A known stable release on the vendor portal, never an assertion of latest.
const KNOWN_STABLE: [u32; 3] = [2, 1, 3];

fn stable_version(input: &str) -> Option<[u32; 3]> {
    let version = input.trim();
    let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
    let mut parts = version
        .strip_suffix("-stable")
        .unwrap_or(version)
        .split('.');
    let mut result = [0; 3];
    for part in &mut result {
        let digits = parts.next()?;
        if !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *part = digits.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

pub(super) fn newer_firmware(version: Option<&str>) -> bool {
    version
        .and_then(stable_version)
        .is_some_and(|v| v < KNOWN_STABLE)
}

fn firmware(ui: &mut Ui, version: Option<&str>) {
    ui.horizontal_wrapped(|ui| {
        label(ui, text("Firmware", 12., Weight::Medium, TEXT_2));
        label(ui, mono_text(version.unwrap_or("—"), 12.5, TEXT));
        if newer_firmware(version) {
            let [major, minor, patch] = KNOWN_STABLE;
            pill(
                ui,
                &format!("{major}.{minor}.{patch} available"),
                WARNING,
                false,
            );
        }
        if Button::ghost("Hak5 releases")
            .icon(Icon::External)
            .size(Size::Small)
            .tooltip("Compare with the official Mark VII firmware list")
            .show(ui)
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES));
        }
    });
}

fn size(kib: u64) -> String {
    match kib {
        0..1024 => format!("{kib} KiB"),
        1024..1048576 => format!("{:.1} MiB", kib as f64 / 1024.),
        _ => format!("{:.1} GiB", kib as f64 / 1048576.),
    }
}

fn volume(ui: &mut Ui, storage: &pineapple::Storage) {
    let total = storage.total_kib;
    let used = storage.used_kib;
    if total == 0 || used > total {
        widgets::kv_row(ui, &storage.mount, "Usage unavailable", false);
        return;
    }
    let usage = used as f32 / total as f32;
    let color = if usage >= 0.9 { WARNING } else { SERIES_UP };
    let details = format!("{} of {} used", size(used), size(total));
    ui.horizontal(|ui| {
        let w = ui.available_width();
        let name_width = (w * 0.28).min(158.);
        ui.allocate_ui_with_layout(
            vec2(name_width, 20.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(name_width);
                label(ui, mono_text(&storage.mount, 12.5, TEXT)).on_hover_text(&storage.mount);
            },
        );
        let width = (ui.available_width() - 158.).max(12.);
        let (track, response) = ui.allocate_exact_size(vec2(width, 5.), Sense::hover());
        ui.painter().rect_filled(track, 2., BORDER);
        if used > 0 {
            ui.painter().rect_filled(
                Rect::from_min_size(track.min, vec2(width * usage, track.height())),
                2.,
                color,
            );
        }
        response.on_hover_text(&details);
        label(ui, mono_text(format!("{:.0}%", usage * 100.), 12., color)).on_hover_text(details);
        label(
            ui,
            text(
                format!("{} free", size(total - used)),
                12.,
                Weight::Regular,
                TEXT_2,
            ),
        );
    });
}

pub(super) fn overview(ui: &mut Ui, r: &Reading) {
    let h = &r.health;
    firmware(ui, h.firmware.as_deref());
    if let Some((first, rest)) = h.storage.split_first() {
        volume(ui, first);
        if !rest.is_empty() {
            egui::CollapsingHeader::new(format!("Other volumes · {}", rest.len()))
                .id_salt("waypoint-device-volumes")
                .show(ui, |ui| {
                    for storage in rest {
                        volume(ui, storage);
                    }
                });
        }
    }
    if !h.usb.is_empty() {
        egui::CollapsingHeader::new(format!("USB devices · {}", h.usb.len()))
            .id_salt("waypoint-device-usb")
            .show(ui, |ui| {
                for name in &h.usb {
                    label(ui, text(name, 13., Weight::Regular, TEXT)).on_hover_text(name);
                }
            });
    }
}

pub(super) fn diagnostics(ui: &mut Ui, r: &Reading) {
    let h = &r.health;
    firmware(ui, h.firmware.as_deref());
    widgets::divider(ui);
    description(ui, "Addresses, DNS and routes refresh every 30 seconds.");
    if h.addresses.is_empty() {
        widgets::kv_row(ui, "Addresses", "Not reported", false);
    }
    for (name, cidr) in &h.addresses {
        widgets::kv_row(ui, name, cidr, true).on_hover_text(cidr);
    }
    if h.dns.is_empty() {
        widgets::kv_row(ui, "DNS", "Not reported", false);
    }
    for (idx, server) in h.dns.iter().enumerate() {
        widgets::kv_row(ui, if idx == 0 { "DNS" } else { "" }, server, true).on_hover_text(server);
    }
    if h.routes.is_empty() {
        widgets::kv_row(ui, "Routes", "Not reported", false);
    } else {
        egui::CollapsingHeader::new(format!("Device routes · {}", h.routes.len()))
            .id_salt("waypoint-device-routes")
            .default_open(true)
            .show(ui, |ui| {
                for route in &h.routes {
                    label(ui, mono_text(route, 12., TEXT)).on_hover_text(route);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_numeric_and_unknown_channels_are_left_alone() {
        assert_eq!(stable_version("v2.1.3-stable"), Some([2, 1, 3]));
        assert!(stable_version("2.1.11").unwrap() > KNOWN_STABLE);
        for bad in ["2.1", "2.1.2-beta", "1.2.3.4", "n/a", "2.1.-3"] {
            assert_eq!(stable_version(bad), None);
        }
    }

    #[test]
    fn storage_units_use_binary_boundaries() {
        assert_eq!(size(1023), "1023 KiB");
        assert_eq!(size(1024), "1.0 MiB");
        assert_eq!(size(1048576), "1.0 GiB");
    }

    #[test]
    fn inventory_fits_narrow_panel() {
        let mut reading = Reading {
            identity: None,
            uptime: 1,
            health: Default::default(),
            links: vec![],
        };
        let h = &mut reading.health;
        h.firmware = Some("2.1.0-stable".into());
        h.usb.push("USB device".into());
        h.addresses.push(("wlan0".into(), "192.168.1.4/24".into()));
        h.dns.push("192.168.1.1".into());
        h.routes.push("default via 192.168.1.1 dev wlan0".into());
        h.storage.push(pineapple::Storage {
            mount: "/media/usb".repeat(6),
            total_kib: 2048,
            used_kib: 1948,
        });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), vec2(350., 800.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                overview(ui, &reading);
                diagnostics(ui, &reading);
                assert!(ui.min_rect().width() <= width + 1.);
            });
        });
    }
}
