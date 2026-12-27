//! El trabajo de fondo: consultar, avisar e instalar. Vive en su propio hilo y es el único que cambia el estado.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::catalog::{self, App, Kind};
use crate::detect::{self, Found};
use crate::install;
use crate::net::{self, Net};
use crate::own::{self, Own};
use crate::release::{self, DAY, Form, Release};
use crate::rules::{self, Mode, Plan};
use crate::state::{Event, Failure, Mark, Placed, Settings, State};
use crate::system::{self, Entry, Process};

const TICK: Duration = Duration::from_secs(15);
const CHECK_EVERY: i64 = 6 * 3600;
/// Tras un fallo se espera el doble cada vez, para no gastar las consultas que GitHub da a cada equipo.
const RETRY: Duration = Duration::from_secs(60);
/// Antes de instalar se vuelve a mirar si la versión sigue publicada.
const FRESH: i64 = 15 * 60;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Queued,
    Checking,
    Downloading(f32),
    Installing,
}

#[derive(Debug, Clone)]
pub struct View {
    pub app: App,
    pub found: Found,
    pub plan: Plan,
    pub mode: Mode,
    pub skipped: Vec<String>,
    pub phase: Phase,
    pub running: bool,
    /// La app se actualiza por su cuenta y se saltaría la espera.
    pub updates_itself: Option<bool>,
    /// Se instalará sin que lo pidas al cumplir los días.
    pub alone: bool,
    pub failure: Option<String>,
    pub warning: Option<String>,
    pub checked: i64,
}

/// Lo encontrado al añadir un repositorio.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub busy: bool,
    pub repo: String,
    pub repo_id: u64,
    pub about: String,
    pub version: String,
    pub files: Vec<String>,
    pub error: Option<String>,
}

/// Solera ya cambió su propio archivo y falta reiniciarla.
#[derive(Debug, Clone)]
pub struct Renewed {
    pub version: String,
    /// Lo pidió el usuario, así que no hay que esperar a que cierre la ventana.
    pub asked: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub renewed: Option<Renewed>,
    pub views: Vec<View>,
    pub settings: Settings,
    pub history: Vec<Event>,
    pub probe: Option<Probe>,
    pub now: i64,
    pub offline: Option<String>,
    /// Mensajes para la ventana y para la bandeja.
    pub says: Vec<(String, Mark)>,
    pub notes: Vec<Note>,
}

/// Aviso de Windows.
#[derive(Debug, Clone)]
pub struct Note {
    pub title: String,
    pub text: String,
    /// Una versión nueva o un fallo, no algo que salió bien.
    pub important: bool,
}

pub enum Order {
    Check,
    Install { id: String, version: String },
    InstallAll,
    Skip { id: String, version: String },
    Unskip(String),
    Mode(String, Mode),
    Locate(String, Option<PathBuf>),
    OwnUpdater { id: String, on: bool },
    Settings,
    Probe(String),
    Forget,
    Add { file: String, installer: bool },
    Remove(String),
    Export(PathBuf),
    Import(PathBuf),
    Open(String),
    Stop,
}

pub fn now() -> i64 {
    let real = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if cfg!(feature = "pruebas") { std::env::var("SOLERA_AHORA").ok().and_then(|t| t.parse().ok()).unwrap_or(real) } else { real }
}

