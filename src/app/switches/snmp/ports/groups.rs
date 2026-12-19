use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Group<'a> {
    aggregate: Option<&'a Port>,
    members: Vec<&'a Port>,
}

impl Group<'_> {
    fn total(&self) -> usize {
        self.aggregate
            .map(|p| p.details.lag_members.len())
            .or_else(|| self.members.first().map(|p| p.details.lag.member_count))
            .unwrap_or_default()
            .max(self.members.len())
    }

    fn caption(&self, id: u32) -> String {
        let title = self
            .aggregate
            .map(Port::label)
            .filter(|name| !name.is_empty())
            .map(|name| name.chars().take(24).collect::<String>())
            .unwrap_or_else(|| format!("ifIndex {id}"));
        let members = self
            .members
            .iter()
            .take(6)
            .map(|p| {
                if p.label().is_empty() {
                    format!("#{}", p.index)
                } else {
                    p.label().chars().take(18).collect()
                }
            })
            .collect::<Vec<String>>()
            .join(" + ");
        let total = self.total();
        if members.is_empty() {
            return format!("{title}  ·  {total} members outside view");
        }
        let extra = self.members.len().saturating_sub(6);
        let suffix = if extra > 0 {
            format!(" + {extra} more")
        } else {
            String::new()
        };
        let shown = self.members.len();
        let up = self.members.iter().filter(|p| p.is_up()).count();
        let status = if shown < total {
            format!("  ·  {shown}/{total} shown")
        } else if up < total {
            format!("  ·  {up}/{total} up")
        } else {
            String::new()
        };
        format!("{title}  ·  {members}{suffix}{status}")
    }
}

fn collect(ports: &[Reading]) -> BTreeMap<u32, Group<'_>> {
    let mut groups = BTreeMap::<_, Group>::new();
    for p in ports.iter().filter_map(live) {
        if let Some(id) = p.lag_index() {
            let group = groups.entry(id).or_default();
            if p.is_aggregate() {
                group.aggregate = Some(p);
            } else {
                group.members.push(p);
            }
        }
    }
    groups.retain(|_, group| group.total() >= 2);
    groups
}

impl View {
    pub(super) fn groups(&mut self, ui: &mut Ui, state: &Status) {
        let groups = collect(&state.ports);
        if !groups.is_empty() {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Link aggregation", 12., Weight::Semibold, TEXT));
                for (&id, group) in &groups {
                    ui.push_id(id, |ui| {
                        let search = format!("lag {id}");
                        let current = self.search == search;
                        let up = group.members.iter().filter(|p| p.is_up()).count();
                        let tip = format!("Group ifIndex {id} · {up} of {} visible members up. Select to isolate the group.", group.members.len());
                        let caption = group.caption(id);
                        if ui.selectable_label(current, caption).on_hover_text(tip).clicked() {
                            self.switch_view(true);
                            self.unifi.highlight.clear();
                            self.selected = None;
                            self.filter = Filter::All;
                            self.vlan_choice = None;
                            self.search = if current { String::new() } else { search };
                        }
                    });
                }
            });
        }
        if self.switching {
            if groups.is_empty() {
                description(
                    ui,
                    "SNMP has not confirmed two physical ports in the same group.",
                );
            }
            if state
                .ports
                .iter()
                .filter_map(live)
                .any(Port::unconfirmed_slot)
            {
                description(
                    ui,
                    "Slots shows logical interfaces without a confirmed pair. Open a row for details.",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    #[test]
    fn spare_channel_is_searchable_but_absent_from_group_summary() {
        let mut ports = [
            sample(66, "3/1"),
            sample(67, "3/2"),
            sample(49, "0/49"),
            sample(50, "0/50"),
        ];
        for p in &mut ports[..2] {
            p.last.as_mut().unwrap().details.kind = Some(161);
        }
        ports[0].last.as_mut().unwrap().details.lag_members = vec![49, 50];
        for p in &mut ports[2..] {
            let lag = &mut p.last.as_mut().unwrap().details.lag;
            lag.group = Some(66);
            lag.member_count = 2;
        }
        let groups = collect(&ports);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[&66].caption(66), "3/1  ·  0/49 + 0/50");
        let mut view = View {
            filter: Filter::Slots,
            ..Default::default()
        };
        assert!(view.matches(&ports[1], "slots"));
        assert!(!view.matches(&ports[0], ""));
        view.filter = Filter::Lag;
        assert!(!view.matches(&ports[1], ""));
        assert!(view.matches(&ports[0], "lag"));
        ports[2].last.as_mut().unwrap().oper = Some(2);
        assert_eq!(
            collect(&ports)[&66].caption(66),
            "3/1  ·  0/49 + 0/50  ·  1/2 up"
        );
        ports[2].error = Some(Problem::Timeout);
        assert_eq!(
            collect(&ports)[&66].caption(66),
            "3/1  ·  0/50  ·  1/2 shown"
        );
        assert_eq!(
            collect(&ports[3..])[&66].caption(66),
            "ifIndex 66  ·  0/50  ·  1/2 shown"
        );
        assert_eq!(
            collect(&ports[..2])[&66].caption(66),
            "3/1  ·  2 members outside view"
        );
    }
}
