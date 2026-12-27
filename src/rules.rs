//! La regla de reposo: una versión se ve al salir, se avisa a los días de aviso y se instala a los de instalación.

use serde::{Deserialize, Serialize};

use crate::catalog::App;
use crate::release::{Asset, DAY, Form, Release};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Days {
    pub notify: u32,
    pub install: u32,
}

impl Default for Days {
    fn default() -> Self {
        Self { notify: 3, install: 5 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Los plazos generales.
    #[default]
    General,
    /// Avisa con los plazos generales, pero solo instala cuando se pulsa.
    Notify,
    /// Instala en cuanto sale.
    Now,
}

impl Mode {
    pub fn days(self, general: Days) -> Days {
        if self == Self::Now { Days { notify: 0, install: 0 } } else { general }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub version: String,
    pub since: i64,
    pub page: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Versiones más nuevas que la instalada que aún reposan, de la más nueva a la más antigua.
    pub waiting: Vec<Pending>,
    /// La más nueva que ya cumplió los días de instalación.
    pub ready: Option<Pending>,
    /// La más nueva que ya cumplió los días de aviso y todavía reposa.
    pub notice: Option<Pending>,
}

/// Archivo que se puede verificar. Sin SHA-256 es como si no existiera.
pub fn file(release: &Release, form: Form) -> Option<&Asset> {
    release.asset(form).filter(|a| a.sha256.is_some())
}

/// `installed` es la versión que hay y de qué forma está puesta. `None` si no está en este equipo.
pub fn plan(app: &App, installed: Option<(&str, Form)>, releases: &[Release], skipped: &[String], days: Days, now: i64) -> Plan {
    let form = installed.map_or(Form::Fresh, |(_, form)| form);
    let mut usable: Vec<&Release> = releases
        .iter()
        .filter(|r| r.blocked.is_none() && file(r, form).is_some() && !skipped.contains(&r.version))
        .filter(|r| installed.is_none_or(|(i, _)| app.is_newer(&r.version, i)))
        .collect();
    usable.sort_by(|a, b| app.compare(&b.version, &a.version).unwrap_or(std::cmp::Ordering::Equal));
    let aged = |r: &&&Release, days: u32| now - r.since >= i64::from(days) * DAY;
    let pending = |r: &Release| Pending { version: r.version.clone(), since: r.since, page: r.page.clone() };
    let ready = usable.iter().find(|r| aged(r, days.install)).copied();
    let above = |r: &&&Release| ready.is_none_or(|ready| app.is_newer(&r.version, &ready.version));
    Plan {
        waiting: usable.iter().filter(above).map(|r| pending(r)).collect(),
        notice: usable.iter().filter(above).find(|r| aged(r, days.notify)).map(|r| pending(r)),
        ready: ready.map(pending),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    const NOW: i64 = 1000 * DAY;

    fn app() -> App {
        catalog::builtin().remove(0)
    }

    fn release(version: &str, age: f64) -> Release {
        let asset = Asset { name: "x".into(), url: "x".into(), size: 1, sha256: Some("0".repeat(64)) };
        let [update, fresh, portable] = [Some(asset.clone()), Some(asset.clone()), Some(asset)];
        let since = NOW - (age * DAY as f64) as i64;
        Release { version: version.into(), page: String::new(), since, update, fresh, portable, blocked: None }
    }

    fn run(releases: &[Release], skipped: &[String]) -> (Vec<String>, Option<String>, Option<String>) {
        let p = plan(&app(), Some(("1.0.0", Form::Installed)), releases, skipped, Days::default(), NOW);
        (p.waiting.into_iter().map(|p| p.version).collect(), p.notice.map(|p| p.version), p.ready.map(|p| p.version))
    }

    #[test]
    fn a_version_goes_through_the_three_stages() {
        let v = || "1.1.0".to_owned();
        assert_eq!(run(&[release("1.1.0", 0.0)], &[]), (vec![v()], None, None));
        assert_eq!(run(&[release("1.1.0", 2.99)], &[]), (vec![v()], None, None));
        assert_eq!(run(&[release("1.1.0", 3.0)], &[]), (vec![v()], Some(v()), None));
        assert_eq!(run(&[release("1.1.0", 4.99)], &[]), (vec![v()], Some(v()), None));
        assert_eq!(run(&[release("1.1.0", 5.0)], &[]), (vec![], None, Some(v())));
    }

    #[test]
    fn installs_the_newest_that_has_rested_not_the_newest() {
        let all = [release("1.4.0", 1.0), release("1.3.0", 3.5), release("1.2.0", 6.0), release("1.1.0", 20.0)];
        let (waiting, notice, ready) = run(&all, &[]);
        assert_eq!(waiting, ["1.4.0", "1.3.0"]);
        assert_eq!((notice.as_deref(), ready.as_deref()), (Some("1.3.0"), Some("1.2.0")));
    }

    #[test]
    fn a_stream_of_releases_does_not_block_updates() {
        let daily: Vec<_> = (0..10).map(|n| release(&format!("1.{}.0", 20 - n), f64::from(n))).collect();
        assert_eq!(run(&daily, &[]).2.as_deref(), Some("1.15.0"));
    }

    #[test]
    fn skipped_blocked_old_and_unverifiable_versions_are_left_out() {
        let mut blocked = release("1.4.0", 9.0);
        blocked.blocked = Some("cambió".into());
        let mut bare = release("1.3.0", 9.0);
        bare.update.as_mut().unwrap().sha256 = None;
        let all = [blocked, bare, release("1.2.0", 9.0), release("1.1.0", 9.0), release("1.0.0", 9.0), release("0.9.0", 9.0)];
        assert_eq!(run(&all, &["1.2.0".into()]), (vec![], None, Some("1.1.0".into())));
        assert_eq!(run(&all[4..], &[]), (vec![], None, None));
    }

    #[test]
    fn no_wait_only_changes_that_app() {
        assert_eq!(Mode::Now.days(Days::default()), Days { notify: 0, install: 0 });
        assert_eq!(Mode::Notify.days(Days::default()), Days::default());
    }
}
