use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, Color32, Context, Frame, Layout, Margin, Modal, OpenUrl, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, UiBuilder, ViewportCommand, pos2, vec2,
};

use crate::catalog::{self, App};
use crate::engine::{Engine, Order, Phase, Snapshot, View, ago, ahead};
use crate::release::{DAY, Form};
use crate::rules::{Days, Mode};
use crate::startup;
use crate::state::{Mark, State};
use crate::theme::{self, DANGER, OK, TEXT, TEXT_2, TEXT_3, WARN, alpha, icon, white};
use crate::tray::{Ask, Tray};
use crate::widgets::{icon_button, primary_button, segmented, switch, text_button, text_button_if};
use crate::window::{self, TITLEBAR};

const SIDEBAR: f32 = 196.0;
const MARGIN: f32 = 28.0;
const SAY_FOR: f64 = 5.0;
const ACCENT: Color32 = Color32::from_rgb(168, 168, 182);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Apps,
    History,
    Settings,
}

#[derive(Default)]
struct Adding {
    text: String,
    file: usize,
    installer: Option<bool>,
}

pub struct Solera {
    engine: Engine,
    snap: Snapshot,
    tray: Tray,
    page: Page,
    adding: Option<Adding>,
    toasts: Vec<(String, Mark, f64)>,
    startup: bool,
    hidden: bool,
    quitting: bool,
    /// Empezó en la bandeja y aún no se ha mostrado.
    cloaked: bool,
    tray_noted: bool,
}

fn color(mark: Mark) -> Color32 {
    match mark {
        Mark::Good => OK,
        Mark::Bad => DANGER,
        Mark::Note => WARN,
    }
}

fn label(ui: &mut Ui, text: impl Into<String>, font: egui::FontId, color: Color32) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text.into()).font(font).color(color)).wrap())
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new().fill(Color32::from_black_alpha(72)).stroke(Stroke::new(1.0, white(0.055))).corner_radius(16);
    frame
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn chip(ui: &mut Ui, text: &str, ink: Color32) {
    let galley = ui.painter().layout_no_wrap(text.into(), theme::medium(11.0), ink);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, alpha(ink, 0.13));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
}

/// La espera dibujada: cada versión avanza desde que sale hasta el día en que se instala.
fn rest_track(ui: &mut Ui, view: &View, days: Days, now: i64) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    let paint = ui.painter();
    let line = Rect::from_min_max(pos2(area.left() + 6.0, area.top() + 21.0), pos2(area.right() - 6.0, area.top() + 24.0));
    let total = f64::from(days.install.max(1)) * DAY as f64;
    let at = |days: f64| line.left() + line.width() * (days * DAY as f64 / total).clamp(0.0, 1.0) as f32;
    paint.rect_filled(line, 1.5, white(0.10));
    let oldest = view.plan.waiting.iter().map(|p| now - p.since).max().unwrap_or(0) as f64 / DAY as f64;
    paint.rect_filled(Rect::from_min_max(line.min, pos2(at(oldest), line.bottom())), 1.5, white(0.32));
    let marks = [
        (0, "Sale", Align2::LEFT_TOP),
        (days.notify, "Aviso", Align2::CENTER_TOP),
        (days.install, "Se instala", Align2::RIGHT_TOP),
    ];
    for (day, name, align) in marks {
        if name == "Aviso" && (day == 0 || day >= days.install) {
            continue;
        }
        let x = at(f64::from(day));
        paint.rect_filled(Rect::from_center_size(pos2(x, line.center().y), vec2(2.0, 9.0)), 1.0, white(0.30));
        let text = if day == 0 { name.into() } else { format!("{name} · {day} d") };
        paint.text(pos2(x, area.top() + 31.0), align, text, theme::regular(11.0), TEXT_3);
    }
    let mut free = f32::INFINITY;
    let mut dots: Vec<_> = view.plan.waiting.iter().map(|p| (at((now - p.since) as f64 / DAY as f64), &p.version)).collect();
    dots.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (x, version) in dots {
        paint.circle_filled(pos2(x, line.center().y), 6.5, theme::BACK);
        paint.circle_filled(pos2(x, line.center().y), 4.5, TEXT);
        let galley = paint.layout_no_wrap(version.clone(), theme::medium(11.5), TEXT);
        let left = (x - galley.size().x / 2.0).clamp(area.left(), area.right() - galley.size().x);
        if left + galley.size().x + 8.0 < free {
            free = left;
            paint.galley(pos2(left, area.top()), galley, TEXT);
        }
    }
}

