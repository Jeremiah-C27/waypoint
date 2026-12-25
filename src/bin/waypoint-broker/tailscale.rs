mod observation;
mod provider;
mod routes;
#[cfg(test)]
mod tests;

pub(super) fn preview(
    site: super::session::Site,
    check: super::session::Check,
) -> super::session::Health {
    provider::preview(site, check)
}
