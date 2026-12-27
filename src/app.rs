use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, Frame, Layout, Margin, Modal, OpenUrl, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, UiBuilder, ViewportCommand, pos2, vec2,
};

use crate::catalog::{self, App};
use crate::engine::{Engine, Order, Phase, Snapshot, View, ago, ahead};
use crate::i18n::{self, Language};
use crate::install;
use crate::release::{DAY, Form};
use crate::rules::{Days, Mode};
use crate::startup;
use crate::state::{Mark, Notices, Settings, State, ZOOMS};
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
    /// Los ajustes viven aquí. El motor solo los recibe, así no rebotan mientras está ocupado.
    settings: Settings,
    dir: PathBuf,
    /// Se pulsó «Restablecer» y falta confirmarlo.
    resetting: Option<Instant>,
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

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).font(theme::medium(12.5)).color(TEXT_2));
}

/// Un ajuste: título y explicación a la izquierda, el control a la derecha.
fn row(ui: &mut Ui, title: &str, text: &str, add: &mut dyn FnMut(&mut Ui)) {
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
}

/// Botón con la opción elegida que abre la lista de las demás.
fn choose<T: Copy + PartialEq>(ui: &mut Ui, name: &str, options: &[T], chosen: &mut T, text: impl Fn(T) -> String) {
    let button = text_button(ui, icon::DOWN, &text(*chosen)).on_hover_text(name);
    egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END).show(|ui| {
        ui.set_min_width(190.0);
        for option in options {
            if ticked(ui, *option == *chosen, &text(*option)) {
                *chosen = *option;
            }
        }
    });
}

/// Línea de menú con marca en la opción activa.
fn ticked(ui: &mut Ui, on: bool, text: &str) -> bool {
    let mut line = egui::text::LayoutJob::default();
    let format = |font, color| egui::TextFormat { font_id: font, color, valign: Align::Center, ..Default::default() };
    line.append(icon::CHECK, 0.0, format(theme::icons(13.0), if on { TEXT } else { Color32::TRANSPARENT }));
    line.append(text, 8.0, format(theme::regular(13.0), TEXT));
    ui.add(egui::Button::new(line)).clicked()
}