/// Lo que pasa con la app, en una línea.
fn status(view: &View, automatic: bool, general: Days, now: i64) -> (String, Color32) {
    let days = view.mode.days(general);
    match view.phase {
        Phase::Queued => return ("En cola".into(), TEXT_2),
        Phase::Checking => return ("Consultando GitHub…".into(), TEXT_2),
        Phase::Downloading(part) => return (format!("Descargando y verificando… {:.0} %", part * 100.0), TEXT),
        Phase::Installing => return ("Instalando…".into(), TEXT),
        Phase::Idle => {}
    }
    if view.found.hands_off {
        return (view.found.note.clone().unwrap_or_default(), WARN);
    }
    if let Some(text) = &view.failure {
        return (text.clone(), DANGER);
    }
    let alone = automatic && view.mode != Mode::Notify && view.app.kind != catalog::Kind::Visible;
    let machine = view.found.copy.as_ref().is_some_and(|c| c.machine);
    if let Some(ready) = &view.plan.ready {
        let age = ago(now - ready.since);
        return match (&view.found.copy, view.running) {
            (None, _) => (format!("La {} salió {age}. Lista para instalar", ready.version), TEXT_2),
            (_, true) => (
                format!(
                    "La {} está lista. Se instala cuando cierres la app del todo, también en la bandeja del sistema",
                    ready.version
                ),
                WARN,
            ),
            _ if machine => (format!("La {} está lista. Pide permiso de administrador: pulsa Actualizar", ready.version), WARN),
            _ if alone => (format!("La {} está lista y se instala en un momento", ready.version), OK),
            _ => (format!("La {} salió {age}. Lista para actualizar", ready.version), OK),
        };
    }
    // La primera en cumplir los días es la que antes salió.
    if let Some(next) = view.plan.waiting.iter().min_by_key(|p| p.since) {
        let left = ahead(i64::from(days.install) * DAY - (now - next.since));
        let what = if alone && view.found.copy.is_some() { "se instala" } else { "lista" };
        let ink = if view.plan.notice.is_some() { WARN } else { TEXT_2 };
        return (format!("La {} salió {}; {what} {left}", next.version, ago(now - next.since)), ink);
    }
    match &view.found.copy {
        _ if view.checked == 0 => ("Sin consultar todavía".into(), TEXT_3),
        Some(_) => ("Al día".into(), OK),
        None => ("No hay ninguna versión lista para instalar".into(), TEXT_3),
    }
}