pub struct Engine {
    orders: Sender<Order>,
    shared: Arc<Mutex<Snapshot>>,
    leaving: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn lock(shared: &Mutex<Snapshot>) -> MutexGuard<'_, Snapshot> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Engine {
    pub fn spawn(dir: PathBuf, state: State, wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Mutex::new(Snapshot { settings: state.settings.clone(), now: now(), ..Snapshot::default() }));
        let (orders, inbox) = channel();
        let theirs = shared.clone();
        let leaving = Arc::new(AtomicBool::new(false));
        let leave = leaving.clone();
        let thread = thread::Builder::new().name("solera-motor".into()).spawn(move || {
            Work { dir, state, shared: theirs, leaving: leave, wake: Box::new(wake), ..Work::empty() }.run(&inbox);
        });
        Self { orders, shared, leaving, thread: thread.ok() }
    }

    pub fn send(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut shared = lock(&self.shared);
        let copy = shared.clone();
        (shared.says, shared.notes) = (Vec::new(), Vec::new());
        copy
    }

    /// Valen desde ya, aunque el motor esté ocupado con una descarga.
    pub fn set(&self, settings: &Settings) {
        lock(&self.shared).settings.clone_from(settings);
        self.send(Order::Settings);
    }

    /// Corta la descarga en curso, pero espera a que termine lo que se esté instalando.
    pub fn stop(&mut self) {
        self.leaving.store(true, Ordering::Relaxed);
        self.send(Order::Stop);
        let Some(thread) = self.thread.take() else { return };
        let start = Instant::now();
        // Una conexión colgada no retiene la salida, pero una instalación a medias sí.
        while !thread.is_finished() {
            let installing = lock(&self.shared).views.iter().any(|v| v.phase == Phase::Installing);
            if !installing && start.elapsed() > Duration::from_secs(5) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = thread.join();
    }
}

struct Work {
    dir: PathBuf,
    state: State,
    shared: Arc<Mutex<Snapshot>>,
    leaving: Arc<AtomicBool>,
    wake: Box<dyn Fn()>,
    /// Consultas fallidas seguidas de cada app y cuándo volver a probar.
    retries: BTreeMap<String, (u32, Instant)>,
    net: Net,
    phases: BTreeMap<String, Phase>,
    warnings: BTreeMap<String, String>,
    entries: Vec<Entry>,
    processes: Option<Vec<Process>>,
    offline: Option<String>,
    probe: Option<Probe>,
    queue: Vec<(String, String)>,
    renewed: Option<Renewed>,
}

/// Señala lo que impide confiar en un release y recuerda el SHA-256 de cada archivo.
fn vet(app: &App, releases: &mut [Release], digests: &mut BTreeMap<String, String>) {
    for release in releases {
        let assets: Vec<_> = release.assets().cloned().collect();
        for asset in assets {
            let Some(sha) = asset.sha256 else { continue };
            let known = digests.entry(format!("{}/{}", release.version, asset.name)).or_insert_with(|| sha.clone());
            if *known != sha {
                release.blocked = Some(tf!("El archivo de la {0} cambió después de publicarse. No la instalo.", release.version));
            }
        }
        let owner = app.repo.split('/').next().unwrap_or_default();
        let theirs = release.page.strip_prefix("https://github.com/").and_then(|p| p.split('/').next());
        let known = |t: &str| t.eq_ignore_ascii_case(owner) || app.heirs.iter().any(|h| h.eq_ignore_ascii_case(t));
        if !theirs.is_some_and(known) {
            let who = theirs.unwrap_or(t!("otra cuenta"));
            release.blocked = Some(tf!("El repositorio ahora es de {0}, no de {1}. No instalo nada suyo.", who, owner));
        }
    }
}

impl Work {
    fn empty() -> Self {
        Self {
            dir: PathBuf::new(),
            state: State::default(),
            shared: Arc::default(),
            leaving: Arc::default(),
            wake: Box::new(|| {}),
            retries: BTreeMap::new(),
            net: Net::new(),
            phases: BTreeMap::new(),
            warnings: BTreeMap::new(),
            entries: Vec::new(),
            processes: None,
            offline: None,
            probe: None,
            queue: Vec::new(),
            renewed: None,
        }
    }