fn zoom(ctx: &Context, percent: u32) {
    let percent = if ZOOMS.contains(&percent) { percent } else { 100 };
    ctx.set_zoom_factor(percent as f32 / 100.0);
    // El mínimo crece con el tamaño, o los textos acabarían encima de los botones.
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(760.0, 480.0)));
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
        (0, t!("Sale"), Align2::LEFT_TOP),
        (days.notify, t!("Aviso"), Align2::CENTER_TOP),
        (days.install, t!("Se instala"), Align2::RIGHT_TOP),
    ];
    for (day, name, align) in marks {
        if align == Align2::CENTER_TOP && (day == 0 || day >= days.install) {
            continue;
        }
        let x = at(f64::from(day));
        paint.rect_filled(Rect::from_center_size(pos2(x, line.center().y), vec2(2.0, 9.0)), 1.0, white(0.30));
        let text = if day == 0 { name.into() } else { tf!("{0} · {1} d", name, day) };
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
fn status(view: &View, general: Days, now: i64) -> (String, Color32) {
    let days = view.mode.days(general);
    match view.phase {
        Phase::Queued => return (t!("En cola").into(), TEXT_2),
        Phase::Checking => return (t!("Consultando GitHub…").into(), TEXT_2),
        Phase::Downloading(part) => return (tf!("Descargando y verificando… {0} %", (part * 100.0).round()), TEXT),
        Phase::Installing => return (t!("Instalando…").into(), TEXT),
        Phase::Idle => {}
    }
    if view.found.hands_off {
        return (view.found.note.clone().unwrap_or_default(), WARN);
    }
    if let Some(text) = &view.failure {
        return (text.clone(), DANGER);
    }
    let machine = view.found.copy.as_ref().is_some_and(|c| c.machine);
    if let Some(ready) = &view.plan.ready {
        let age = ago(now - ready.since);
        return match (&view.found.copy, view.running) {
            (None, _) => (tf!("La {0} salió {1}. Lista para instalar", ready.version, age), TEXT_2),
            (_, true) if view.alone => (
                tf!(
                    "La {0} está lista. Se instala cuando cierres la app del todo, también en la bandeja del sistema",
                    ready.version
                ),
                WARN,
            ),
            _ if machine => {
                (tf!("La {0} está lista. Pide permiso de administrador: haz clic en Actualizar", ready.version), WARN)
            }
            _ if view.alone => (tf!("La {0} está lista y se instala en un momento", ready.version), OK),
            _ => (tf!("La {0} salió {1}. Lista para actualizar", ready.version, age), OK),
        };
    }
    // La primera en cumplir los días es la que antes salió.
    if let Some(next) = view.plan.waiting.iter().min_by_key(|p| p.since) {
        let left = ahead(i64::from(days.install) * DAY - (now - next.since));
        let what = if view.alone { t!("se instala") } else { t!("lista") };
        let ink = if view.plan.notice.is_some() { WARN } else { TEXT_2 };
        return (tf!("La {0} salió {1}; {2} {3}", next.version, ago(now - next.since), what, left), ink);
    }
    match &view.found.copy {
        _ if view.checked == 0 => (t!("Sin consultar todavía").into(), TEXT_3),
        Some(_) => (t!("Al día").into(), OK),
        None => (t!("No hay ninguna versión lista para instalar").into(), TEXT_3),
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
        zoom(&cc.egui_ctx, state.settings.zoom);
        let settings = state.settings.clone();
        let engine = Engine::spawn(dir.clone(), state, wake());
        Self {
            snap: engine.snapshot(),
            settings,
            dir,
            resetting: None,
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
        if closing && self.settings.to_tray && self.tray.is_shown() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !std::mem::replace(&mut self.tray_noted, true) && self.settings.notices != Notices::None {
                self.tray.notify(
                    t!("Solera sigue abierta"),
                    t!("Está en la bandeja del sistema. Para cerrarla del todo, clic derecho y «Salir»"),
                );
            }
            self.hidden = true;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn set_startup(&mut self, ctx: &Context, on: bool) {
        if let Err(e) = startup::set(on) {
            self.toast(ctx, tf!("No pude cambiar el inicio con Windows: {0}", e), Mark::Bad);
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
            (Page::Apps, icon::APPS, t!("Apps")),
            (Page::History, icon::HISTORY, t!("Actividad")),
            (Page::Settings, icon::SETTINGS, t!("Ajustes")),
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
                self.resetting = None;
            }
            top += 38.0;
        }
        let tall = if self.snap.offline.is_some() { 84.0 } else { 52.0 };
        let foot = Rect::from_min_max(pos2(area.left() + 18.0, area.bottom() - tall), area.max - vec2(12.0, 14.0));
        ui.scope_builder(UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)), |ui| {
            let busy = self.snap.views.iter().any(|v| v.phase == Phase::Checking);
            if icon_button(ui, icon::REFRESH, t!("Buscar versiones ahora"), !busy).clicked() {
                self.engine.send(Order::Check);
            }
            let last = self.snap.views.iter().map(|v| v.checked).min().unwrap_or(0);
            let (text, ink) = match &self.snap.offline {
                _ if busy => (t!("Consultando…").into(), TEXT_3),
                Some(e) => (e.clone(), WARN),
                None if last == 0 => (t!("Sin consultar").into(), TEXT_3),
                None => (tf!("Consultado {0}", ago(self.snap.now - last)), TEXT_3),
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
            (0, 0) if missing > 0 => plural(missing, t!("app lista para instalar"), t!("apps listas para instalar")),
            (0, 0) => t!("Nada pendiente").to_owned(),
            (0, r) => plural(r, t!("app con una versión en espera"), t!("apps con versiones en espera")),
            (n, _) => plural(n, t!("app lista para actualizar"), t!("apps listas para actualizar")),
        };
        Self::header(ui, t!("Apps"), &subtitle, |ui| {
            if missing > 0 && primary_button(ui, icon::DOWNLOAD, &tf!("Instalar todo ({0})", missing), true).clicked() {
                self.engine.send(Order::InstallAll);
            }
            if text_button(ui, icon::PLUS, t!("Añadir de GitHub")).clicked() {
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
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if text_button(ui, icon::CHECK, t!("Iniciar con Windows")).clicked() {
                                self.set_startup(&ui.ctx().clone(), true);
                            }
                            // El texto ocupa lo que deja el botón.
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let text = t!("Para avisarte y actualizar, Solera tiene que estar abierta.");
                                label(ui, text, theme::regular(13.0), TEXT_2);
                            });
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
                        t!("¿Usas otra app de GitHub? Pega su enlace y Solera también la actualiza."),
                        theme::regular(13.0),
                        TEXT_2,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if text_button(ui, icon::PLUS, t!("Pegar enlace")).clicked() {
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

    fn personal(&mut self, ui: &mut Ui, views: &[&View]) {
        let open = self.settings.personal;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
        let ink = if response.hovered() { TEXT_2 } else { TEXT_3 };
        let glyph = if open { icon::DOWN } else { icon::RIGHT };
        ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::CENTER_CENTER, glyph, theme::icons(13.0), ink);
        let text = ui.painter().text(
            rect.left_center() + vec2(24.0, 0.0),
            Align2::LEFT_CENTER,
            t!("Personales"),
            theme::medium(12.5),
            ink,
        );
        let news = |v: &&&View| v.found.copy.is_some() && (v.plan.ready.is_some() || v.plan.notice.is_some());
        if !open && views.iter().any(|v| news(&v)) {
            ui.painter().circle_filled(pos2(text.right() + 10.0, rect.center().y), 3.0, WARN);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, t!("Personales")));
        if response.clicked() {
            self.change(&ui.ctx().clone(), Settings { personal: !open, ..self.settings.clone() });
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
        let general = self.settings.days;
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
                        // Sitio para los botones, que en otros idiomas son más largos.
                        ui.set_max_width((ui.available_width() - 250.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&app.name).font(theme::semibold(15.0)));
                            if let Some(copy) = &view.found.copy {
                                let form = if copy.form == Form::Portable { t!("Portable") } else { t!("Instalada") };
                                chip(ui, &format!("{form} {}", copy.version), TEXT_2);
                            }
                        });
                        let about = RichText::new(i18n::text(&app.about)).font(theme::regular(12.5)).color(TEXT_3);
                        ui.add(egui::Label::new(about).truncate());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.menu(ui, view);
                        let idle = view.phase == Phase::Idle && !view.found.hands_off;
                        if let Some(ready) = view.plan.ready.as_ref().filter(|_| idle) {
                            let name = if view.found.copy.is_some() { t!("Actualizar") } else { t!("Instalar") };
                            if primary_button(ui, icon::DOWNLOAD, name, !view.running).clicked() {
                                self.engine.send(Order::Install { id: id(), version: ready.version.clone() });
                            }
                        }
                        if view.found.copy.is_some()
                            && text_button_if(ui, icon::PLAY, t!("Abrir"), view.phase != Phase::Installing).clicked()
                        {
                            self.engine.send(Order::Open(id()));
                        }
                    });
                });
                ui.add_space(4.0);
                let (text, ink) = status(view, general, now);
                let next = view.plan.ready.as_ref().or_else(|| view.plan.waiting.iter().min_by_key(|p| p.since));
                match next.filter(|_| view.phase == Phase::Idle && !view.found.hands_off) {
                    Some(next) => {
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let link = RichText::new(t!("Novedades")).font(theme::medium(12.5)).color(TEXT);
                                let link = ui.add(egui::Link::new(link));
                                if link.on_hover_text(tf!("Lee en GitHub qué cambia en la {0}", next.version)).clicked() {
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
                        let text = t!("Se actualiza por su cuenta, sin esperar los días.");
                        ui.label(RichText::new(text).font(theme::regular(12.5)).color(TEXT_2));
                        if text_button(ui, icon::LOCK, t!("Desactivar")).clicked() {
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
        let button = icon_button(ui, icon::MORE, &tf!("Más opciones de {0}", app.name), true);
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END).show(|ui| {
            ui.set_min_width(250.0);
            let item =
                |ui: &mut Ui, text: &str| ui.add(egui::Button::new(RichText::new(text).font(theme::regular(13.0)))).clicked();
            for next in view.plan.waiting.iter().take(3).filter(|_| view.phase == Phase::Idle) {
                if item(ui, &tf!("Instalar la {0} sin esperar", next.version)) {
                    self.engine.send(Order::Install { id: id(), version: next.version.clone() });
                }
            }
            if let Some(next) = view.plan.waiting.first().or(view.plan.ready.as_ref())
                && item(ui, &tf!("Omitir la {0}", next.version))
            {
                self.engine.send(Order::Skip { id: id(), version: next.version.clone() });
            }
            if !view.skipped.is_empty() && item(ui, &tf!("Dejar de omitir {0}", view.skipped.join(", "))) {
                self.engine.send(Order::Unskip(id()));
            }
            if item(ui, t!("Abrir su página en GitHub")) {
                ui.ctx().open_url(OpenUrl::new_tab(format!("https://github.com/{}/releases", app.repo)));
            }
            ui.separator();
            let modes = [
                (Mode::General, t!("Con los días elegidos en Ajustes")),
                (Mode::Notify, t!("Avisar, pero instalar solo si yo lo pido")),
                (Mode::Now, t!("Instalar en cuanto salga")),
            ];
            for (mode, text) in modes {
                if ticked(ui, view.mode == mode, text) {
                    self.engine.send(Order::Mode(id(), mode));
                }
            }
            ui.separator();
            if !app.portable.is_empty() && item(ui, t!("Elegir mi copia portable…")) {
                let title = tf!("Elige {0}", app.exe);
                if let Some(path) = rfd::FileDialog::new().set_title(title).add_filter(t!("Programa"), &["exe"]).pick_file() {
                    self.engine.send(Order::Locate(id(), Some(path)));
                }
            }
            let portable = view.found.copy.as_ref().is_some_and(|c| c.form == Form::Portable);
            if (portable || view.found.hands_off) && item(ui, t!("Dejar de gestionar esa copia portable")) {
                self.engine.send(Order::Locate(id(), None));
            }
            if view.updates_itself == Some(false) && item(ui, t!("Volver a activar su actualización automática")) {
                self.engine.send(Order::OwnUpdater { id: id(), on: true });
            }
            if item(ui, t!("Quitar de la lista (no la desinstala)")) {
                self.engine.send(Order::Remove(id()));
            }
        });
    }

    fn history(&self, ui: &mut Ui) {
        Self::header(ui, t!("Actividad"), t!("Lo que Solera ha hecho en tu equipo"), |_| {});
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.snap.history.is_empty() {
                label(
                    ui,
                    t!("Todavía nada. Aquí verás cada instalación, cada actualización y cada fallo."),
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

    /// Guarda y aplica lo que se cambió en Ajustes.
    fn change(&mut self, ctx: &Context, mut new: Settings) {
        // Avisar después de instalar no tendría sentido: el plazo que se acaba de tocar arrastra al otro.
        if new.days.notify > new.days.install {
            if new.days.notify == self.settings.days.notify {
                new.days.notify = new.days.install;
            } else {
                new.days.install = new.days.notify;
            }
        }
        if new.language != self.settings.language {
            i18n::set(new.language);
        }
        if new.zoom != self.settings.zoom {
            zoom(ctx, new.zoom);
        }
        self.engine.set(&new);
        self.settings = new;
    }

    fn settings(&mut self, ui: &mut Ui) {
        Self::header(
            ui,
            t!("Ajustes"),
            t!("Se aplican a todas las apps. En el menú de cada una puedes cambiar los suyos"),
            |_| {},
        );
        let mut new = self.settings.clone();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            section(ui, t!("Actualizaciones"));
            Self::update_settings(ui, &mut new);
            section(ui, t!("General"));
            self.general_settings(ui, &mut new);
            section(ui, t!("Carpetas"));
            self.folder_settings(ui, &mut new);
            section(ui, t!("Mi lista"));
            self.list_settings(ui);
            section(ui, "Solera");
            self.own_settings(ui, &mut new);
            ui.add_space(20.0);
        });
        if new != self.settings {
            self.change(&ui.ctx().clone(), new);
        }
    }

    fn update_settings(ui: &mut Ui, new: &mut Settings) {
        let days = |ui: &mut Ui, value: &mut u32, most: u32, more: &str, less: &str| {
            if icon_button(ui, icon::PLUS, more, *value < most).clicked() {
                *value += 1;
            }
            let text = if *value == 1 { t!("1 día").to_owned() } else { tf!("{0} días", *value) };
            let (rect, _) = ui.allocate_exact_size(vec2(62.0, 32.0), Sense::hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, theme::medium(13.5), TEXT);
            if icon_button(ui, icon::MINIMIZE, less, *value > 0).clicked() {
                *value -= 1;
            }
        };
        card(ui, |ui| {
            let text = t!("Antes de eso, la versión solo aparece en la lista.");
            row(ui, t!("Avisarme a los"), text, &mut |ui| {
                days(ui, &mut new.days.notify, 30, t!("Más días para avisar"), t!("Menos días para avisar"));
            });
            let text = t!("Se instala la versión más nueva que ya tenga estos días, aunque haya otra más reciente.");
            row(ui, t!("Instalar a los"), text, &mut |ui| {
                days(ui, &mut new.days.install, 60, t!("Más días para instalar"), t!("Menos días para instalar"));
            });
            if new.days.install == 0 {
                let text = t!("Sin espera: cada versión se instala en cuanto sale, sin tiempo para detectar problemas.");
                label(ui, text, theme::regular(12.5), WARN);
            }
            let text = t!("Si lo desactivas, Solera informa y avisa, pero no instala nada hasta que lo pidas.");
            row(ui, t!("Actualizar sin preguntar"), text, &mut |ui| {
                switch(ui, &mut new.automatic, t!("Actualizar sin preguntar"), ACCENT);
            });
        });
    }

    fn general_settings(&mut self, ui: &mut Ui, new: &mut Settings) {
        let mut startup = self.startup;
        card(ui, |ui| {
            row(ui, t!("Idioma"), t!("Lo que ya está en Actividad se queda como se escribió."), &mut |ui| {
                choose(ui, t!("Idioma"), &Language::ALL, &mut new.language, |l| l.name().to_owned());
            });
            row(ui, t!("Tamaño de la interfaz"), t!("Se suma a la escala de Windows."), &mut |ui| {
                choose(ui, t!("Tamaño de la interfaz"), &ZOOMS, &mut new.zoom, |z| format!("{z} %"));
            });
            row(ui, t!("Avisos de Windows"), t!("Dentro de Solera se ve todo siempre."), &mut |ui| {
                let all = [Notices::All, Notices::Important, Notices::None];
                choose(ui, t!("Avisos de Windows"), &all, &mut new.notices, |n| {
                    match n {
                        Notices::All => t!("Todos"),
                        Notices::Important => t!("Versiones nuevas y fallos"),
                        Notices::None => t!("Ninguno"),
                    }
                    .to_owned()
                });
            });
            row(ui, t!("Iniciar con Windows"), t!("Empieza en la bandeja del sistema, sin abrir la ventana."), &mut |ui| {
                switch(ui, &mut startup, t!("Iniciar con Windows"), ACCENT);
            });
            let text = t!("Queda entre los iconos al lado de la hora y sigue avisando.");
            row(ui, t!("Al cerrar, seguir en la bandeja del sistema"), text, &mut |ui| {
                switch(ui, &mut new.to_tray, t!("Seguir en la bandeja del sistema"), ACCENT);
            });
        });
        if startup != self.startup {
            self.set_startup(&ui.ctx().clone(), startup);
        }
    }

    fn folder_settings(&mut self, ui: &mut Ui, new: &mut Settings) {
        let place = new.folder.clone().or_else(install::programs).unwrap_or_default();
        let mut failed = None;
        card(ui, |ui| {
            let text = tf!("{0}\nSolo para apps portables. Las que ya tienes no se mueven.", place.display());
            row(ui, t!("Dónde poner las apps nuevas"), &text, &mut |ui| {
                if text_button(ui, icon::FOLDER, t!("Cambiar")).clicked()
                    && let Some(dir) = rfd::FileDialog::new().set_directory(&place).pick_folder()
                {
                    match install::check_folder(&dir) {
                        Ok(()) => new.folder = Some(dir),
                        Err(e) => failed = Some(e),
                    }
                }
                if text_button(ui, icon::OPEN, t!("Abrir")).clicked() {
                    failed = install::open_folder(&place).err();
                }
                if new.folder.is_some() && icon_button(ui, icon::RESET, t!("Volver a la carpeta de siempre"), true).clicked() {
                    new.folder = None;
                }
            });
            let text = t!("Tu lista, los ajustes y la actividad de Solera.");
            row(ui, t!("Carpeta de datos"), text, &mut |ui| {
                if text_button(ui, icon::OPEN, t!("Abrir")).clicked() {
                    failed = install::open_folder(&self.dir).err();
                }
            });
        });
        if let Some(e) = failed {
            self.toast(&ui.ctx().clone(), e, Mark::Bad);
        }
    }

    fn list_settings(&self, ui: &mut Ui) {
        card(ui, |ui| {
            let text = t!("Exporta tus apps a un archivo para otra PC o para compartirlas. Las personales no se incluyen.");
            row(ui, t!("Llevar la lista a otra PC"), text, &mut |ui| {
                if text_button(ui, icon::DOWNLOAD, t!("Importar")).clicked()
                    && let Some(path) = rfd::FileDialog::new().add_filter(t!("Lista de Solera"), &["json"]).pick_file()
                {
                    self.engine.send(Order::Import(path));
                }
                if text_button(ui, icon::SHARE, t!("Exportar")).clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name("solera.json")
                        .add_filter(t!("Lista de Solera"), &["json"])
                        .save_file()
                {
                    self.engine.send(Order::Export(path));
                }
            });
        });
    }

    fn own_settings(&mut self, ui: &mut Ui, new: &mut Settings) {
        let Some(me) = self.snap.views.iter().find(|v| v.app.is_self()).cloned() else { return };
        let mut restart = false;
        card(ui, |ui| {
            let days = new.days;
            let text = t!("Con la misma espera que tus apps.");
            row(ui, t!("Actualizar Solera automáticamente"), text, &mut |ui| {
                let mut on = me.mode != Mode::Notify;
                if switch(ui, &mut on, t!("Actualizar Solera automáticamente"), ACCENT).changed() {
                    let mode = if on { Mode::General } else { Mode::Notify };
                    self.engine.send(Order::Mode(me.app.id.clone(), mode));
                }
            });
            let text = match &self.snap.renewed {
                Some(r) => tf!("La {0} está lista. Se aplica al cerrar la ventana o al reiniciar.", r.version),
                None => status(&me, days, self.snap.now).0,
            };
            let next = me.plan.ready.as_ref().or_else(|| me.plan.waiting.iter().min_by_key(|p| p.since));
            row(ui, &tf!("Tienes la {0}", env!("CARGO_PKG_VERSION")), &text, &mut |ui| {
                if self.snap.renewed.is_some() {
                    restart |= primary_button(ui, icon::REFRESH, t!("Reiniciar"), true).clicked();
                    return;
                }
                if let Some(ready) = me.plan.ready.as_ref().filter(|_| me.phase == Phase::Idle)
                    && primary_button(ui, icon::DOWNLOAD, t!("Actualizar"), true).clicked()
                {
                    self.engine.send(Order::Install { id: me.app.id.clone(), version: ready.version.clone() });
                }
                if let Some(next) = next
                    && text_button(ui, icon::SEARCH, t!("Novedades")).clicked()
                {
                    ui.ctx().open_url(OpenUrl::new_tab(&next.page));
                }
            });
            let text = t!("Vuelve a 3 y 5 días y a los valores iniciales. Tu lista de apps no cambia.");
            row(ui, t!("Restablecer ajustes"), text, &mut |ui| {
                let Some(since) = self.resetting else {
                    if text_button(ui, icon::RESET, t!("Restablecer")).clicked() {
                        self.resetting = Some(Instant::now());
                    }
                    return;
                };
                // Un doble clic no confirma.
                let sure = since.elapsed() > Duration::from_millis(600);
                if primary_button(ui, icon::RESET, t!("Confirmar"), true).clicked() && sure {
                    self.resetting = None;
                    *new = Settings { personal: new.personal, ..Settings::default() };
                }
            });
        });
        label(
            ui,
            t!("Todo se descarga de GitHub y solo se instala si su SHA-256 coincide con el publicado."),
            theme::regular(12.0),
            TEXT_3,
        );
        if restart {
            self.reopen(&ui.ctx().clone(), true);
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
            ui.label(RichText::new(t!("Añadir una app de GitHub")).font(theme::semibold(17.0)));
            label(
                ui,
                t!("Pega el enlace del proyecto original, no el de un fork: los forks no suelen publicar versiones."),
                theme::regular(12.5),
                TEXT_2,
            );
            let mut search = false;
            ui.horizontal(|ui| {
                let field =
                    Frame::new().fill(Color32::from_black_alpha(90)).corner_radius(8).inner_margin(Margin::symmetric(10, 7));
                field.show(ui, |ui| {
                    let edit =
                        TextEdit::singleline(&mut adding.text).hint_text(t!("github.com/dueño/repositorio")).frame(Frame::NONE);
                    let edit = ui.add(edit.desired_width(300.0).font(theme::regular(13.0)));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        search = true;
                    }
                    if self.snap.probe.is_none() && adding.text.is_empty() {
                        edit.request_focus();
                    }
                });
                search |= text_button_if(ui, icon::SEARCH, t!("Buscar"), !adding.text.trim().is_empty()).clicked();
            });
            if search {
                (adding.file, adding.installer) = (0, None);
                self.engine.send(Order::Probe(adding.text.clone()));
            }
            let found = match &self.snap.probe {
                None => None,
                Some(p) if p.busy => {
                    label(ui, t!("Consultando GitHub…"), theme::regular(13.0), TEXT_2);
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
                label(ui, t!("¿Qué archivo quieres usar?"), theme::regular(12.5), TEXT_2);
                for (i, name) in p.files.iter().enumerate().take(6) {
                    if ui.radio(adding.file == i, RichText::new(name).font(theme::regular(13.0))).clicked() {
                        (adding.file, adding.installer) = (i, None);
                    }
                }
                let file = &p.files[adding.file.min(p.files.len() - 1)];
                let installer = adding.installer.get_or_insert_with(|| catalog::is_installer(file));
                let mut kind = usize::from(!*installer);
                if segmented(ui, t!("Tipo de archivo"), &[t!("Instalador"), t!("Portable")], &mut kind) {
                    *installer = kind == 0;
                }
                if !App::is_known(p.repo_id) {
                    label(
                        ui,
                        t!("Solera no conoce este proyecto. Añádelo solo si confías en su autor."),
                        theme::regular(12.5),
                        TEXT_3,
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, icon::PLUS, t!("Añadir"), true).clicked() {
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
        let mut notes = std::mem::take(&mut self.snap.notes);
        notes.retain(|n| match self.settings.notices {
            Notices::All => true,
            Notices::Important => n.important,
            Notices::None => false,
        });
        if !notes.is_empty() {
            // Windows solo enseña un globo a la vez, así que van juntos.
            let (title, text) = match notes.as_slice() {
                [one] => (one.title.clone(), one.text.clone()),
                all => (
                    t!("Novedades en tus apps").into(),
                    all.iter().map(|n| format!("{}. {}", n.title, n.text)).collect::<Vec<_>>().join("\n"),
                ),
            };
            self.tray.notify(&title, if text.is_empty() { t!("Todo listo") } else { &text });
        }
        self.attend_tray(ctx);
        self.reopen(ctx, false);
        let pending = self.snap.views.iter().filter(|v| v.found.copy.is_some() && v.plan.ready.is_some()).count();
        self.tray.update(&if pending == 0 { "Solera".into() } else { tf!("Solera\n{0} por actualizar", pending) });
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