impl Solera {
    pub fn new(cc: &eframe::CreationContext<'_>, hidden: bool, dir: PathBuf, state: State) -> Self {
        theme::install(&cc.egui_ctx);
        window::round_corners(cc);
        if hidden {
            window::cloak(cc, true);
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        let wake = || {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let engine = Engine::spawn(dir, state, wake());
        Self {
            snap: engine.snapshot(),
            engine,
            tray: Tray::spawn(wake()),
            page: Page::Apps,
            adding: None,
            toasts: Vec::new(),
            startup: startup::is_on(),
            hidden,
            quitting: false,
            cloaked: hidden,
            tray_noted: false,
        }
    }

    fn unhide(&mut self, ctx: &Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Tras actualizarse a sí misma. Con la ventana abierta espera, salvo que lo pidieras tú.
    fn reopen(&mut self, ctx: &Context, now: bool) {
        let Some(renewed) = &self.snap.renewed else { return };
        let idle = self.snap.views.iter().all(|v| v.phase == Phase::Idle);
        if self.quitting || !idle || !(now || renewed.asked || self.hidden) {
            return;
        }
        crate::REOPEN.store(if self.hidden { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn attend_tray(&mut self, ctx: &Context) {
        while let Some(ask) = self.tray.poll() {
            match ask {
                Ask::Open => self.unhide(ctx),
                Ask::Check => self.engine.send(Order::Check),
                Ask::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        let closing = !self.hidden && !self.quitting && ctx.input(|i| i.viewport().close_requested());
        if closing && self.snap.settings.to_tray && self.tray.is_shown() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !std::mem::replace(&mut self.tray_noted, true) {
                self.tray.notify(
                    "Solera sigue abierta",
                    "Está en la bandeja del sistema. Para cerrarla del todo, clic derecho y «Salir»",
                );
            }
            self.hidden = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn set_startup(&mut self, ctx: &Context, on: bool) {
        if let Err(e) = startup::set(on) {
            self.toast(ctx, format!("No pude cambiar el inicio con Windows: {e}"), Mark::Bad);
        }
        self.startup = startup::is_on();
    }

    fn toast(&mut self, ctx: &Context, text: String, mark: Mark) {
        self.toasts.push((text, mark, ctx.input(|i| i.time)));
    }

    fn sidebar(&mut self, ui: &mut Ui, area: Rect) {
        ui.painter().rect_filled(area, 0.0, theme::SIDE);
        ui.painter().vline(area.right(), area.y_range(), Stroke::new(1.0, white(0.05)));
        ui.painter().text(area.min + vec2(24.0, 24.0), Align2::LEFT_CENTER, icon::REST, theme::icons(16.0), TEXT);
        ui.painter().text(area.min + vec2(48.0, 24.0), Align2::LEFT_CENTER, "Solera", theme::semibold(14.5), TEXT);
        let mut top = area.top() + 60.0;
        for (page, glyph, name) in [
            (Page::Apps, icon::APPS, "Apps"),
            (Page::History, icon::HISTORY, "Actividad"),
            (Page::Settings, icon::SETTINGS, "Ajustes"),
        ] {
            let rect = Rect::from_min_size(pos2(area.left() + 10.0, top), vec2(area.width() - 20.0, 34.0));
            let response = ui.interact(rect, egui::Id::unique(("sección", name)), Sense::click());
            let on = self.page == page;
            let fill = if on {
                0.10
            } else if response.hovered() {
                0.05
            } else {
                0.0
            };
            ui.painter().rect_filled(rect, 9.0, white(fill));
            let ink = if on { TEXT } else { TEXT_2 };
            ui.painter().text(rect.left_center() + vec2(18.0, 0.0), Align2::CENTER_CENTER, glyph, theme::icons(15.0), ink);
            ui.painter().text(rect.left_center() + vec2(38.0, 0.0), Align2::LEFT_CENTER, name, theme::medium(13.5), ink);
            crate::widgets::focus_ring(ui, &response, rect, 9.0);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
            if response.clicked() {
                self.page = page;
            }
            top += 38.0;
        }
        let tall = if self.snap.offline.is_some() { 84.0 } else { 52.0 };
        let foot = Rect::from_min_max(pos2(area.left() + 18.0, area.bottom() - tall), area.max - vec2(12.0, 14.0));
        ui.scope_builder(UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)), |ui| {
            let busy = self.snap.views.iter().any(|v| v.phase == Phase::Checking);
            if icon_button(ui, icon::REFRESH, "Buscar versiones ahora", !busy).clicked() {
                self.engine.send(Order::Check);
            }
            let last = self.snap.views.iter().map(|v| v.checked).min().unwrap_or(0);
            let (text, ink) = match &self.snap.offline {
                _ if busy => ("Consultando…".into(), TEXT_3),
                Some(e) => (e.clone(), WARN),
                None if last == 0 => ("Sin consultar".into(), TEXT_3),
                None => (format!("Consultado {}", ago(self.snap.now - last)), TEXT_3),
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| label(ui, text, theme::regular(11.5), ink));
        });
    }

    fn header(ui: &mut Ui, title: &str, subtitle: &str, right: impl FnOnce(&mut Ui)) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new(title).font(theme::semibold(26.0)));
                ui.label(RichText::new(subtitle).font(theme::regular(13.0)).color(TEXT_2));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), right);
        });
        ui.add_space(12.0);
    }

    fn apps(&mut self, ui: &mut Ui) {
        let snap = self.snap.clone();
        let (personal, shown): (Vec<_>, Vec<_>) = snap.views.iter().filter(|v| !v.app.is_self()).partition(|v| v.app.personal);
        let missing = shown.iter().filter(|v| v.found.copy.is_none() && v.plan.ready.is_some() && v.phase == Phase::Idle).count();
        let ready = shown.iter().filter(|v| v.found.copy.is_some() && v.plan.ready.is_some()).count();
        let resting = shown.iter().filter(|v| v.found.copy.is_some() && !v.plan.waiting.is_empty()).count();
        let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        let subtitle = match (ready, resting) {
            (0, 0) if missing > 0 => plural(missing, "app lista para instalar", "apps listas para instalar"),
            (0, 0) => "Nada pendiente".to_owned(),
            (0, r) => plural(r, "app con una versión en espera", "apps con versiones en espera"),
            (n, _) => plural(n, "app lista para actualizar", "apps listas para actualizar"),
        };
        Self::header(ui, "Apps", &subtitle, |ui| {
            if missing > 0 && primary_button(ui, icon::DOWNLOAD, &format!("Instalar todo ({missing})"), true).clicked() {
                self.engine.send(Order::InstallAll);
            }
            if text_button(ui, icon::PLUS, "Añadir de GitHub").clicked() {
                self.engine.send(Order::Forget);
                self.adding = Some(Adding::default());
            }
        });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            if !self.startup && cfg!(windows) {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        label(ui, "Para avisarte y actualizar, Solera tiene que estar abierta.", theme::regular(13.0), TEXT_2);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if text_button(ui, icon::CHECK, "Iniciar con Windows").clicked() {
                                self.set_startup(&ui.ctx().clone(), true);
                            }
                        });
                    });
                });
            }
            for view in shown {
                self.app_card(ui, view);
            }
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    label(
                        ui,
                        "¿Usas otra app de GitHub? Pega su enlace y Solera también la actualiza.",
                        theme::regular(13.0),
                        TEXT_2,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if text_button(ui, icon::PLUS, "Pegar enlace").clicked() {
                            self.engine.send(Order::Forget);
                            self.adding = Some(Adding::default());
                        }
                    });
                });
            });
            if !personal.is_empty() {
                self.personal(ui, &personal);
            }
            ui.add_space(20.0);
        });
    }

    fn personal(&self, ui: &mut Ui, views: &[&View]) {
        let open = self.snap.settings.personal;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
        let ink = if response.hovered() { TEXT_2 } else { TEXT_3 };
        let glyph = if open { icon::DOWN } else { icon::RIGHT };
        ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::CENTER_CENTER, glyph, theme::icons(13.0), ink);
        let text =
            ui.painter().text(rect.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, "Personales", theme::medium(12.5), ink);
        let news = |v: &&&View| v.found.copy.is_some() && (v.plan.ready.is_some() || v.plan.notice.is_some());
        if !open && views.iter().any(|v| news(&v)) {
            ui.painter().circle_filled(pos2(text.right() + 10.0, rect.center().y), 3.0, WARN);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, "Personales"));
        if response.clicked() {
            let settings = crate::state::Settings { personal: !open, ..self.snap.settings };
            self.engine.send(Order::Settings(settings));
        }
        if open {
            for view in views {
                self.app_card(ui, view);
            }
        }
    }

    fn app_card(&self, ui: &mut Ui, view: &View) {
        let (app, now) = (&view.app, self.snap.now);
        let id = || app.id.clone();
        let general = self.snap.settings.days;
        ui.push_id(&app.id, |ui| {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (tile, _) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::hover());
                    ui.painter().rect_filled(tile, 11.0, white(0.08));
                    let letter: String = app.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                    ui.painter().text(tile.center(), Align2::CENTER_CENTER, letter, theme::semibold(18.0), TEXT);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&app.name).font(theme::semibold(15.0)));
                            if let Some(copy) = &view.found.copy {
                                let form = if copy.form == Form::Portable { "Portable" } else { "Instalada" };
                                chip(ui, &format!("{form} {}", copy.version), TEXT_2);
                            }
                        });
                        ui.label(RichText::new(&app.about).font(theme::regular(12.5)).color(TEXT_3));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.menu(ui, view);
                        let idle = view.phase == Phase::Idle && !view.found.hands_off;
                        if let Some(ready) = view.plan.ready.as_ref().filter(|_| idle) {
                            let name = if view.found.copy.is_some() { "Actualizar" } else { "Instalar" };
                            if primary_button(ui, icon::DOWNLOAD, name, !view.running).clicked() {
                                self.engine.send(Order::Install { id: id(), version: ready.version.clone() });
                            }
                        }
                        if view.found.copy.is_some()
                            && text_button_if(ui, icon::PLAY, "Abrir", view.phase != Phase::Installing).clicked()
                        {
                            self.engine.send(Order::Open(id()));
                        }
                    });
                });
                ui.add_space(4.0);
                let (text, ink) = status(view, self.snap.settings.automatic, general, now);
                let next = view.plan.ready.as_ref().or_else(|| view.plan.waiting.iter().min_by_key(|p| p.since));
                match next.filter(|_| view.phase == Phase::Idle && !view.found.hands_off) {
                    Some(next) => {
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let link = RichText::new("Novedades").font(theme::medium(12.5)).color(TEXT);
                                let link = ui.add(egui::Link::new(link));
                                if link.on_hover_text(format!("Lee en GitHub qué cambia en la {}", next.version)).clicked() {
                                    ui.ctx().open_url(OpenUrl::new_tab(&next.page));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    label(ui, text, theme::regular(13.0), ink);
                                });
                            });
                        });
                    }
                    None => {
                        label(ui, text, theme::regular(13.0), ink);
                    }
                }
                if let Phase::Downloading(part) = view.phase {
                    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
                    ui.painter().rect_filled(bar, 1.5, white(0.10));
                    ui.painter().rect_filled(
                        Rect::from_min_size(bar.min, vec2(bar.width() * part.clamp(0.0, 1.0), 3.0)),
                        1.5,
                        TEXT,
                    );
                }
                if !view.plan.waiting.is_empty() && view.found.copy.is_some() {
                    rest_track(ui, view, view.mode.days(general), now);
                }
                for text in
                    [view.warning.as_ref(), view.found.note.as_ref().filter(|_| !view.found.hands_off)].into_iter().flatten()
                {
                    label(ui, text, theme::regular(12.5), WARN);
                }
                if view.updates_itself == Some(true) {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(icon::ALERT).font(theme::icons(13.0)).color(WARN));
                        let text = "Se actualiza por su cuenta, sin esperar los días.";
                        ui.label(RichText::new(text).font(theme::regular(12.5)).color(TEXT_2));
                        if text_button(ui, icon::LOCK, "Desactivar").clicked() {
                            self.engine.send(Order::OwnUpdater { id: id(), on: false });
                        }
                    });
                }
            });
        });
    }

    fn menu(&self, ui: &mut Ui, view: &View) {
        let app = &view.app;
        let id = || app.id.clone();
        let button = icon_button(ui, icon::MORE, &format!("Más opciones de {}", app.name), true);
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END).show(|ui| {
            ui.set_min_width(250.0);
            let item =
                |ui: &mut Ui, text: &str| ui.add(egui::Button::new(RichText::new(text).font(theme::regular(13.0)))).clicked();
            for next in view.plan.waiting.iter().take(3).filter(|_| view.phase == Phase::Idle) {
                if item(ui, &format!("Instalar la {} sin esperar", next.version)) {
                    self.engine.send(Order::Install { id: id(), version: next.version.clone() });
                }
            }
            if let Some(next) = view.plan.waiting.first().or(view.plan.ready.as_ref())
                && item(ui, &format!("Omitir la {}", next.version))
            {
                self.engine.send(Order::Skip { id: id(), version: next.version.clone() });
            }
            if !view.skipped.is_empty() && item(ui, &format!("Dejar de omitir {}", view.skipped.join(", "))) {
                self.engine.send(Order::Unskip(id()));
            }
            if item(ui, "Abrir su página en GitHub") {
                ui.ctx().open_url(OpenUrl::new_tab(format!("https://github.com/{}/releases", app.repo)));
            }
            ui.separator();
            let days = self.snap.settings.days;
            let modes = [
                (Mode::General, format!("Avisar a los {} días, instalar a los {}", days.notify, days.install)),
                (Mode::Notify, "Avisar, pero instalar solo si yo lo pido".into()),
                (Mode::Now, "Instalar en cuanto salga".into()),
            ];
            for (mode, text) in modes {
                let mut line = egui::text::LayoutJob::default();
                let format = |font, color| egui::TextFormat { font_id: font, color, valign: Align::Center, ..Default::default() };
                let tick = if view.mode == mode { TEXT } else { Color32::TRANSPARENT };
                line.append(icon::CHECK, 0.0, format(theme::icons(13.0), tick));
                line.append(&text, 8.0, format(theme::regular(13.0), TEXT));
                if ui.add(egui::Button::new(line)).clicked() {
                    self.engine.send(Order::Mode(id(), mode));
                }
            }
            ui.separator();
            if !app.portable.is_empty() && item(ui, "Elegir mi copia portable…") {
                let title = format!("Elige {}", app.exe);
                if let Some(path) = rfd::FileDialog::new().set_title(title).add_filter("Programa", &["exe"]).pick_file() {
                    self.engine.send(Order::Locate(id(), Some(path)));
                }
            }
            let portable = view.found.copy.as_ref().is_some_and(|c| c.form == Form::Portable);
            if (portable || view.found.hands_off) && item(ui, "Dejar de gestionar esa copia portable") {
                self.engine.send(Order::Locate(id(), None));
            }
            if view.updates_itself == Some(false) && item(ui, "Volver a activar su actualización automática") {
                self.engine.send(Order::OwnUpdater { id: id(), on: true });
            }
            if item(ui, "Quitar de la lista (no la desinstala)") {
                self.engine.send(Order::Remove(id()));
            }
        });
    }

    fn history(&self, ui: &mut Ui) {
        Self::header(ui, "Actividad", "Lo que Solera ha hecho en tu equipo", |_| {});
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.snap.history.is_empty() {
                label(
                    ui,
                    "Todavía nada. Aquí verás cada instalación, cada actualización y cada fallo.",
                    theme::regular(13.0),
                    TEXT_3,
                );
                return;
            }
            card(ui, |ui| {
                for event in &self.snap.history {
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(vec2(12.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, color(event.mark));
                        ui.label(RichText::new(&event.app).font(theme::medium(13.0)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(ago(self.snap.now - event.at)).font(theme::regular(12.0)).color(TEXT_3));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                label(ui, &event.text, theme::regular(13.0), TEXT_2);
                            });
                        });
                    });
                }
            });
        });
    }

    fn settings(&mut self, ui: &mut Ui) {
        Self::header(ui, "Ajustes", "Se aplican a todas las apps. En el menú de cada una puedes cambiar los suyos", |_| {});
        let mut new = self.snap.settings;
        let row = |ui: &mut Ui, title: &str, text: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.spacing_mut().item_spacing.y = 20.0;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 250.0).max(200.0));
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new(title).font(theme::medium(13.5)));
                    label(ui, text, theme::regular(12.5), TEXT_3);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui));
            });
        };
        let days = |ui: &mut Ui, value: &mut u32, range: std::ops::RangeInclusive<u32>, name: &str| {
            let (low, high) = (*range.start(), *range.end());
            if icon_button(ui, icon::PLUS, &format!("Más días para {name}"), *value < high).clicked() {
                *value += 1;
            }
            let text = if *value == 1 { "1 día".into() } else { format!("{value} días") };
            let (rect, _) = ui.allocate_exact_size(vec2(62.0, 32.0), Sense::hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, theme::medium(13.5), TEXT);
            if icon_button(ui, icon::MINIMIZE, &format!("Menos días para {name}"), *value > low).clicked() {
                *value -= 1;
            }
        };
        let mut startup = self.startup;
        let me = self.snap.views.iter().find(|v| v.app.is_self()).cloned();
        let mut restart = false;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            card(ui, |ui| {
                let text = "Antes de eso, la versión solo aparece en la lista.";
                row(ui, "Avisarme a los", text, &mut |ui| days(ui, &mut new.days.notify, 0..=30, "avisar"));
                let text = "Se instala la versión más nueva que ya tenga estos días, aunque haya otra más reciente.";
                row(ui, "Instalar a los", text, &mut |ui| days(ui, &mut new.days.install, 0..=60, "instalar"));
                let text = "Si lo desactivas, Solera informa y avisa, pero no instala nada hasta que lo pidas.";
                row(ui, "Actualizar sin preguntar", text, &mut |ui| {
                    switch(ui, &mut new.automatic, "Actualizar sin preguntar", ACCENT);
                });
            });
            card(ui, |ui| {
                row(ui, "Iniciar con Windows", "Empieza en la bandeja del sistema, sin abrir la ventana.", &mut |ui| {
                    switch(ui, &mut startup, "Iniciar con Windows", ACCENT);
                });
                row(
                    ui,
                    "Al cerrar, seguir en la bandeja del sistema",
                    "Queda entre los iconos al lado de la hora y sigue avisando.",
                    &mut |ui| {
                        switch(ui, &mut new.to_tray, "Seguir en la bandeja del sistema", ACCENT);
                    },
                );
            });
            if let Some(me) = &me {
                card(ui, |ui| {
                    let days = new.days;
                    let text = format!(
                        "Con la misma espera que tus apps: avisa a los {} días y se instala a los {}.",
                        days.notify, days.install
                    );
                    row(ui, "Actualizar Solera automáticamente", &text, &mut |ui| {
                        let mut on = me.mode != Mode::Notify;
                        if switch(ui, &mut on, "Actualizar Solera automáticamente", ACCENT).changed() {
                            let mode = if on { Mode::General } else { Mode::Notify };
                            self.engine.send(Order::Mode(me.app.id.clone(), mode));
                        }
                    });
                    let version = env!("CARGO_PKG_VERSION");
                    let text = match &self.snap.renewed {
                        Some(r) => format!("La {} está lista. Se aplica al cerrar la ventana o al reiniciar.", r.version),
                        None => status(me, new.automatic, days, self.snap.now).0,
                    };
                    let next = me.plan.ready.as_ref().or_else(|| me.plan.waiting.iter().min_by_key(|p| p.since));
                    row(ui, &format!("Tienes la {version}"), &text, &mut |ui| {
                        if self.snap.renewed.is_some() {
                            restart |= primary_button(ui, icon::REFRESH, "Reiniciar", true).clicked();
                            return;
                        }
                        let idle = me.phase == Phase::Idle;
                        if let Some(ready) = me.plan.ready.as_ref().filter(|_| idle)
                            && primary_button(ui, icon::DOWNLOAD, "Actualizar", true).clicked()
                        {
                            self.engine.send(Order::Install { id: me.app.id.clone(), version: ready.version.clone() });
                        }
                        if let Some(next) = next
                            && text_button(ui, icon::SEARCH, "Novedades").clicked()
                        {
                            ui.ctx().open_url(OpenUrl::new_tab(&next.page));
                        }
                    });
                });
            }
            card(ui, |ui| {
                let text = "Exporta tus apps a un archivo para otra PC o para compartirlas. Las personales no se incluyen.";
                row(ui, "Mi lista", text, &mut |ui| {
                    if text_button(ui, icon::DOWNLOAD, "Importar").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Lista de Solera", &["json"]).pick_file()
                    {
                        self.engine.send(Order::Import(path));
                    }
                    if text_button(ui, icon::SHARE, "Exportar").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_file_name("mi-lista.json")
                            .add_filter("Lista de Solera", &["json"])
                            .save_file()
                    {
                        self.engine.send(Order::Export(path));
                    }
                });
            });
            let text = concat!(
                "Solera ",
                env!("CARGO_PKG_VERSION"),
                ". Todo se descarga de GitHub y solo se instala si su SHA-256 coincide con el publicado."
            );
            label(ui, text, theme::regular(12.0), TEXT_3);
        });
        if restart {
            self.reopen(&ui.ctx().clone(), true);
        }
        if startup != self.startup {
            self.set_startup(&ui.ctx().clone(), startup);
        }
        if new != self.snap.settings {
            // Avisar después de instalar no tendría sentido: el plazo que se acaba de tocar arrastra al otro.
            if new.days.notify > new.days.install {
                if new.days.notify == self.snap.settings.days.notify {
                    new.days.notify = new.days.install;
                } else {
                    new.days.install = new.days.notify;
                }
            }
            self.snap.settings = new;
            self.engine.send(Order::Settings(new));
        }
    }

    fn add_dialog(&mut self, ctx: &Context) {
        let Some(adding) = &mut self.adding else { return };
        let mut done = false;
        let frame = Frame::new()
            .fill(Color32::from_rgb(34, 34, 37))
            .stroke(Stroke::new(1.0, white(0.08)))
            .corner_radius(16)
            .inner_margin(22);
        let modal = Modal::new(egui::Id::unique("añadir")).frame(frame).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("Añadir una app de GitHub").font(theme::semibold(17.0)));
            label(
                ui,
                "Pega el enlace del proyecto original, no el de un fork: los forks no suelen publicar versiones.",
                theme::regular(12.5),
                TEXT_2,
            );
            let mut search = false;
            ui.horizontal(|ui| {
                let field =
                    Frame::new().fill(Color32::from_black_alpha(90)).corner_radius(8).inner_margin(Margin::symmetric(10, 7));
                field.show(ui, |ui| {
                    let edit =
                        TextEdit::singleline(&mut adding.text).hint_text("github.com/dueño/repositorio").frame(Frame::NONE);
                    let edit = ui.add(edit.desired_width(300.0).font(theme::regular(13.0)));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        search = true;
                    }
                    if self.snap.probe.is_none() && adding.text.is_empty() {
                        edit.request_focus();
                    }
                });
                search |= text_button_if(ui, icon::SEARCH, "Buscar", !adding.text.trim().is_empty()).clicked();
            });
            if search {
                (adding.file, adding.installer) = (0, None);
                self.engine.send(Order::Probe(adding.text.clone()));
            }
            let found = match &self.snap.probe {
                None => None,
                Some(p) if p.busy => {
                    label(ui, "Consultando GitHub…", theme::regular(13.0), TEXT_2);
                    None
                }
                Some(p) => match &p.error {
                    Some(e) => {
                        label(ui, e, theme::regular(13.0), WARN);
                        None
                    }
                    None => Some(p),
                },
            };
            if let Some(p) = found {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("{} {}", p.repo, p.version)).font(theme::medium(13.5)));
                label(ui, "¿Qué archivo quieres usar?", theme::regular(12.5), TEXT_2);
                for (i, name) in p.files.iter().enumerate().take(6) {
                    if ui.radio(adding.file == i, RichText::new(name).font(theme::regular(13.0))).clicked() {
                        (adding.file, adding.installer) = (i, None);
                    }
                }
                let file = &p.files[adding.file.min(p.files.len() - 1)];
                let installer = adding.installer.get_or_insert_with(|| catalog::is_installer(file));
                let mut kind = usize::from(!*installer);
                if segmented(ui, "Tipo de archivo", &["Instalador", "Portable"], &mut kind) {
                    *installer = kind == 0;
                }
                if !App::is_known(p.repo_id) {
                    label(
                        ui,
                        "Solera no conoce este proyecto. Añádelo solo si confías en su autor.",
                        theme::regular(12.5),
                        TEXT_3,
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, icon::PLUS, "Añadir", true).clicked() {
                        self.engine.send(Order::Add { file: file.clone(), installer: *installer });
                        done = true;
                    }
                });
            }
        });
        if done || modal.should_close() {
            self.adding = None;
        }
    }

    fn overlay(&mut self, ui: &Ui, area: Rect) {
        let now = ui.input(|i| i.time);
        self.toasts.retain(|t| now - t.2 < SAY_FOR);
        let mut bottom = area.bottom() - 18.0;
        let paint = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("avisos")));
        for (text, mark, _) in self.toasts.iter().rev().take(3) {
            let galley = paint.layout(text.clone(), theme::medium(12.5), TEXT, 460.0);
            let size = galley.size() + vec2(44.0, 20.0);
            let rect = Rect::from_min_size(pos2(area.center().x - size.x / 2.0, bottom - size.y), size);
            paint.rect(rect, 12.0, Color32::from_rgb(44, 44, 49), Stroke::new(1.0, white(0.09)), egui::StrokeKind::Inside);
            paint.circle_filled(pos2(rect.left() + 17.0, rect.center().y), 4.0, color(*mark));
            paint.galley(rect.min + vec2(30.0, 10.0), galley, TEXT);
            bottom = rect.top() - 8.0;
        }
        if !self.toasts.is_empty() {
            ui.ctx().request_repaint_after_secs(0.5);
        }
    }
}