    fn run(mut self, inbox: &Receiver<Order>) {
        let _ = std::fs::remove_dir_all(self.downloads());
        self.look();
        self.publish();
        let mut next = Instant::now();
        loop {
            let wait = if self.queue.is_empty() { next.saturating_duration_since(Instant::now()) } else { Duration::ZERO };
            match inbox.recv_timeout(wait) {
                Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(order) => {
                    self.obey(order);
                    self.publish();
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !self.queue.is_empty() {
                let (id, version) = self.queue.remove(0);
                self.install(&id, &version, true);
                self.publish();
                continue;
            }
            next = Instant::now() + TICK;
            self.look();
            let due: Vec<App> = self.state.apps().into_iter().filter(|a| self.is_due(&a.id)).collect();
            if !due.is_empty() {
                self.check(&due);
            }
            self.notify();
            if self.automatic() {
                // Lo que se cambió durante la descarga se atiende antes de seguir con la siguiente.
                next = Instant::now();
            }
            self.publish();
        }
        self.save();
    }

    fn downloads(&self) -> PathBuf {
        self.dir.join("descargas")
    }

    fn is_due(&self, id: &str) -> bool {
        let rested = self.retries.get(id).is_none_or(|(_, at)| Instant::now() >= *at);
        rested && now() - self.checked(id) >= CHECK_EVERY
    }

    fn checked(&self, id: &str) -> i64 {
        // Un reloj que retrocede no debe dejar de consultar.
        self.state.memory.get(id).map_or(0, |m| if m.checked > now() { 0 } else { m.checked })
    }

    fn save(&mut self) {
        if let Err(e) = self.state.save(&self.dir) {
            self.say(tf!("No pude guardar los datos de Solera: {0}", e), Mark::Bad);
        }
    }

    fn say(&self, text: impl Into<String>, mark: Mark) {
        lock(&self.shared).says.push((text.into(), mark));
        (self.wake)();
    }

    fn app(&self, id: &str) -> Option<App> {
        self.state.apps().into_iter().find(|a| a.id == id)
    }

    /// Mira qué hay instalado y qué está abierto.
    fn look(&mut self) {
        self.entries = system::installed();
        self.processes = system::processes();
        for app in self.state.apps() {
            if let (_, Some(path)) = self.find(&app) {
                self.state.memory.entry(app.id).or_default().located = Some(path);
            }
        }
    }

    fn find(&self, app: &App) -> (Found, Option<PathBuf>) {
        if app.is_self() {
            let version = self.renewed.as_ref().map_or(env!("CARGO_PKG_VERSION"), |r| &r.version).to_owned();
            return (detect::this(version), None);
        }
        detect::find(app, &self.entries, self.processes.as_deref().unwrap_or_default(), self.state.memory.get(&app.id))
    }

    /// Sin lista de procesos no se puede saber, así que cuenta como abierta.
    fn is_running(&self, app: &App, found: &Found) -> bool {
        let Some(copy) = &found.copy else { return false };
        if app.is_self() {
            // Windows deja apartar un programa abierto. El cambio se nota al reiniciar.
            return false;
        }
        if app.kind == Kind::Portable {
            // Vive en una carpeta cualquiera, quizá con otras apps: solo cuenta su propio archivo.
            let same = |p: &Process| p.path.as_ref().is_some_and(|p| system::inside(p, &copy.exe));
            return self.processes.as_ref().is_none_or(|list| list.iter().any(same));
        }
        self.processes.as_ref().is_none_or(|list| system::is_running(list, &copy.root, &app.exe))
    }

    fn plan(&self, app: &App, found: &Found) -> Plan {
        let Some(memory) = self.state.memory.get(&app.id) else { return Plan::default() };
        if found.hands_off {
            return Plan::default();
        }
        let installed = found.copy.as_ref().map(|c| (c.version.as_str(), c.form));
        rules::plan(app, installed, &memory.releases, &memory.skipped, memory.mode.days(self.state.settings.days), now())
    }

    /// Lo que necesita al usuario no se promete ni se hace solo.
    fn is_alone(&self, app: &App, found: &Found) -> bool {
        let mode = self.state.memory.get(&app.id).map_or(Mode::General, |m| m.mode);
        let reachable = found.copy.as_ref().is_some_and(|c| !c.machine);
        self.state.settings.automatic && mode != Mode::Notify && app.kind != Kind::Visible && reachable
    }

    fn own(&self, app: &App, found: &Found) -> Option<Own> {
        let copy = found.copy.as_ref()?;
        own::of(&app.id, (copy.form == Form::Portable).then_some(copy.root.as_path()))
    }

    fn publish(&self) {
        let views = self.state.apps().into_iter().map(|app| {
            let found = self.find(&app).0;
            let memory = self.state.memory.get(&app.id).cloned().unwrap_or_default();
            let installed = found.copy.as_ref().map(|c| c.version.as_str());
            View {
                plan: self.plan(&app, &found),
                mode: memory.mode,
                skipped: memory.skipped,
                phase: self.phases.get(&app.id).copied().unwrap_or_default(),
                running: self.is_running(&app, &found),
                updates_itself: self.own(&app, &found).and_then(|o| o.is_on()),
                alone: self.is_alone(&app, &found),
                // Si ya se puso esa versión por otro camino, el fallo no cuenta.
                failure: memory.failure.filter(|f| installed.is_none_or(|v| app.is_newer(&f.version, v))).map(|f| f.text),
                warning: self.warnings.get(&app.id).cloned(),
                checked: memory.checked,
                found,
                app,
            }
        });
        let views = views.collect();
        let mut shared = lock(&self.shared);
        shared.views = views;
        shared.history.clone_from(&self.state.history);
        shared.probe.clone_from(&self.probe);
        shared.offline.clone_from(&self.offline);
        shared.renewed.clone_from(&self.renewed);
        shared.now = now();
        drop(shared);
        (self.wake)();
    }

    /// Cambia solo la fase, sin volver a leer el equipo.
    fn phase(&mut self, id: &str, phase: Phase) {
        self.phases.insert(id.to_owned(), phase);
        if let Some(view) = lock(&self.shared).views.iter_mut().find(|v| v.app.id == id) {
            view.phase = phase;
        }
        (self.wake)();
    }

    fn check(&mut self, apps: &[App]) {
        self.offline = None;
        for app in apps {
            if self.leaving.load(Ordering::Relaxed) {
                break;
            }
            self.phase(&app.id, Phase::Checking);
            let list = self.net.releases(app.repo_id);
            let releases = list.and_then(|l| {
                release::read(app, &l).ok_or_else(|| t!("GitHub devolvió una respuesta que no se pudo leer.").into())
            });
            self.phase(&app.id, Phase::Idle);
            match releases {
                Ok(mut releases) => {
                    self.retries.remove(&app.id);
                    let memory = self.state.memory.entry(app.id.clone()).or_default();
                    vet(app, &mut releases, &mut memory.digests);
                    let (blocked, form) = (releases.iter().find_map(|r| r.blocked.clone()), Form::Installed);
                    let bare = releases.first().is_some_and(|r| r.blocked.is_none() && rules::file(r, form).is_none());
                    let bare = bare.then(|| t!("La última versión no trae un archivo que pueda verificar.").to_owned());
                    (memory.releases, memory.checked) = (releases, now());
                    match blocked.or(bare) {
                        Some(text) => self.warnings.insert(app.id.clone(), text),
                        None => self.warnings.remove(&app.id),
                    };
                }
                Err(e) => {
                    let (fails, _) = self.retries.get(&app.id).copied().unwrap_or((0, Instant::now()));
                    let wait = (RETRY * 2_u32.pow(fails.min(9))).min(Duration::from_secs(CHECK_EVERY as u64));
                    self.retries.insert(app.id.clone(), (fails + 1, Instant::now() + wait));
                    self.offline = Some(e);
                }
            }
        }
        self.save();
    }

    /// Un solo aviso por versión, aunque falten días para instalarla.
    fn notify(&mut self) {
        let mut lines = Vec::new();
        for app in self.state.apps() {
            let found = self.find(&app).0;
            if found.copy.is_none() {
                continue;
            }
            let plan = self.plan(&app, &found);
            let alone = self.is_alone(&app, &found);
            let memory = self.state.memory.entry(app.id.clone()).or_default();
            let days = memory.mode.days(self.state.settings.days);
            let ready = plan.ready.filter(|_| !alone);
            let Some(next) = plan.notice.or(ready) else { continue };
            if memory.notified.as_ref() == Some(&next.version) {
                continue;
            }
            memory.notified = Some(next.version.clone());
            let left = i64::from(days.install) * DAY - (now() - next.since);
            let when = if alone { tf!("se instala {0}", ahead(left)) } else { t!("puedes instalarla cuando quieras").into() };
            lines.push(format!("{} {}: {when}", app.name, next.version));
        }
        if !lines.is_empty() {
            let title = if lines.len() == 1 { t!("Hay una versión nueva") } else { t!("Hay versiones nuevas") };
            lock(&self.shared).notes.push(Note { title: title.into(), text: lines.join("\n"), important: true });
            self.save();
        }
    }

    /// Instala como mucho una app y dice si lo intentó.
    fn automatic(&mut self) -> bool {
        self.state.settings = lock(&self.shared).settings.clone();
        for app in self.state.apps() {
            // Si la última consulta falló, no hay red: no es un fallo de la app.
            if self.retries.contains_key(&app.id) {
                continue;
            }
            let found = self.find(&app).0;
            let Some(ready) = self.plan(&app, &found).ready else { continue };
            let memory = self.state.memory.get(&app.id).cloned().unwrap_or_default();
            let failed = memory.failure.is_some_and(|f| f.version == ready.version && now() - f.at < DAY);
            if !failed && self.is_alone(&app, &found) && !self.is_running(&app, &found) {
                self.install(&app.id, &ready.version, false);
                return true;
            }
        }
        false
    }

    /// Lo automático se confirma con los datos y los ajustes de ahora: la espera pudo empezar de nuevo.
    fn still(&mut self, app: &App, version: &str, asked: bool) -> Result<(), String> {
        self.state.settings = lock(&self.shared).settings.clone();
        let found = self.find(app).0;
        let ready = self.plan(app, &found).ready.is_some_and(|r| r.version == version);
        if self.leaving.load(Ordering::Relaxed) || !(asked || ready && self.is_alone(app, &found)) {
            return Err(net::CANCELLED.into());
        }
        Ok(())
    }

    fn install(&mut self, id: &str, version: &str, asked: bool) {
        let Some(app) = self.app(id) else { return };
        let before = self.find(&app).0.copy;
        let result = self.try_install(&app, version, asked);
        self.phase(id, Phase::Idle);
        let _ = std::fs::remove_dir_all(self.downloads());
        if result.as_ref().is_err_and(|e| e == net::CANCELLED) {
            return;
        }
        self.look();
        let memory = self.state.memory.entry(id.to_owned()).or_default();
        match result {
            Ok(text) => {
                memory.failure = None;
                self.state.log(now(), &app.name, text.clone(), Mark::Good);
                if !asked {
                    let old = before.map_or_else(String::new, |c| tf!("Tenías la {0}.", c.version));
                    lock(&self.shared).notes.push(Note { title: format!("{}: {text}", app.name), text: old, important: false });
                }
                self.say(format!("{}: {text}", app.name), Mark::Good);
            }
            Err(text) => {
                memory.failure = Some(Failure { version: version.to_owned(), at: now(), text: text.clone() });
                self.state.log(now(), &app.name, format!("{version}: {text}"), Mark::Bad);
                if !asked {
                    let title = tf!("No pude actualizar {0}", app.name);
                    lock(&self.shared).notes.push(Note { title, text: text.clone(), important: true });
                }
                self.say(format!("{}: {text}", app.name), Mark::Bad);
            }
        }
        self.save();
    }

    fn try_install(&mut self, app: &App, version: &str, asked: bool) -> Result<String, String> {
        if now() - self.checked(&app.id) > FRESH {
            self.check(std::slice::from_ref(app));
            if let Some(e) = self.offline.clone() {
                return Err(if asked { e } else { net::CANCELLED.into() });
            }
        }
        self.still(app, version, asked)?;
        let found = self.find(app).0;
        if found.hands_off {
            return Err(found.note.unwrap_or_else(|| t!("No reconozco esa copia.").into()));
        }
        let form = found.copy.as_ref().map_or(Form::Fresh, |c| c.form);
        let releases = self.state.memory.get(&app.id).map(|m| m.releases.clone()).unwrap_or_default();
        let release = releases.into_iter().find(|r| r.version == version).ok_or(t!("Esa versión ya no está publicada."))?;
        if let Some(why) = release.blocked {
            return Err(why);
        }
        let asset = rules::file(&release, form).cloned().ok_or(t!("Esa versión no trae un archivo que pueda verificar."))?;
        let closed = |work: &mut Self| {
            work.processes = system::processes();
            if work.is_running(app, &found) {
                Err(tf!("Ciérrala del todo, también en la bandeja del sistema, para instalar la {0}.", version))
            } else {
                Ok(())
            }
        };
        closed(self)?;
        let folder = self.downloads();
        std::fs::create_dir_all(&folder).map_err(|e| tf!("No pude crear la carpeta de descargas: {0}", e))?;
        // El nombre viene de un patrón conocido, pero igual se descarta cualquier carpeta que traiga.
        let name = Path::new(&asset.name).file_name().ok_or(t!("El nombre del archivo no es válido."))?;
        let file = folder.join(name);
        self.phase(&app.id, Phase::Downloading(0.0));
        let (shared, wake, id, leaving) = (&self.shared, &self.wake, &app.id, &self.leaving);
        let mut last = Instant::now();
        self.net.download(&asset, &file, |part| {
            if last.elapsed() > Duration::from_millis(80) {
                last = Instant::now();
                if let Some(view) = lock(shared).views.iter_mut().find(|v| v.app.id == *id) {
                    view.phase = Phase::Downloading(part);
                }
                wake();
            }
            !leaving.load(Ordering::Relaxed)
        })?;
        self.still(app, version, asked)?;
        closed(self)?;
        let kind = install::kind(app, &file);
        if kind == Kind::Visible && !asked {
            return Err(t!("Su instalador necesita que completes los pasos: haz clic en Actualizar.").into());
        }
        if net::sha256(&file).ok() != asset.sha256 {
            return Err(t!("La descarga cambió en el disco. No la instalo.").into());
        }
        self.phase(&app.id, Phase::Installing);
        if app.is_self() {
            let real = system::file_version(&file);
            if real.and_then(|v| app.compare(&v, version)).is_none_or(|o| o.is_ne()) {
                return Err(tf!("Ese archivo no es la {0}. No lo instalo.", version));
            }
        }
        let placed = install::apply(app, found.copy.as_ref(), &file, self.state.settings.folder.as_deref())?;
        if app.is_self() {
            self.renewed = Some(Renewed { version: version.to_owned(), asked });
            return Ok(tf!("actualizada a la {0}", version));
        }
        if let Some(known) = self.state.custom.iter_mut().find(|a| a.id == app.id) {
            known.kind = kind;
        }
        if let Some(exe) = placed {
            let memory = self.state.memory.entry(app.id.clone()).or_default();
            memory.placed = Placed::new(version, &exe);
            memory.located = Some(exe);
        }
        self.look();
        // Lo que cuenta es lo que quedó en el equipo, no lo que dijo el instalador.
        let left = self.find(app).0.copy;
        match left {
            Some(copy) if app.compare(&copy.version, version).is_some_and(|o| o.is_ge()) => {
                Ok(if form == Form::Fresh { tf!("instalada la {0}", version) } else { tf!("actualizada a la {0}", version) })
            }
            Some(copy) => Err(tf!("El instalador terminó, pero sigue la {0}.", copy.version)),
            None if app.custom => Ok(tf!("instalador de la {0} completado, pero no la encuentro en el equipo", version)),
            None => Err(t!("El instalador terminó, pero no encuentro la app.").into()),
        }
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Check => {
                self.look();
                let apps = self.state.apps();
                self.check(&apps);
                self.notify();
                match &self.offline {
                    Some(e) => self.say(e.clone(), Mark::Bad),
                    None => self.say(t!("Todo consultado"), Mark::Good),
                }
            }
            Order::Install { id, version } => {
                self.phases.insert(id.clone(), Phase::Queued);
                self.queue.push((id, version));
            }
            Order::InstallAll => {
                for app in self.state.apps().into_iter().filter(|a| !a.personal) {
                    let found = self.find(&app).0;
                    let queued = self.queue.iter().any(|(id, _)| *id == app.id);
                    let ready = self.plan(&app, &found).ready.filter(|_| found.copy.is_none() && !queued);
                    if let Some(ready) = ready {
                        self.phases.insert(app.id.clone(), Phase::Queued);
                        self.queue.push((app.id, ready.version));
                    }
                }
            }
            Order::Skip { id, version } => self.state.memory.entry(id).or_default().skipped.push(version),
            Order::Unskip(id) => self.state.memory.entry(id).or_default().skipped.clear(),
            Order::Mode(id, mode) => self.state.memory.entry(id).or_default().mode = mode,
            Order::Locate(id, path) => self.locate(&id, path),
            Order::OwnUpdater { id, on } => self.own_updater(&id, on),
            Order::Settings => self.state.settings = lock(&self.shared).settings.clone(),
            Order::Probe(text) => self.look_up(&text),
            Order::Forget => self.probe = None,
            Order::Add { file, installer } => {
                if let Some(p) = self.probe.take() {
                    let app = catalog::custom(&p.repo, p.repo_id, &p.about, &p.version, &file, installer);
                    self.state.add(app);
                    let added: Vec<App> = self.state.apps().into_iter().filter(|a| a.repo_id == p.repo_id).collect();
                    self.check(&added);
                }
            }
            Order::Remove(id) => {
                self.queue.retain(|(queued, _)| *queued != id);
                self.state.remove(&id);
            }
            Order::Export(path) => match self.state.export(&path) {
                Ok(()) => self.say(t!("Lista exportada"), Mark::Good),
                Err(e) => self.say(tf!("No pude guardar la lista: {0}", e), Mark::Bad),
            },
            Order::Import(path) => {
                let text = std::fs::read_to_string(&path).map_err(|e| tf!("No pude abrir la lista: {0}", e));
                match text.and_then(|t| self.state.import(&t)) {
                    Ok(0) => self.say(t!("Ya tenías todo lo de esa lista"), Mark::Note),
                    Ok(n) => {
                        let new: Vec<App> = self.state.apps().into_iter().filter(|a| self.checked(&a.id) == 0).collect();
                        self.check(&new);
                        self.say(if n == 1 { t!("Añadida una app").into() } else { tf!("Añadidas {0} apps", n) }, Mark::Good);
                    }
                    Err(e) => self.say(e, Mark::Bad),
                }
            }
            Order::Open(id) => {
                let copy = self.app(&id).and_then(|a| self.find(&a).0.copy);
                if let Some(Err(e)) = copy.map(|c| install::open(&c.exe)) {
                    self.say(e, Mark::Bad);
                }
            }
            Order::Stop => {}
        }
        self.save();
    }

    fn locate(&mut self, id: &str, path: Option<PathBuf>) {
        let Some(app) = self.app(id) else { return };
        if let Some(path) = &path {
            let own = self.entries.iter().any(|e| e.key.eq_ignore_ascii_case(&app.key) && system::inside(path, &e.dir));
            if own {
                return self.say(t!("Esa es la copia instalada, ya la gestiono."), Mark::Note);
            }
            let placed = self.state.memory.get(id).and_then(|m| m.placed.as_ref());
            if let Err(e) = detect::portable(&app, path, placed) {
                return self.say(e, Mark::Bad);
            }
        }
        self.state.memory.entry(id.to_owned()).or_default().located = path;
    }

    fn own_updater(&mut self, id: &str, on: bool) {
        let Some(app) = self.app(id) else { return };
        let found = self.find(&app).0;
        let Some(own) = self.own(&app, &found) else { return };
        self.processes = system::processes();
        if own.closed_only && self.is_running(&app, &found) {
            return self.say(
                tf!("Cierra {0} del todo, también en la bandeja del sistema, y vuelve a intentarlo.", app.name),
                Mark::Note,
            );
        }
        match own.set(on) {
            Ok(()) if on => self.say(tf!("{0} vuelve a actualizarse sola", app.name), Mark::Note),
            Ok(()) => {
                self.state.log(now(), &app.name, t!("actualización automática desactivada"), Mark::Note);
                self.say(tf!("{0} ya no se actualiza sola", app.name), Mark::Good);
            }
            Err(e) => self.say(e, Mark::Bad),
        }
    }

    fn look_up(&mut self, text: &str) {
        let Some(repo) = catalog::parse_repo(text) else {
            self.probe = Some(Probe {
                error: Some(t!("Escribe dueño/repositorio o pega el enlace de GitHub.").into()),
                ..Probe::default()
            });
            return;
        };
        self.probe = Some(Probe { busy: true, repo: repo.clone(), ..Probe::default() });
        self.publish();
        let found = self.net.repo(&repo).and_then(|(repo_id, repo, about)| {
            let list = self.net.releases(repo_id)?;
            let stable = list.as_array().into_iter().flatten().find(|r| release::is_stable(r));
            let latest = stable.ok_or(t!("No tiene versiones estables publicadas."))?;
            let files = catalog::candidates(&release::asset_names(latest));
            if files.is_empty() {
                return Err(t!("Su última versión no trae un .exe ni un .msi para Windows de 64 bits.").into());
            }
            let version = crate::version::clean(latest["tag_name"].as_str().unwrap_or_default()).to_owned();
            Ok(Probe { busy: false, repo, repo_id, about, version, files, error: None })
        });
        self.probe = Some(found.unwrap_or_else(|e| Probe { repo, error: Some(e), ..Probe::default() }));
    }
}

/// «mañana», «en 2 días». Redondea hacia arriba para no prometer antes de tiempo.
pub fn ahead(seconds: i64) -> String {
    match seconds {
        ..=0 => t!("ahora").into(),
        1..=3600 => t!("en menos de una hora").into(),
        s if s < DAY => tf!("en {0} horas", (s + 3599) / 3600),
        s if s == DAY => t!("en 1 día").into(),
        s => tf!("en {0} días", (s + DAY - 1) / DAY),
    }
}

/// «hoy», «hace 2 días».
pub fn ago(seconds: i64) -> String {
    match seconds {
        ..60 => t!("ahora mismo").into(),
        s if s < 3600 => tf!("hace {0} min", s / 60),
        s if s < DAY => tf!("hace {0} h", s / 3600),
        s if s < 2 * DAY => t!("hace 1 día").into(),
        s => tf!("hace {0} días", s / DAY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::Asset;

    fn release(sha: char, owner: &str) -> Release {
        let asset = Asset { name: "a.exe".into(), url: String::new(), size: 1, sha256: Some(sha.to_string().repeat(64)) };
        let page = format!("https://github.com/{owner}/rustyfiles/releases/tag/v1");
        Release { version: "1.0.0".into(), page, since: 0, update: Some(asset), fresh: None, portable: None, blocked: None }
    }

    #[test]
    fn a_replaced_file_or_a_new_owner_blocks_the_version() {
        let mut app = catalog::builtin().remove(0);
        let mut digests = BTreeMap::new();
        let mut check = |release: Release| {
            let mut list = [release];
            vet(&app, &mut list, &mut digests);
            list[0].blocked.clone()
        };
        assert_eq!(check(release('a', "gelenmedya")), None);
        assert_eq!(check(release('a', "GelenMedya")), None);
        assert!(check(release('b', "gelenmedya")).unwrap().contains("cambió"));
        assert!(check(release('a', "otro")).unwrap().contains("otro"));
        assert_eq!(check(release('a', "gelenmedya")), None);
        app.heirs = vec!["casa-nueva".into()];
        let mut moved = [release('a', "Casa-Nueva"), release('a', "otro")];
        vet(&app, &mut moved, &mut BTreeMap::new());
        assert!(moved[0].blocked.is_none() && moved[1].blocked.is_some());
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!(
            (ahead(2 * DAY).as_str(), ahead(DAY + 1).as_str(), ahead(7200).as_str()),
            ("en 2 días", "en 2 días", "en 2 horas")
        );
        assert_eq!(
            (ago(30).as_str(), ago(DAY).as_str(), ago(3 * DAY + 5).as_str()),
            ("ahora mismo", "hace 1 día", "hace 3 días")
        );
    }
}