impl eframe::App for Solera {
    /// Lo que debe seguir funcionando con la ventana escondida.
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.cloaked && !self.hidden {
            window::cloak(frame, false);
            self.cloaked = false;
        }
        self.snap = self.engine.snapshot();
        for (text, mark) in std::mem::take(&mut self.snap.says) {
            self.toast(ctx, text, mark);
        }
        let notes = std::mem::take(&mut self.snap.notes);
        if !notes.is_empty() {
            // Windows solo enseña un globo a la vez, así que van juntos.
            let (title, text) = match notes.as_slice() {
                [(title, text)] => (title.clone(), text.clone()),
                all => {
                    ("Novedades en tus apps".into(), all.iter().map(|(t, x)| format!("{t}. {x}")).collect::<Vec<_>>().join("\n"))
                }
            };
            self.tray.notify(&title, if text.is_empty() { "Todo listo" } else { &text });
        }
        self.attend_tray(ctx);
        self.reopen(ctx, false);
        let pending = self.snap.views.iter().filter(|v| v.found.copy.is_some() && v.plan.ready.is_some()).count();
        self.tray.update(&if pending == 0 { "Solera".into() } else { format!("Solera\n{pending} por actualizar") });
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0.0, theme::BACK);
        window::titlebar(ui);
        self.sidebar(ui, Rect::from_min_size(screen.min, vec2(SIDEBAR, screen.height())));
        let main = Rect::from_min_max(screen.min + vec2(SIDEBAR + MARGIN, TITLEBAR + 6.0), screen.max - vec2(MARGIN, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(main).layout(Layout::top_down(Align::Min)), |ui| match self.page {
            Page::Apps => self.apps(ui),
            Page::History => self.history(ui),
            Page::Settings => self.settings(ui),
        });
        self.add_dialog(&ui.ctx().clone());
        self.overlay(ui, main);
        window::resize_edges(ui);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.engine.stop();
    }
}
