#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use m815_rs::diff;
use m815_rs::dpi;
use m815_rs::flash::*;
use m815_rs::keyfn::{self, DpiKey, KeyAction, MacroRepeat, MEDIA_KEYS, PHYSICAL_KEYS};
use m815_rs::keys::KEYS;
use m815_rs::macros::{self, Action, CodeType, KeyState, Macro, Shortcut};
use m815_rs::protocol::Battery;
use m815_rs::usage;
use m815_rs::worker::{self, Conn, Event, Handle, Job, FIRST_READ_END};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(0x12, 0x14, 0x18);
const PANEL: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x23);
const CARD: Color32 = Color32::from_rgb(0x23, 0x27, 0x2F);
const CARD_HI: Color32 = Color32::from_rgb(0x2C, 0x31, 0x3B);
const ACCENT: Color32 = Color32::from_rgb(0xE5, 0x38, 0x3B);
const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEA, 0xED);
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x93, 0xA1);
const GOOD: Color32 = Color32::from_rgb(0x3D, 0xDC, 0x84);
const WARN: Color32 = Color32::from_rgb(0xF5, 0xB5, 0x42);

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Start,
    Home,
    Dpi,
    Buttons,
    Macros,
    Lighting,
    Sensor,
    PollTest,
    Battery,
    Backup,
    X11,
    X11Dpi,
}

/// Nome do app (troque aqui para renomear a janela, o topo e os textos).
const APP_NAME: &str = "MouseHub";

const PAGES: &[(Page, &str, &str)] = &[
    (Page::Start, "🏠", "Início"),
    (Page::Home, "📋", "Visão geral"),
    (Page::Dpi, "🎯", "DPI"),
    (Page::Buttons, "🖱", "Botões"),
    (Page::Macros, "⏺", "Macros"),
    (Page::Lighting, "💡", "Iluminação"),
    (Page::Sensor, "⚙", "Desempenho"),
    (Page::Backup, "💾", "Backup"),
    (Page::X11, "📋", "Visão geral"),
    (Page::X11Dpi, "🎯", "DPI"),
    (Page::PollTest, "⏱", "Teste de polling"),
    (Page::Battery, "🔋", "Bateria"),
];

/// Menu lateral agrupado: cabecalho vazio = item solto; "REDRAGON M815" e "ATTACK SHARK X11" mostram se o mouse esta presente.
const GROUPS: &[(&str, &[Page])] = &[
    ("", &[Page::Start]),
    ("REDRAGON M815", &[Page::Home, Page::Dpi, Page::Buttons, Page::Macros, Page::Lighting, Page::Sensor, Page::Backup]),
    ("ATTACK SHARK X11", &[Page::X11, Page::X11Dpi]),
    ("FERRAMENTAS", &[Page::Battery, Page::PollTest]),
];

struct HubMouse {
    name: &'static str,
    conns: Vec<&'static str>,
    target: Page,
    battery: Option<u8>,
}

/// Mouse que esta sendo configurado (aparece no seletor do topo).
#[derive(PartialEq, Clone, Copy)]
enum Mouse {
    M815,
    X11,
}

fn page_mouse(p: Page) -> Option<Mouse> {
    match p {
        Page::Home | Page::Dpi | Page::Buttons | Page::Macros | Page::Lighting | Page::Sensor | Page::Backup => Some(Mouse::M815),
        Page::X11 | Page::X11Dpi => Some(Mouse::X11),
        _ => None,
    }
}

enum Link {
    Searching,
    Connected { conn: Conn, version: String, profile: u8 },
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

enum Confirm {
    Reset,
    Restore(Vec<u8>, String),
    DeleteMacro(usize),
}

enum Dialog {
    SaveBackup(Receiver<Option<std::path::PathBuf>>),
    OpenBackup(Receiver<Option<std::path::PathBuf>>),
    ExportBattery(Receiver<Option<std::path::PathBuf>>),
}

struct MacroDraft {
    slot: usize,
    name: String,
    actions: Vec<Action>,
}

struct Recorder {
    on: bool,
    last: f64,
    mods: egui::Modifiers,
}

struct App {
    h: Handle,
    link: Link,
    battery: Option<Battery>,
    online: bool,
    waiting: Option<u16>,
    ble: Option<(String, u8)>,
    loaded: Flash,
    edit: Flash,
    end: usize,
    have_data: bool,
    progress: Option<(&'static str, f32)>,
    busy: bool,
    applying: Vec<String>,
    toast: Option<Toast>,
    page: Page,
    confirm: Option<Confirm>,
    dialog: Option<Dialog>,
    // estado das paginas
    sel_key: usize,
    combo_draft: Vec<(CodeType, u16)>,
    capturing_combo: bool,
    macro_draft: Option<MacroDraft>,
    sel_macro: usize,
    rec: Recorder,
    adv_rates: bool,
    demo: bool,
    centered: bool,
    batt_samples: Vec<usage::BatterySample>,
    usage_events: Vec<(u64, String, String)>,
    batt_loaded: Option<Instant>,
    batt_window: u8,
    poll_run: Option<PollRun>,
    poll_result: Option<Vec<PollResult>>,
    poll_sel: Option<isize>,
    devs: Vec<m815_rs::x11::Row>,
    active: Mouse,
    devs_at: Option<Instant>,
    x11_rx: Option<Receiver<Result<String, String>>>,
    x11_state: Option<m815_rs::x11::State>,
    x11_edit: Option<X11Edit>,
    x11_rd: Receiver<Result<m815_rs::x11::State, String>>,
    x11_want: std::sync::Arc<std::sync::atomic::AtomicBool>,
    x11_force: std::sync::Arc<std::sync::atomic::AtomicBool>,
    x11_err: Option<String>,
    x11_ext: bool,
    x11_read_at: Option<Instant>,
    x11_batt: Option<(m815_rs::x11::Battery, Instant)>,
    x11_batt_rx: Receiver<m815_rs::x11::Battery>,
}

/// O que a tela do X11 esta editando (comparado com o estado lido do mouse para saber se ha mudancas pendentes).
#[derive(Clone, PartialEq)]
struct X11Edit {
    polling: u16,
    cfg: m815_rs::x11::Config,
    current: u8,
}

impl X11Edit {
    fn from_state(st: &m815_rs::x11::State) -> Self {
        X11Edit { polling: st.polling_hz.unwrap_or(1000), cfg: st.config.clone(), current: st.current_stage }
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    // --demo: mouse simulado; --flash ARQUIVO: simulado com uma flash real salva (backup)
    let demo: Option<Flash> = if let Some(i) = args.iter().position(|a| a == "--flash") {
        let data = std::fs::read(&args[i + 1]).expect("nao consegui ler o arquivo de flash");
        let mut f = Flash::blank();
        let n = data.len().min(FLASH_SIZE);
        f.0[..n].copy_from_slice(&data[..n]);
        Some(f)
    } else if args.iter().any(|a| a == "--demo") {
        Some(worker::demo_flash())
    } else {
        None
    };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([980.0, 640.0])
            .with_min_inner_size([820.0, 520.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(APP_NAME, opts, Box::new(move |cc| Ok(Box::new(App::new(cc, demo.clone())))))
}

fn set_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.extreme_bg_color = BG;
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT.gamma_multiply(0.55);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(0x2E, 0x33, 0x3D));
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = egui::Rounding::same(8.0);
    }
    v.widgets.inactive.weak_bg_fill = CARD_HI;
    v.widgets.inactive.bg_fill = CARD_HI;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x3A, 0x40, 0x4C);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x3A, 0x40, 0x4C);
    v.widgets.active.weak_bg_fill = ACCENT;
    v.widgets.active.bg_fill = ACCENT;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 10.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.slider_width = 340.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(24.0));
    });
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD)
        .rounding(egui::Rounding::same(12.0))
        .inner_margin(egui::Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // contorno sutil nos controles dentro do cartao (caixas de marcar e botoes ficam visiveis)
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(0x4A, 0x50, 0x5C));
            add(ui)
        })
        .inner
}

/// Cartao inteiro clicavel (destaque ao passar o mouse); devolve `true` no clique.
fn click_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let out = egui::Frame::none().fill(CARD).rounding(egui::Rounding::same(12.0)).inner_margin(egui::Margin::same(16.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    let rect = out.response.rect;
    let resp = ui.interact(rect, out.response.id.with("click"), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_stroke(rect, 12.0, egui::Stroke::new(1.5, ACCENT));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Duas colunas: a esquerda com largura fixa e a direita ocupando o restante.
fn split_cols(ui: &mut egui::Ui, left_w: f32, mut left: impl FnMut(&mut egui::Ui), mut right: impl FnMut(&mut egui::Ui)) {
    let gap = 16.0;
    let right_w = (ui.available_width() - left_w - gap).max(260.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
            ui.set_width(left_w);
            left(ui)
        });
        ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
            ui.set_width(right_w);
            right(ui)
        });
    });
}

fn muted(t: &str) -> RichText {
    RichText::new(t).color(MUTED).size(13.0)
}

fn title(t: &str) -> RichText {
    RichText::new(t).strong().size(17.0)
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let (dot, text) = if let Some(t) = text.strip_prefix('●') {
        (Some(true), t.trim_start())
    } else if let Some(t) = text.strip_prefix('○') {
        (Some(false), t.trim_start())
    } else {
        (None, text)
    };
    egui::Frame::none()
        .fill(color.gamma_multiply(0.18))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.7)))
        .rounding(egui::Rounding::same(20.0))
        .inner_margin(egui::Margin::symmetric(12.0, 4.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(filled) = dot {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    if filled {
                        ui.painter().circle_filled(r.center(), 4.5, color);
                    } else {
                        ui.painter().circle_stroke(r.center(), 4.0, egui::Stroke::new(1.5, color));
                    }
                }
                ui.label(RichText::new(text).color(color).size(13.5));
            });
        })
        .response
}

/// Segmentado: devolve true se mudou.
fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, items: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (v, label) in items {
            let sel = *value == *v;
            let b = egui::Button::new(RichText::new(*label).color(if sel { Color32::WHITE } else { TEXT }))
                .fill(if sel { ACCENT } else { CARD_HI })
                .min_size(egui::vec2(58.0, 30.0));
            if ui.add(b).clicked() && !sel {
                *value = *v;
                changed = true;
            }
        }
    });
    changed
}

/// Cartao clicavel: nome do botao em destaque e a funcao atual em cinza.
fn key_card(ui: &mut egui::Ui, name: &str, func: &str, selected: bool, modified: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), egui::Sense::click());
    let fill = if selected { ACCENT } else if resp.hovered() { CARD_HI } else { CARD };
    ui.painter().rect_filled(rect, 10.0, fill);
    if modified && !selected {
        ui.painter().rect_stroke(rect, 10.0, egui::Stroke::new(1.0, WARN.gamma_multiply(0.8)));
    }
    let fg = if selected { Color32::WHITE } else { TEXT };
    let sub = if selected { Color32::from_white_alpha(210) } else { MUTED };
    ui.painter().text(rect.left_top() + egui::vec2(14.0, 9.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional(15.5), fg);
    ui.painter().text(rect.left_top() + egui::vec2(14.0, 30.0), egui::Align2::LEFT_TOP, func, egui::FontId::proportional(13.5), sub);
    if modified {
        ui.painter().text(rect.right_top() + egui::vec2(-12.0, 9.0), egui::Align2::RIGHT_TOP, "alterado", egui::FontId::proportional(12.0), if selected { Color32::WHITE } else { WARN });
    }
    resp
}

fn snap_dpi(v: u32) -> u32 {
    let v = v.clamp(50, dpi::MAX_DPI);
    if v <= 10000 {
        ((v + 25) / 50 * 50).clamp(50, 10000)
    } else {
        ((v + 50) / 100 * 100).clamp(10100, dpi::MAX_DPI)
    }
}

const BRIGHT_DPI: [u8; 10] = [16, 30, 60, 90, 128, 150, 180, 210, 230, 255];

fn bright_index(v: u8) -> usize {
    BRIGHT_DPI.iter().position(|b| *b == v).unwrap_or(4)
}

const LED_MODES: [&str; 7] = ["Desligado", "Arco-íris em movimento", "Cor única", "Arco-íris fixo", "Neon", "Arco-íris piscando", "Colorido fixo"];
const IDLE_LED: [(u8, &str); 12] = [
    (1, "10 s"), (3, "30 s"), (6, "1 min"), (18, "3 min"), (30, "5 min"), (60, "10 min"),
    (90, "15 min"), (120, "20 min"), (150, "25 min"), (180, "30 min"), (210, "35 min"), (240, "40 min"),
];
const PEAK_TIME: [(u8, &str); 6] = [(3, "30 s"), (6, "1 min"), (12, "2 min"), (30, "5 min"), (60, "10 min"), (90, "15 min")];

fn egui_key_hid(k: egui::Key) -> Option<u16> {
    use egui::Key::*;
    Some(match k {
        A => 4, B => 5, C => 6, D => 7, E => 8, F => 9, G => 10, H => 11, I => 12, J => 13, K => 14, L => 15, M => 16,
        N => 17, O => 18, P => 19, Q => 20, R => 21, S => 22, T => 23, U => 24, V => 25, W => 26, X => 27, Y => 28, Z => 29,
        Num1 => 30, Num2 => 31, Num3 => 32, Num4 => 33, Num5 => 34, Num6 => 35, Num7 => 36, Num8 => 37, Num9 => 38, Num0 => 39,
        Enter => 40, Escape => 41, Backspace => 42, Tab => 43, Space => 44, Minus => 45, Equals => 46,
        OpenBracket => 47, CloseBracket => 48, Backslash => 49, Semicolon => 51, Quote => 52, Backtick => 53,
        Comma => 54, Period => 55, Slash => 56,
        F1 => 58, F2 => 59, F3 => 60, F4 => 61, F5 => 62, F6 => 63, F7 => 64, F8 => 65, F9 => 66, F10 => 67, F11 => 68, F12 => 69,
        Insert => 73, Home => 74, PageUp => 75, Delete => 76, End => 77, PageDown => 78,
        ArrowRight => 79, ArrowLeft => 80, ArrowDown => 81, ArrowUp => 82,
        _ => return None,
    })
}

fn key_name(kind: CodeType, code: u16) -> String {
    KEYS.iter().find(|(_, t, c)| *t == kind && *c == code).map(|(n, ..)| n.to_string()).unwrap_or_else(|| format!("{code:#x}"))
}

fn mods_list(m: egui::Modifiers) -> Vec<(CodeType, u16)> {
    let mut v = vec![];
    if m.ctrl {
        v.push((CodeType::Modify, 1));
    }
    if m.shift {
        v.push((CodeType::Modify, 2));
    }
    if m.alt {
        v.push((CodeType::Modify, 4));
    }
    if m.mac_cmd || m.command && !m.ctrl {
        v.push((CodeType::Modify, 8));
    }
    v
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, demo: Option<Flash>) -> Self {
        Self::with_ctx(&cc.egui_ctx, demo)
    }

    fn with_ctx(ctx: &egui::Context, demo: Option<Flash>) -> Self {
        let is_demo = demo.is_some();
        set_theme(ctx);
        let repaint_ctx = ctx.clone();
        let (h, _usb) = worker::spawn(move || repaint_ctx.request_repaint(), demo);
        let start_page = std::env::args()
            .skip_while(|a| a != "--page")
            .nth(1)
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| PAGES.get(n).map(|p| p.0))
            .unwrap_or(Page::Start);
        // releitura do X11 em segundo plano: a cada 2 s enquanto a pagina dele esta aberta (ou na hora, se pedirem)
        let (x11_tx, x11_rd) = std::sync::mpsc::channel();
        let x11_want = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let x11_force = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (want, force, ctx2) = (x11_want.clone(), x11_force.clone(), ctx.clone());
            std::thread::spawn(move || {
                use std::sync::atomic::Ordering::Relaxed;
                let mut last = Instant::now() - Duration::from_secs(10);
                loop {
                    std::thread::sleep(Duration::from_millis(150));
                    if !want.load(Relaxed) {
                        continue;
                    }
                    if force.swap(false, Relaxed) || last.elapsed() >= Duration::from_secs(2) {
                        last = Instant::now();
                        let r = m815_rs::x11::X11::open().and_then(|d| d.read_state()).map_err(|e| format!("{e:#}"));
                        if x11_tx.send(r).is_err() {
                            break;
                        }
                        ctx2.request_repaint();
                    }
                }
            });
        }
        // bateria do X11: escuta as notificacoes do mouse o tempo todo (aparece no Inicio e no topo)
        let (x11_batt_tx, x11_batt_rx) = std::sync::mpsc::channel();
        {
            let ctx3 = ctx.clone();
            std::thread::spawn(move || m815_rs::x11::watch_battery(x11_batt_tx, move || ctx3.request_repaint()));
        }
        App {
            h,
            link: Link::Searching,
            battery: None,
            online: true,
            waiting: None,
            ble: None,
            loaded: Flash::blank(),
            edit: Flash::blank(),
            end: FIRST_READ_END,
            have_data: false,
            progress: None,
            busy: false,
            applying: vec![],
            toast: None,
            page: start_page,
            confirm: None,
            dialog: None,
            sel_key: 0,
            combo_draft: vec![],
            capturing_combo: false,
            macro_draft: None,
            sel_macro: 0,
            rec: Recorder { on: false, last: 0.0, mods: egui::Modifiers::NONE },
            adv_rates: false,
            demo: is_demo,
            centered: false,
            batt_samples: vec![],
            usage_events: vec![],
            batt_loaded: None,
            batt_window: 1,
            poll_run: None,
            poll_result: None,
            poll_sel: None,
            devs: vec![],
            active: Mouse::M815,
            devs_at: None,
            x11_rx: None,
            x11_state: None,
            x11_edit: None,
            x11_rd,
            x11_want,
            x11_force,
            x11_err: None,
            x11_ext: false,
            x11_read_at: None,
            x11_batt: None,
            x11_batt_rx,
        }
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast { text: text.into(), error, until: Instant::now() + Duration::from_secs(if error { 9 } else { 4 }) });
    }

    /// Dongle plugado, mas sem o mouse conectado a ele: os dados lidos sao do cache do dongle e nao da para gravar.
    fn mouse_missing(&self) -> bool {
        matches!(self.link, Link::Connected { conn: Conn::Usb { pid: 0xF5D5 }, .. }) && !self.online
    }

    fn connected(&self) -> bool {
        matches!(self.link, Link::Connected { .. }) && self.have_data
    }

    /// Mudancas reais (semanticas) ainda nao gravadas no mouse.
    fn pending(&self) -> Vec<diff::Change> {
        if self.have_data {
            diff::changes(&self.loaded, &self.edit, self.end)
        } else {
            vec![]
        }
    }

    fn dirty(&self) -> bool {
        !self.pending().is_empty()
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.h.rx.try_recv() {
            match ev {
                Event::DongleWaiting { pid } => {
                    self.link = Link::Searching;
                    self.have_data = false;
                    self.waiting = Some(pid);
                }
                Event::Searching => {
                    self.waiting = None;
                    self.link = Link::Searching;
                    self.have_data = false;
                    self.battery = None;
                }
                Event::Connected { conn, version, profile, battery, online, flash, end } => {
                    self.waiting = None;
                    self.loaded = *flash.clone();
                    self.edit = *flash;
                    self.end = end;
                    self.have_data = true;
                    self.battery = battery;
                    self.online = online;
                    self.link = Link::Connected { conn, version, profile };
                    self.progress = None;
                    self.macro_draft = None;
                    self.load_combo_draft();
                }
                Event::FullFlash(f) => {
                    self.loaded.0[FIRST_READ_END..].copy_from_slice(&f.0[FIRST_READ_END..]);
                    self.edit.0[FIRST_READ_END..].copy_from_slice(&f.0[FIRST_READ_END..]);
                    self.end = FLASH_SIZE;
                    self.progress = None;
                }
                Event::Progress { what, frac } => self.progress = if frac >= 1.0 && what != "Lendo macros" { None } else { Some((what, frac)) },
                Event::Battery(b) => self.battery = Some(b),
                Event::Online { online, version, battery } => {
                    self.online = online;
                    if let Link::Connected { version: v, .. } = &mut self.link {
                        if let Some(nv) = version {
                            *v = nv;
                        }
                    }
                    if online {
                        self.battery = battery.or(self.battery.take());
                        self.say("Mouse conectado ao dongle.", false);
                    } else {
                        self.battery = None;
                        self.say("O mouse saiu do dongle (desligado ou em outro modo).", true);
                    }
                }
                Event::Profile(p) => {
                    if let Link::Connected { profile, .. } = &mut self.link {
                        *profile = p;
                    }
                }
                Event::Header(h) => self.merge_header(&h),
                Event::Applied { packets, backup, reverted, actual } => {
                    self.busy = false;
                    self.progress = None;
                    // o estado REAL do mouse (relido depois de um tempo) vira a referencia
                    let end = self.end;
                    self.loaded.0[..end].copy_from_slice(&actual.0[..end]);
                    self.edit.0[..end].copy_from_slice(&actual.0[..end]);
                    if !reverted.is_empty() {
                        let list = reverted.iter().map(|r| format!("• {r}")).collect::<Vec<_>>().join("
");
                        self.say(format!("O mouse NÃO manteve estes valores (aceitou na hora e voltou atrás depois):
{list}
É comum quando o modelo não suporta o valor pedido."), true);
                        self.applying.clear();
                        continue;
                    }
                    let summary = self.applying.iter().take(4).cloned().collect::<Vec<_>>().join("
");
                    let more = if self.applying.len() > 4 { format!("
… e mais {}", self.applying.len() - 4) } else { String::new() };
                    let hint = if self.applying.iter().any(|c| c.starts_with("Taxa de polling")) {
                        "
A taxa foi gravada e conferida na memória do mouse. Para saber se ele realmente envia nessa taxa, use o Teste de polling."
                    } else {
                        ""
                    };
                    let extra = backup.map(|p| format!("
Backup: {}", p.display())).unwrap_or_default();
                    self.say(format!("Aplicado e conferido ({packets} pacotes):
{summary}{more}{hint}{extra}"), false);
                    self.applying.clear();
                }
                Event::Info(t) => {
                    self.busy = false;
                    self.progress = None;
                    self.say(t, false);
                }
                Event::Failed(t) => {
                    self.busy = false;
                    self.progress = None;
                    self.say(t, true);
                }
                Event::Disconnected => {
                    self.link = Link::Searching;
                    self.have_data = false;
                    self.battery = None;
                    self.busy = false;
                    self.progress = None;
                    self.say("Mouse desconectado. Procurando novamente…", true);
                }
                Event::Ble(b) => self.ble = b,
            }
        }
        if let Some(t) = &self.toast {
            if Instant::now() > t.until {
                self.toast = None;
            }
        }
    }

    /// O mouse mudou algo sozinho (ex.: botao de DPI): atualiza `loaded` e so a parte de `edit` que o usuario nao mexeu.
    fn merge_header(&mut self, h: &[u8; 16]) {
        for i in 0..16 {
            if self.edit.0[i] == self.loaded.0[i] {
                self.edit.0[i] = h[i];
            }
            self.loaded.0[i] = h[i];
        }
    }

    fn send(&mut self, j: Job) {
        let _ = self.h.tx.send(j);
    }

    fn apply(&mut self) {
        if !self.dirty() || self.busy {
            return;
        }
        if self.mouse_missing() {
            self.say("O mouse não está conectado ao dongle: ligue-o no modo 2.4G (ou use o cabo) para gravar.", true);
            return;
        }
        if !keyfn::has_left_button(&self.edit) {
            self.say("Mantenha ao menos um botão esquerdo (o mouse fica inutilizável sem ele).", true);
            return;
        }
        self.busy = true;
        self.applying = self.pending().iter().map(|c| c.text()).collect();
        self.send(Job::Apply { new: Box::new(self.edit.clone()), old: Box::new(self.loaded.clone()), end: self.end });
    }

    fn discard(&mut self) {
        self.edit.0[..self.end].copy_from_slice(&self.loaded.0[..self.end]);
        self.macro_draft = None;
        self.load_combo_draft();
    }

    fn load_combo_draft(&mut self) {
        let o = OFF_SHORTCUTS + self.sel_key * macros::SHORTCUT_SIZE;
        self.combo_draft = Shortcut::decode(&self.edit.0[o..o + macros::SHORTCUT_SIZE])
            .map(|s| {
                let half = s.actions.len() / 2;
                s.actions[..half].iter().map(|a| (a.kind, a.code)).collect()
            })
            .unwrap_or_default();
    }

    // ---------- topo e navegação ----------

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(18.0, 12.0))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                // marca em duas cores, cortada na segunda maiuscula ("Mouse" + "Hub")
                let cut = APP_NAME.char_indices().skip(1).find(|(_, c)| c.is_uppercase()).map(|(i, _)| i).unwrap_or(APP_NAME.len());
                let (a, b) = APP_NAME.split_at(cut);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(a).strong().size(22.0).color(ACCENT));
                    ui.label(RichText::new(b).size(22.0));
                });
                ui.add_space(12.0);
                // seletor do mouse em uso (fora da tela Inicio)
                if self.page != Page::Start {
                    ui.label(muted("Mouse:"));
                    let (m815_on, x11_on) = (self.m815_present(), self.x11_present());
                    for (m, label, on) in [(Mouse::M815, "Redragon M815", m815_on), (Mouse::X11, "Attack Shark X11", x11_on)] {
                        if !on && self.active != m {
                            continue;
                        }
                        let sel = self.active == m;
                        let txt = RichText::new(if on { label.to_string() } else { format!("{label} (desconectado)") }).size(14.0).color(if sel { Color32::WHITE } else if on { TEXT } else { MUTED });
                        let b = egui::Button::new(txt).fill(if sel { ACCENT } else { Color32::TRANSPARENT }).min_size(egui::vec2(0.0, 28.0));
                        if ui.add(b).on_hover_text("Trocar o mouse que está sendo configurado").clicked() && !sel {
                            self.active = m;
                            if page_mouse(self.page).is_some() {
                                self.page = if m == Mouse::M815 { Page::Home } else { Page::X11 };
                            }
                        }
                    }
                    ui.add_space(8.0);
                }
                if matches!(self.page, Page::X11 | Page::X11Dpi) {
                    match self.devs.iter().find(|r| r.vid == m815_rs::x11::VID) {
                        Some(r) => pill(ui, &format!("● Conectado via {}", r.link), GOOD),
                        None => pill(ui, "○ X11 não encontrado", MUTED),
                    };
                } else if matches!(self.page, Page::Start | Page::PollTest | Page::Battery) {
                    let n = self.hub_mice().len();
                    if n == 0 {
                        pill(ui, "○ Nenhum mouse conectado", MUTED);
                    } else {
                        pill(ui, &format!("● {n} mouse{} conectado{}", if n > 1 { "s" } else { "" }, if n > 1 { "s" } else { "" }), GOOD);
                    }
                } else {
                match &self.link {
                    Link::Connected { conn: Conn::Usb { pid: 0xF5D5 }, .. } if !self.online => {
                        pill(ui, "● Dongle conectado · mouse desligado", WARN);
                    }
                    Link::Connected { conn: Conn::Usb { pid }, .. } => {
                        pill(ui, if *pid == 0xF5D5 { "● Conectado via dongle 2.4G" } else { "● Conectado por cabo USB" }, GOOD);
                    }
                    Link::Connected { conn: Conn::Demo, .. } => {
                        pill(ui, "● Modo demonstração (mouse simulado)", WARN);
                    }
                    Link::Searching => match (&self.ble, self.waiting) {
                        (_, Some(_)) => {
                            pill(ui, "● Dongle encontrado · o mouse não responde", WARN);
                        }
                        (Some(_), _) => {
                            pill(ui, "● Bluetooth: só bateria", WARN);
                        }
                        (None, _) => {
                            pill(ui, "○ Procurando o mouse…", MUTED);
                        }
                    },
                }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.dirty() {
                        let apply = egui::Button::new(RichText::new("✔ Aplicar no mouse").strong().color(Color32::WHITE)).fill(ACCENT);
                        let can = !self.busy && !self.mouse_missing();
                        let tip = if self.mouse_missing() { "Ligue o mouse no modo 2.4G (ou use o cabo) para gravar" } else { "Ctrl+S" };
                        if ui.add_enabled(can, apply).on_hover_text(tip).clicked() {
                            self.apply();
                        }
                        if ui.add_enabled(!self.busy, egui::Button::new("Descartar")).clicked() {
                            self.discard();
                        }
                        let pend = self.pending();
                        pill(ui, &format!("Alterações não aplicadas ({})", pend.len()), WARN).on_hover_ui(|ui| {
                            ui.set_max_width(420.0);
                            ui.label(RichText::new("O que vai mudar no mouse").strong());
                            for c in pend.iter().take(14) {
                                ui.label(format!("• {}", c.text()));
                            }
                            if pend.len() > 14 {
                                ui.label(muted(&format!("… e mais {}", pend.len() - 14)));
                            }
                        });
                    }
                    if self.page != Page::Start {
                        self.battery_chip(ui);
                    }
                });
            });
            if let Some((what, frac)) = self.progress {
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(frac).desired_height(8.0).fill(ACCENT));
                ui.label(muted(&format!("{what}… {:.0}%", frac * 100.0)));
            }
        });
    }

    /// Ultima bateria do X11 (some se o mouse parar de notificar por mais de 10 s).
    fn x11_battery(&self) -> Option<m815_rs::x11::Battery> {
        self.x11_batt.filter(|(_, t)| t.elapsed() < Duration::from_secs(10)).map(|(b, _)| b)
    }

    fn battery_chip(&self, ui: &mut egui::Ui) {
        if self.active == Mouse::X11 {
            match self.x11_battery() {
                Some(b) => pill(ui, &format!("🔋 {}%", b.percent), if b.percent <= 15 { ACCENT } else if b.percent <= 30 { WARN } else { GOOD }),
                None => pill(ui, "🔋 —", MUTED),
            };
            return;
        }
        let (txt, level, charging) = match (&self.battery, &self.ble) {
            (Some(b), _) => (format!("{}%", b.level), Some(b.level), b.charging),
            (None, Some((_, l))) => (format!("{l}%"), Some(*l), false),
            _ => ("—".into(), None, false),
        };
        let color = match level {
            Some(l) if l <= 15 => ACCENT,
            Some(l) if l <= 30 => WARN,
            Some(_) => GOOD,
            None => MUTED,
        };
        pill(ui, &format!("🔋 {txt}{}", if charging { " ⚡" } else { "" }), color);
    }

    fn nav_button(&mut self, ui: &mut egui::Ui, page: Page) {
        let Some((_, icon, label)) = PAGES.iter().find(|p| p.0 == page) else { return };
        let sel = self.page == page;
        let b = egui::Button::new(RichText::new(format!("{icon}  {label}")).size(15.0).color(if sel { Color32::WHITE } else { TEXT }))
            .fill(if sel { ACCENT } else { Color32::TRANSPARENT })
            .min_size(egui::vec2(ui.available_width(), 36.0));
        if ui.add(b).clicked() {
            self.page = page;
        }
    }

    fn m815_present(&self) -> bool {
        self.devs.iter().any(|r| r.vid == 0x3554) || matches!(self.link, Link::Connected { .. }) || self.ble.is_some()
    }

    fn x11_present(&self) -> bool {
        self.devs.iter().any(|r| r.vid == m815_rs::x11::VID)
    }

    fn nav(&mut self, ctx: &egui::Context) {
        let (m815_on, x11_on) = (self.m815_present(), self.x11_present());
        egui::SidePanel::left("nav").exact_width(200.0).frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::same(12.0))).show(ctx, |ui| {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (gi, (name, pages)) in GROUPS.iter().enumerate() {
                    if name.is_empty() {
                        for p in pages.iter() {
                            self.nav_button(ui, *p);
                        }
                        ui.add_space(6.0);
                        continue;
                    }
                    // "⏺" = presente (verde), "○" = ausente; so o grupo do mouse presente ou em uso abre sozinho
                    let (on, mine) = match *name {
                        "REDRAGON M815" => (Some(m815_on), self.active == Mouse::M815),
                        "ATTACK SHARK X11" => (Some(x11_on), self.active == Mouse::X11),
                        _ => (None, true),
                    };
                    let head = match on {
                        Some(true) => RichText::new(format!("⏺  {name}")).color(GOOD),
                        Some(false) => RichText::new(format!("○  {name}")).color(MUTED),
                        None => RichText::new(*name).color(MUTED),
                    }
                    .size(12.0)
                    .strong();
                    egui::CollapsingHeader::new(head).id_salt(("nav_group", gi)).default_open(on.unwrap_or(true) || (mine && self.page != Page::Start)).show(ui, |ui| {
                        for p in pages.iter() {
                            self.nav_button(ui, *p);
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        });
        // rodape fixo
        egui::TopBottomPanel::bottom("nav_foot").frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(14.0, 6.0))).show(ctx, |ui| {
            ui.label(muted(concat!("v", env!("CARGO_PKG_VERSION"), " · projeto independente")));
        });
    }

    fn offline_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("🖱").size(64.0));
            if self.waiting.is_some() {
                ui.label(RichText::new("O dongle foi encontrado, mas o mouse não responde").size(22.0).strong());
                ui.add_space(6.0);
                ui.label(muted("O app continua tentando e conecta sozinho assim que o mouse responder."));
                ui.add_space(8.0);
                for tip in [
                    "Mova o mouse ou clique nele: no modo 2.4G ele dorme quando fica parado.",
                    "Confira se a chave do mouse está no modo 2.4G (e não em Bluetooth).",
                    "Se preferir, conecte o cabo USB de dados.",
                ] {
                    ui.label(format!("•  {tip}"));
                }
            } else {
                ui.label(RichText::new("Conecte o mouse por cabo USB ou pelo dongle 2.4G").size(22.0).strong());
                ui.add_space(6.0);
                ui.label(muted("O app procura o mouse sozinho e conecta assim que ele aparecer."));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 360.0).max(0.0) / 2.0);
                if ui.button("🔄 Procurar novamente").clicked() {
                    self.send(Job::Rescan);
                }
                if ui.button("👁 Ver em modo demonstração").on_hover_text("Usa um mouse simulado para você conhecer o app.").clicked() {
                    self.demo = true;
                    self.send(Job::StartDemo);
                }
            });
        });
        ui.add_space(24.0);
        card(ui, |ui| {
            ui.label(title("E o Bluetooth?"));
            ui.label("Por Bluetooth o mouse funciona como um mouse comum e informa a bateria, mas o firmware não expõe nenhum canal de configuração. Isso vale para qualquer programa, inclusive o oficial (que mostra “Please Connect Your Gaming Device”). Para mudar DPI, botões, macros e luzes, use o cabo ou o dongle; a configuração fica gravada no mouse e continua valendo no Bluetooth.");
            ui.add_space(6.0);
            match &self.ble {
                Some((name, level)) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Bluetooth: {name}")).strong());
                        ui.label(format!("bateria {level}%"));
                    });
                }
                None => {
                    ui.label(muted("Nenhum mouse Bluetooth conectado encontrado (a bateria aparece aqui quando houver)."));
                }
            }
        });
    }

    // ---------- páginas ----------

    fn page_home(&mut self, ui: &mut egui::Ui) {
        ui.heading("Redragon M815 · Visão geral");
        let Link::Connected { conn, version, profile } = &self.link else { return };
        let (conn, version, profile) = (conn.clone(), version.clone(), *profile);
        ui.columns(2, |cols| {
            card(&mut cols[0], |ui| {
                ui.label(title("Dispositivo"));
                egui::Grid::new("dev").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
                    ui.label(muted("Modelo"));
                    ui.label("Redragon M815");
                    ui.end_row();
                    ui.label(muted("Conexão"));
                    ui.label(match conn {
                        Conn::Usb { pid: 0xF5D5 } => "Dongle 2.4G",
                        Conn::Usb { .. } => "Cabo USB",
                        Conn::Demo => "Simulada",
                    });
                    ui.end_row();
                    ui.label(muted("Firmware"));
                    ui.label(&version);
                    ui.end_row();
                    ui.label(muted("Perfil ativo"));
                    ui.label(format!("{}", profile + 1));
                    ui.end_row();
                    ui.label(muted("Sensor"));
                    ui.label("PixArt PAW3311");
                    ui.end_row();
                });
            });
            card(&mut cols[1], |ui| {
                ui.label(title("Bateria"));
                match &self.battery {
                    Some(b) => {
                        ui.label(RichText::new(format!("{}%", b.level)).size(40.0).strong().color(if b.level <= 15 { ACCENT } else if b.level <= 30 { WARN } else { GOOD }));
                        ui.add(egui::ProgressBar::new(b.level as f32 / 100.0).desired_height(10.0));
                        ui.label(muted(&format!("{} mV{}", b.millivolts, if b.charging { " · carregando" } else { "" })));
                    }
                    None => {
                        ui.label("—");
                        ui.label(muted("Sem leitura agora (o mouse pode estar dormindo: mova-o). Veja a página Bateria."));
                    }
                }
            });
        });
        ui.add_space(4.0);
        card(ui, |ui| {
            ui.label(title("Resumo da configuração"));
            let n = self.edit.get(Field::MaxDpi).min(DPI_MAX_STAGES);
            let cur = self.edit.get(Field::CurrentDpi) as usize;
            let s = self.edit.dpi_stage(cur.min(4));
            let now = dpi::decode(s.x, s.ex).map(|d| d.to_string()).unwrap_or("?".into());
            egui::Grid::new("sum").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
                ui.label(muted("DPI atual"));
                ui.label(RichText::new(format!("{now} (estágio {} de {n})", cur + 1)).strong());
                ui.end_row();
                ui.label(muted("Taxa de polling"));
                ui.label(report_rate_hz(self.edit.get(Field::ReportRate)).map(|h| format!("{h} Hz")).unwrap_or("?".into()));
                ui.end_row();
                ui.label(muted("Debounce"));
                ui.label(format!("{} ms", self.edit.get(Field::KeyDebounce)));
                ui.end_row();
            });
        });
    }

    fn page_dpi(&mut self, ui: &mut egui::Ui) {
        ui.heading("DPI");
        let mut count = self.edit.get(Field::MaxDpi).clamp(1, DPI_MAX_STAGES);
        let mut cur = self.edit.get(Field::CurrentDpi);
        card(ui, |ui| {
            ui.label(title("Quantidade de estágios"));
            ui.label(muted("Quantos níveis de DPI o botão de DPI percorre."));
            let items: Vec<(u8, String)> = (1..=DPI_MAX_STAGES).map(|n| (n, n.to_string())).collect();
            let items: Vec<(u8, &str)> = items.iter().map(|(n, s)| (*n, s.as_str())).collect();
            if segmented(ui, &mut count, &items) {
                self.edit.set(Field::MaxDpi, count);
                if cur >= count {
                    cur = 0;
                    self.edit.set(Field::CurrentDpi, 0);
                }
            }
        });
        for i in 0..count as usize {
            let mut st = self.edit.dpi_stage(i);
            let mut value = dpi::decode(st.x, st.ex).unwrap_or(800);
            let mut changed = false;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Estágio {}", i + 1)).strong().size(16.0));
                    if cur as usize == i {
                        pill(ui, "em uso", GOOD);
                    } else if ui.small_button("Usar este").on_hover_text("Define este como o estágio atual do mouse").clicked() {
                        cur = i as u8;
                        self.edit.set(Field::CurrentDpi, cur);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut rgb = st.rgb;
                        if ui.color_edit_button_srgb(&mut rgb).on_hover_text("Cor do LED neste estágio").changed() {
                            st.rgb = rgb;
                            changed = true;
                        }
                        ui.label(muted("Cor"));
                    });
                });
                ui.horizontal(|ui| {
                    let mut v = value as f64;
                    let s = egui::Slider::new(&mut v, 50.0..=12000.0).logarithmic(true).show_value(false);
                    if ui.add_sized([ui.available_width() - 150.0, 24.0], s).changed() {
                        value = snap_dpi(v as u32);
                        changed = true;
                    }
                    let mut dv = value;
                    if ui.add(egui::DragValue::new(&mut dv).range(50..=12000).speed(10)).changed() {
                        value = snap_dpi(dv);
                        changed = true;
                    }
                    ui.label(muted("DPI"));
                });
                ui.horizontal_wrapped(|ui| {
                    for p in [400, 800, 1200, 1600, 2400, 3200, 4000, 6400] {
                        if ui.add(egui::Button::new(RichText::new(p.to_string()).size(13.0)).min_size(egui::vec2(46.0, 24.0))).clicked() {
                            value = p;
                            changed = true;
                        }
                    }
                });
                if value > 10000 {
                    ui.label(RichText::new("Acima de 10000 DPI o sensor trabalha em passos de 100.").color(WARN).size(13.0));
                }
            });
            if changed {
                if let Some((code, ex)) = dpi::encode(snap_dpi(value)) {
                    st.x = code;
                    st.y = code;
                    st.ex = ex;
                    self.edit.set_dpi_stage(i, st);
                }
            }
        }
    }

    fn apply_key(&mut self, slot: usize, act: KeyAction) {
        let before = self.edit.key(slot);
        self.edit.set_key(slot, act.to_key());
        let so = OFF_SHORTCUTS + slot * macros::SHORTCUT_SIZE;
        let sc = match act {
            KeyAction::Media(c) => Some(keyfn::media_shortcut(c)),
            KeyAction::Combo => keyfn::combo_shortcut(&self.combo_draft),
            _ => None,
        };
        if matches!(act, KeyAction::Combo) && sc.is_none() {
            // combinação ainda vazia: não grava até haver ao menos uma tecla
            self.edit.set_key(slot, before);
            return;
        }
        if let Some(s) = sc {
            if let Ok(b) = s.encode() {
                self.edit.0[so..so + macros::SHORTCUT_SIZE].copy_from_slice(&b);
            }
        }
        if !keyfn::has_left_button(&self.edit) {
            self.edit.set_key(slot, before);
            self.say("Mantenha ao menos um botão esquerdo.", true);
        }
    }

    fn page_buttons(&mut self, ui: &mut egui::Ui) {
        ui.heading("Botões");
        ui.label(muted("Escolha um botão e defina o que ele faz. As alterações só vão para o mouse quando você clicar em “Aplicar”."));
        let slot = self.sel_key;
        let mut new_sel = slot;
        let this = std::cell::RefCell::new(&mut *self);
        split_cols(
            ui,
            300.0,
            |ui| {
                let me = this.borrow();
                for (i, name, def) in PHYSICAL_KEYS {
                    let act = KeyAction::from_key(me.edit.key(*i));
                    let changed = me.edit.key(*i) != *def;
                    if key_card(ui, name, &act.label(), *i == slot, changed).clicked() {
                        new_sel = *i;
                    }
                }
            },
            |ui| this.borrow_mut().key_editor(ui, slot),
        );
        drop(this);
        if new_sel != self.sel_key {
            self.sel_key = new_sel;
            self.capturing_combo = false;
            self.load_combo_draft();
        }
    }

    fn key_editor(&mut self, ui: &mut egui::Ui, slot: usize) {
        let name = PHYSICAL_KEYS.iter().find(|(i, ..)| *i == slot).map(|(_, n, _)| *n).unwrap_or("");
        let mut act = KeyAction::from_key(self.edit.key(slot));
        let orig = act;
        let draft_before = self.combo_draft.clone();
        card(ui, |ui| {
            ui.label(title(&format!("Função de “{name}”")));
            let cat = |a: &KeyAction| match a {
                KeyAction::Off => 0,
                KeyAction::Mouse(_) => 1,
                KeyAction::Dpi(_) => 2,
                KeyAction::ScrollLR { .. } | KeyAction::ScrollUD { .. } => 3,
                KeyAction::Media(_) => 4,
                KeyAction::Combo => 5,
                KeyAction::Macro { .. } => 6,
                KeyAction::Fire { .. } => 7,
                KeyAction::PollingRate => 8,
                KeyAction::Profile => 9,
                KeyAction::DpiLock(_) => 10,
                KeyAction::LightToggle | KeyAction::LightEffect => 11,
                KeyAction::Unknown(_) => 12,
            };
            const CATS: [&str; 13] = [
                "Desativado", "Botão do mouse", "Troca de DPI", "Rolagem", "Tecla de mídia", "Combinação de teclas",
                "Macro", "Fire (repetir clique)", "Alternar taxa de polling", "Alternar perfil", "Trava de DPI", "Luz", "Outra (avançado)",
            ];
            let mut c = cat(&act);
            egui::ComboBox::from_id_salt("cat").width(260.0).selected_text(CATS[c]).show_ui(ui, |ui| {
                for (i, n) in CATS.iter().enumerate().take(12) {
                    ui.selectable_value(&mut c, i, *n);
                }
            });
            if c != cat(&act) {
                act = match c {
                    0 => KeyAction::Off,
                    1 => KeyAction::Mouse(1),
                    2 => KeyAction::Dpi(DpiKey::Loop),
                    3 => KeyAction::ScrollUD { down: false },
                    4 => KeyAction::Media(MEDIA_KEYS[0].1),
                    5 => KeyAction::Combo,
                    6 => KeyAction::Macro { id: 0, repeat: MacroRepeat::Times(1) },
                    7 => KeyAction::Fire { interval: 50, times: 0 },
                    8 => KeyAction::PollingRate,
                    9 => KeyAction::Profile,
                    10 => KeyAction::DpiLock(800),
                    _ => KeyAction::LightToggle,
                };
            }
            ui.add_space(4.0);
            match &mut act {
                KeyAction::Mouse(m) => {
                    for (v, n) in [(1u8, "Esquerdo"), (2, "Direito"), (4, "Meio (roda)"), (8, "Voltar"), (0x10, "Avançar")] {
                        ui.radio_value(m, v, n);
                    }
                }
                KeyAction::Dpi(d) => {
                    ui.radio_value(d, DpiKey::Loop, "Alternar entre os estágios");
                    ui.radio_value(d, DpiKey::Add, "Aumentar (DPI +)");
                    ui.radio_value(d, DpiKey::Dec, "Diminuir (DPI −)");
                }
                KeyAction::ScrollLR { .. } | KeyAction::ScrollUD { .. } => {
                    let mut sel = match act {
                        KeyAction::ScrollUD { down: false } => 0,
                        KeyAction::ScrollUD { down: true } => 1,
                        KeyAction::ScrollLR { right: false } => 2,
                        _ => 3,
                    };
                    let before = sel;
                    for (v, n) in [(0, "Para cima"), (1, "Para baixo"), (2, "Para a esquerda"), (3, "Para a direita")] {
                        ui.radio_value(&mut sel, v, n);
                    }
                    if sel != before {
                        act = match sel {
                            0 => KeyAction::ScrollUD { down: false },
                            1 => KeyAction::ScrollUD { down: true },
                            2 => KeyAction::ScrollLR { right: false },
                            _ => KeyAction::ScrollLR { right: true },
                        };
                    }
                }
                KeyAction::Media(code) => {
                    egui::ComboBox::from_id_salt("media").width(260.0).selected_text(keyfn::media_name(*code).unwrap_or("outra")).show_ui(ui, |ui| {
                        for (n, c) in MEDIA_KEYS {
                            ui.selectable_value(code, *c, *n);
                        }
                    });
                }
                KeyAction::Combo => {
                    ui.label(muted("Até 3 teclas pressionadas juntas (por exemplo Ctrl + C)."));
                    let txt = if self.combo_draft.is_empty() {
                        "nenhuma tecla".to_string()
                    } else {
                        self.combo_draft.iter().map(|(k, c)| key_name(*k, *c)).collect::<Vec<_>>().join(" + ")
                    };
                    ui.label(RichText::new(txt).strong().size(17.0));
                    ui.horizontal(|ui| {
                        let label = if self.capturing_combo { "⏺ Pressione a combinação… (clique para cancelar)" } else { "⌨ Gravar combinação" };
                        if ui.button(label).clicked() {
                            self.capturing_combo = !self.capturing_combo;
                        }
                        if ui.button("Limpar").clicked() {
                            self.combo_draft.clear();
                        }
                    });
                    if self.capturing_combo {
                        let evs = ui.input(|i| i.events.clone());
                        for e in evs {
                            if let egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } = e {
                                if let Some(code) = egui_key_hid(key) {
                                    let mut keys = mods_list(modifiers);
                                    keys.push((CodeType::Normal, code));
                                    keys.truncate(3);
                                    self.combo_draft = keys;
                                    self.capturing_combo = false;
                                }
                            }
                        }
                    }
                }
                KeyAction::Macro { id, repeat } => {
                    let names: Vec<String> = (0..16).map(|s| self.macro_name(s)).collect();
                    egui::ComboBox::from_id_salt("macrosel").width(260.0).selected_text(format!("{}: {}", *id as usize + 1, names[*id as usize])).show_ui(ui, |ui| {
                        for (s, n) in names.iter().enumerate() {
                            ui.selectable_value(id, s as u8, format!("{}: {n}", s + 1));
                        }
                    });
                    let mut mode = match repeat {
                        MacroRepeat::Times(_) => 0,
                        MacroRepeat::WhileHeld => 1,
                        MacroRepeat::UntilThisKey => 2,
                        MacroRepeat::UntilAnyKey => 3,
                    };
                    ui.radio_value(&mut mode, 0, "Repetir um número de vezes");
                    if mode == 0 {
                        let mut n = if let MacroRepeat::Times(n) = repeat { *n } else { 1 };
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.add(egui::DragValue::new(&mut n).range(1..=250).suffix(" vezes"));
                        });
                        *repeat = MacroRepeat::Times(n);
                    }
                    ui.radio_value(&mut mode, 1, "Repetir enquanto o botão estiver pressionado");
                    ui.radio_value(&mut mode, 2, "Repetir até apertar este botão de novo");
                    ui.radio_value(&mut mode, 3, "Repetir até apertar qualquer botão");
                    *repeat = match mode {
                        0 => if let MacroRepeat::Times(n) = *repeat { MacroRepeat::Times(n) } else { MacroRepeat::Times(1) },
                        1 => MacroRepeat::WhileHeld,
                        2 => MacroRepeat::UntilThisKey,
                        _ => MacroRepeat::UntilAnyKey,
                    };
                }
                KeyAction::Fire { interval, times } => {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(interval).range(10..=255).suffix(" ms"));
                        ui.label("entre cliques");
                    });
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(times).range(0..=3));
                        ui.label("repetições extras (0 = repete enquanto segurar)");
                    });
                }
                KeyAction::DpiLock(d) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(d).range(50..=12800).speed(10));
                        ui.label("DPI enquanto o botão estiver pressionado");
                    });
                    *d = (*d / 50).max(1) * 50;
                }
                KeyAction::LightToggle | KeyAction::LightEffect => {
                    let mut t = matches!(act, KeyAction::LightToggle);
                    ui.radio_value(&mut t, true, "Ligar/desligar a luz");
                    ui.radio_value(&mut t, false, "Trocar o efeito de luz");
                    act = if t { KeyAction::LightToggle } else { KeyAction::LightEffect };
                }
                KeyAction::Unknown(k) => {
                    ui.label(muted(&format!("Função {} ({}, {}) definida de fábrica; escolha outra acima para substituir.", k.kind, k.p1, k.p2)));
                }
                _ => {}
            }
            ui.add_space(6.0);
            if let Some((.., def)) = PHYSICAL_KEYS.iter().find(|(i, ..)| *i == slot) {
                if ui.button("↺ Restaurar função de fábrica").clicked() {
                    act = KeyAction::from_key(*def);
                }
            }
            if slot == 0 {
                ui.label(muted("O botão esquerdo precisa existir em algum botão do mouse."));
            }
        });
        if act != orig || (matches!(act, KeyAction::Combo) && self.combo_draft != draft_before) {
            self.apply_key(slot, act);
        }
    }

    fn macro_name(&self, s: usize) -> String {
        if self.end < FLASH_SIZE {
            return "…".into();
        }
        let o = OFF_MACROS + s * macros::MACRO_SIZE;
        Macro::decode(&self.edit.0[o..o + macros::MACRO_SIZE]).map(|m| m.name).unwrap_or_else(|| "(vazia)".into())
    }

    fn page_macros(&mut self, ui: &mut egui::Ui) {
        ui.heading("Macros");
        if self.end < FLASH_SIZE {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Lendo as macros do mouse… (alguns segundos)");
                });
            });
            return;
        }
        let sel = self.sel_macro;
        let mut new_sel = sel;
        let this = std::cell::RefCell::new(&mut *self);
        split_cols(
            ui,
            250.0,
            |ui| {
                let me = this.borrow();
                ui.label(muted("16 posições. Atribua uma macro a um botão na página Botões."));
                for s in 0..16 {
                    let o = OFF_MACROS + s * macros::MACRO_SIZE;
                    let m = Macro::decode(&me.edit.0[o..o + macros::MACRO_SIZE]);
                    let txt = match &m {
                        Some(m) => format!("{}  {}  ({})", s + 1, m.name, m.actions.len()),
                        None => format!("{}  (vazia)", s + 1),
                    };
                    let b = egui::Button::new(RichText::new(txt).color(if s == sel { Color32::WHITE } else if m.is_some() { TEXT } else { MUTED }))
                        .fill(if s == sel { ACCENT } else { CARD })
                        .min_size(egui::vec2(ui.available_width(), 32.0));
                    if ui.add(b).clicked() {
                        new_sel = s;
                    }
                }
            },
            |ui| this.borrow_mut().macro_editor(ui, sel),
        );
        drop(this);
        if new_sel != self.sel_macro {
            self.sel_macro = new_sel;
            self.macro_draft = None;
            self.rec.on = false;
        }
    }

    fn macro_editor(&mut self, ui: &mut egui::Ui, slot: usize) {
        let o = OFF_MACROS + slot * macros::MACRO_SIZE;
        if self.macro_draft.as_ref().map(|d| d.slot) != Some(slot) {
            let m = Macro::decode(&self.edit.0[o..o + macros::MACRO_SIZE]);
            self.macro_draft = Some(match m {
                Some(m) => MacroDraft { slot, name: m.name, actions: m.actions },
                None => MacroDraft { slot, name: format!("Macro {}", slot + 1), actions: vec![] },
            });
        }
        // grava teclado enquanto o gravador estiver ligado
        if self.rec.on {
            let (evs, mods, time) = ui.input(|i| (i.events.clone(), i.modifiers, i.time));
            let d = self.macro_draft.as_mut().unwrap();
            let push = |d: &mut MacroDraft, rec: &mut Recorder, state, kind, code| {
                if let Some(last) = d.actions.last_mut() {
                    last.delay = (((time - rec.last) * 1000.0) as u32).min(65535) as u16;
                }
                rec.last = time;
                if d.actions.len() < macros::MAX_MACRO_ACTIONS {
                    d.actions.push(Action { state, kind, code, delay: 0 });
                }
            };
            for (was, now, code) in [
                (self.rec.mods.ctrl, mods.ctrl, 1u16),
                (self.rec.mods.shift, mods.shift, 2),
                (self.rec.mods.alt, mods.alt, 4),
            ] {
                if was != now {
                    push(d, &mut self.rec, if now { KeyState::Down } else { KeyState::Up }, CodeType::Modify, code);
                }
            }
            self.rec.mods = mods;
            for e in evs {
                if let egui::Event::Key { key, pressed, repeat: false, .. } = e {
                    if let Some(code) = egui_key_hid(key) {
                        push(d, &mut self.rec, if pressed { KeyState::Down } else { KeyState::Up }, CodeType::Normal, code);
                    }
                }
            }
            ui.ctx().request_repaint();
        }

        let mut save = false;
        let mut delete = false;
        let d = self.macro_draft.as_mut().unwrap();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(muted("Nome"));
                ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(240.0).char_limit(29));
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(if self.rec.on { "⏹ Parar gravação" } else { "⏺ Gravar teclado" }).on_hover_text("Grava as teclas digitadas nesta janela, com os tempos.").clicked() {
                    self.rec.on = !self.rec.on;
                    self.rec.last = ui.input(|i| i.time);
                    self.rec.mods = ui.input(|i| i.modifiers);
                }
                if ui.button("➕ Tecla").clicked() {
                    d.actions.push(Action { state: KeyState::Down, kind: CodeType::Normal, code: 4, delay: 0 });
                    d.actions.push(Action { state: KeyState::Up, kind: CodeType::Normal, code: 4, delay: 0 });
                }
                if ui.button("➕ Clique").clicked() {
                    d.actions.push(Action { state: KeyState::Down, kind: CodeType::Mouse, code: 1, delay: 0 });
                    d.actions.push(Action { state: KeyState::Up, kind: CodeType::Mouse, code: 1, delay: 0 });
                }
                if ui.button("🗑 Limpar").clicked() {
                    d.actions.clear();
                }
            });
            ui.separator();
            if d.actions.is_empty() {
                ui.label(muted("Nenhuma ação ainda. Use “Gravar teclado” para gravar as teclas com os tempos, ou “+ Tecla” / “+ Clique” para montar à mão."));
            }
            let mut remove = None;
            let mut swap = None;
            egui::ScrollArea::both().max_height(330.0).auto_shrink([false, true]).show(ui, |ui| {
                egui::Grid::new("acts").num_columns(6).spacing([8.0, 6.0]).show(ui, |ui| {
                    let n = d.actions.len();
                    for (i, a) in d.actions.iter_mut().enumerate() {
                        ui.label(muted(&format!("{}", i + 1)));
                        egui::ComboBox::from_id_salt(("st", i)).width(96.0).selected_text(match a.state {
                            KeyState::Down => "Pressionar",
                            KeyState::Up => "Soltar",
                            KeyState::None => "—",
                        }).show_ui(ui, |ui| {
                            ui.selectable_value(&mut a.state, KeyState::Down, "Pressionar");
                            ui.selectable_value(&mut a.state, KeyState::Up, "Soltar");
                        });
                        if a.kind == CodeType::Mouse {
                            let mut m = a.code;
                            egui::ComboBox::from_id_salt(("k", i)).width(150.0).selected_text(match m { 1 => "Mouse: esquerdo", 2 => "Mouse: direito", 4 => "Mouse: meio", 8 => "Mouse: voltar", _ => "Mouse: avançar" }).show_ui(ui, |ui| {
                                for (v, nme) in [(1u16, "Mouse: esquerdo"), (2, "Mouse: direito"), (4, "Mouse: meio"), (8, "Mouse: voltar"), (0x10, "Mouse: avançar")] {
                                    ui.selectable_value(&mut m, v, nme);
                                }
                            });
                            a.code = m;
                        } else {
                            let cur = key_name(a.kind, a.code);
                            egui::ComboBox::from_id_salt(("k", i)).width(150.0).selected_text(cur).show_ui(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                    for (nme, t, c) in KEYS.iter().filter(|(_, t, _)| *t != CodeType::Media) {
                                        if ui.selectable_label(a.kind == *t && a.code == *c, *nme).clicked() {
                                            a.kind = *t;
                                            a.code = *c;
                                        }
                                    }
                                });
                            });
                        }
                        ui.add(egui::DragValue::new(&mut a.delay).range(0..=65535).suffix(" ms")).on_hover_text("Espera depois desta ação");
                        ui.horizontal(|ui| {
                            if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
                                swap = Some((i, i - 1));
                            }
                            if ui.add_enabled(i + 1 < n, egui::Button::new("↓")).clicked() {
                                swap = Some((i, i + 1));
                            }
                            if ui.button("✕").clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.end_row();
                    }
                });
            });
            if let Some((a, b)) = swap {
                d.actions.swap(a, b);
            }
            if let Some(i) = remove {
                d.actions.remove(i);
            }
            let count = d.actions.len();
            let name_ok = !d.name.trim().is_empty() && d.name.len() < 30 && d.name.chars().all(|c| (c as u32) < 256);
            let dup = (0..16).filter(|s| *s != slot).any(|s| {
                let oo = OFF_MACROS + s * macros::MACRO_SIZE;
                Macro::decode(&self.edit.0[oo..oo + macros::MACRO_SIZE]).is_some_and(|m| m.name == d.name)
            });
            ui.separator();
            if count < 2 {
                ui.label(RichText::new("Uma macro precisa de pelo menos 2 ações (pressionar e soltar).").color(WARN).size(13.0));
            } else if count > 70 {
                ui.label(RichText::new("Máximo de 70 ações.").color(ACCENT).size(13.0));
            }
            if dup {
                ui.label(RichText::new("Já existe uma macro com esse nome.").color(WARN).size(13.0));
            }
            ui.horizontal(|ui| {
                let ok = (2..=70).contains(&count) && name_ok && !dup;
                if ui.add_enabled(ok, egui::Button::new(RichText::new("Guardar macro").strong()).fill(if ok { ACCENT } else { CARD_HI })).clicked() {
                    save = true;
                }
                if ui.button("🗑 Apagar macro").clicked() {
                    delete = true;
                }
                ui.label(muted(&format!("{count} / 70 ações")));
            });
        });
        if save {
            let d = self.macro_draft.as_ref().unwrap();
            match (Macro { name: d.name.trim().to_string(), actions: d.actions.clone() }).encode() {
                Ok(b) => {
                    self.edit.0[o..o + macros::MACRO_SIZE].copy_from_slice(&b);
                    self.say("Macro guardada. Clique em “Aplicar no mouse” para gravar.", false);
                }
                Err(e) => self.say(e.to_string(), true),
            }
        }
        if delete {
            self.confirm = Some(Confirm::DeleteMacro(slot));
        }
    }

    fn page_lighting(&mut self, ui: &mut egui::Ui) {
        ui.heading("Iluminação");
        let mut led = self.edit.dpi_led();
        let before = led;
        card(ui, |ui| {
            ui.label(title("Indicador de DPI"));
            ui.label(muted("A luz que mostra o estágio de DPI atual."));
            let mut effect = if led.enable == 0 { 0 } else { led.mode.clamp(1, 2) };
            let e0 = effect;
            segmented(ui, &mut effect, &[(0u8, "Desligado"), (1, "Fixo"), (2, "Pulsando")]);
            if effect != e0 {
                if effect == 0 {
                    led.enable = 0;
                } else {
                    led.enable = 1;
                    led.mode = effect;
                }
            }
            if effect == 1 {
                let mut idx = bright_index(led.brightness) as f64 + 1.0;
                if ui.add(egui::Slider::new(&mut idx, 1.0..=10.0).step_by(1.0).fixed_decimals(0).text("Brilho")).changed() {
                    led.brightness = BRIGHT_DPI[idx as usize - 1];
                }
            }
            if effect == 2 {
                let mut sp = led.breath_speed.clamp(1, 5) as f64;
                if ui.add(egui::Slider::new(&mut sp, 1.0..=5.0).step_by(1.0).fixed_decimals(0).text("Velocidade")).changed() {
                    led.breath_speed = sp as u8;
                }
            }
        });
        if led != before {
            self.edit.set_dpi_led(led);
        }

        let mut bar = self.edit.led_bar();
        let before = bar;
        card(ui, |ui| {
            ui.label(title("Iluminação do mouse"));
            let mode = if bar.enable == 0 { 0 } else { bar.mode.min(6) } as usize;
            let mut m = mode;
            egui::ComboBox::from_id_salt("ledmode").width(260.0).selected_text(LED_MODES[mode]).show_ui(ui, |ui| {
                for (i, n) in LED_MODES.iter().enumerate() {
                    ui.selectable_value(&mut m, i, *n);
                }
            });
            if m != mode {
                bar.mode = m as u8;
                bar.enable = (m > 0) as u8;
            }
            let (has_bright, has_speed, has_color) = match m {
                0 => (false, false, false),
                1 | 4 | 5 => (true, true, false),
                2 => (true, true, true),
                3 => (true, false, true),
                _ => (true, false, false),
            };
            if has_color {
                ui.horizontal(|ui| {
                    ui.label("Cor");
                    ui.color_edit_button_srgb(&mut bar.rgb);
                    for c in [[255, 0, 0], [255, 128, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [160, 0, 255], [255, 255, 255]] {
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                        ui.painter().rect_filled(r, 11.0, Color32::from_rgb(c[0], c[1], c[2]));
                        if resp.clicked() {
                            bar.rgb = c;
                        }
                    }
                });
            }
            if has_bright {
                let mut v = bar.brightness.min(9) as f64 + 1.0;
                if ui.add(egui::Slider::new(&mut v, 1.0..=10.0).step_by(1.0).fixed_decimals(0).text("Brilho")).changed() {
                    bar.brightness = v as u8 - 1;
                }
            }
            if has_speed {
                let mut v = bar.speed.min(9) as f64 + 1.0;
                if ui.add(egui::Slider::new(&mut v, 1.0..=10.0).step_by(1.0).fixed_decimals(0).text("Velocidade")).changed() {
                    bar.speed = v as u8 - 1;
                }
            }
        });
        if bar != before {
            self.edit.set_led_bar(bar);
        }

        card(ui, |ui| {
            ui.label(title("Economia de energia da luz"));
            let mut t = self.edit.get(Field::AllLedOffTime);
            ui.horizontal(|ui| {
                ui.label("Apagar a luz depois de");
                egui::ComboBox::from_id_salt("ledoff").selected_text(IDLE_LED.iter().find(|(v, _)| *v == t).map(|(_, n)| n.to_string()).unwrap_or(format!("{} (personalizado)", t as u32 * 10))).show_ui(ui, |ui| {
                    for (v, n) in IDLE_LED {
                        ui.selectable_value(&mut t, v, n);
                    }
                });
                ui.label("sem mexer o mouse");
            });
            if t != self.edit.get(Field::AllLedOffTime) {
                self.edit.set(Field::AllLedOffTime, t);
            }
            let mut mv = self.edit.get(Field::MoveOffLed) != 0;
            if ui.checkbox(&mut mv, "Apagar a luz enquanto o mouse se move").changed() {
                self.edit.set(Field::MoveOffLed, mv as u8);
            }
        });
    }

    fn page_sensor(&mut self, ui: &mut egui::Ui) {
        ui.heading("Desempenho");
        card(ui, |ui| {
            ui.label(title("Taxa de polling"));
            ui.label(muted("Quantas vezes por segundo o mouse informa a posição. Mais alto = mais responsivo e mais consumo."));
            let mut rate = self.edit.get(Field::ReportRate);
            let mut items = vec![(8u8, "125 Hz"), (4, "250 Hz"), (2, "500 Hz"), (1, "1000 Hz")];
            if self.adv_rates || rate == 0x10 || rate == 0x20 {
                items.push((0x10, "2000 Hz"));
                items.push((0x20, "4000 Hz"));
            }
            if segmented(ui, &mut rate, &items) {
                self.edit.set(Field::ReportRate, rate);
            }
            ui.checkbox(&mut self.adv_rates, "Mostrar 2000 e 4000 Hz (só funcionam se o seu modelo/dongle suportar)");
            ui.horizontal(|ui| {
                if ui.button("⏱ Testar a taxa real").on_hover_text("Mede quantos relatórios por segundo o mouse realmente envia").clicked() {
                    self.page = Page::PollTest;
                }
                ui.label(muted("Depois de aplicar uma taxa, confirme aqui se o mouse a está usando de verdade."));
            });
        });
        card(ui, |ui| {
            ui.label(title("Botões"));
            let mut d = self.edit.get(Field::KeyDebounce) as i32;
            if ui.add(egui::Slider::new(&mut d, 0..=20).suffix(" ms").text("Debounce")).changed() {
                self.edit.set(Field::KeyDebounce, d as u8);
            }
            ui.label(RichText::new("Atenção: valores menores deixam o clique mais rápido, mas podem causar clique duplo. Se acontecer, aumente até parar.").color(WARN).size(13.0));
        });
        card(ui, |ui| {
            ui.label(title("Sensor"));
            let mode = self.edit.get(Field::SensorPowerSaving);
            let mut m = mode;
            ui.horizontal(|ui| {
                ui.label("Modo");
                if mode == SENSOR_MODE_CORDED {
                    ui.label("Com fio (definido pelo mouse)");
                } else {
                    segmented(ui, &mut m, &[(SENSOR_MODE_LP, "Baixo consumo"), (SENSOR_MODE_HP, "Alto desempenho")]);
                }
            });
            if m != mode {
                self.edit.set(Field::SensorPowerSaving, m);
            }
            let mut lod = self.edit.get(Field::SilenceHeight);
            ui.horizontal(|ui| {
                ui.label("Altura de descolagem (LOD)");
                segmented(ui, &mut lod, &[(1u8, "1 mm"), (2, "2 mm")]);
            });
            if lod != self.edit.get(Field::SilenceHeight) {
                self.edit.set(Field::SilenceHeight, lod);
            }
            for (field, label, tip) in [
                (Field::LinearCorrection, "Angle snapping", "Endireita movimentos quase retos."),
                (Field::Ripple, "Ripple control", "Suaviza o rastreamento em superfícies com textura."),
            ] {
                let mut on = self.edit.get(field) != 0;
                if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
                    self.edit.set(field, on as u8);
                }
            }
            let mut peak = self.edit.get(Field::SensorCustomSleep) != 0;
            if ui.checkbox(&mut peak, "Desempenho máximo por um tempo").on_hover_text("O sensor fica em desempenho máximo (LED mais forte) pelo tempo escolhido depois de mexer.").changed() {
                self.edit.set(Field::SensorCustomSleep, peak as u8);
            }
            if peak {
                let mut t = self.edit.get(Field::SensorSleepTime);
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    egui::ComboBox::from_id_salt("peak").selected_text(PEAK_TIME.iter().find(|(v, _)| *v == t).map(|(_, n)| n.to_string()).unwrap_or(format!("{} s", t as u32 * 10))).show_ui(ui, |ui| {
                        for (v, n) in PEAK_TIME {
                            ui.selectable_value(&mut t, v, n);
                        }
                    });
                });
                if t != self.edit.get(Field::SensorSleepTime) {
                    self.edit.set(Field::SensorSleepTime, t);
                }
            }
        });
    }

    fn page_backup(&mut self, ui: &mut egui::Ui) {
        ui.heading("Backup e restauração");
        card(ui, |ui| {
            ui.label(title("Arquivo de backup"));
            ui.label(muted("Guarda toda a configuração do mouse (DPI, botões, macros, luzes) em um arquivo."));
            ui.horizontal(|ui| {
                if ui.button("💾 Salvar backup…").clicked() && self.dialog.is_none() {
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(rfd::FileDialog::new().set_file_name("m815-backup.bin").add_filter("Backup M815", &["bin"]).save_file());
                    });
                    self.dialog = Some(Dialog::SaveBackup(rx));
                }
                if ui.button("📂 Restaurar de um arquivo…").clicked() && self.dialog.is_none() {
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(rfd::FileDialog::new().add_filter("Backup M815", &["bin"]).pick_file());
                    });
                    self.dialog = Some(Dialog::OpenBackup(rx));
                }
            });
            ui.label(muted(&format!("Antes de cada gravação o app salva um backup automático em {}", worker::backup_dir().display())));
            if ui.button("Abrir pasta de backups").clicked() {
                let _ = std::fs::create_dir_all(worker::backup_dir());
                let _ = std::process::Command::new("explorer").arg(worker::backup_dir()).spawn();
            }
        });
        card(ui, |ui| {
            ui.label(title("Perfil"));
            if let Link::Connected { profile, .. } = &self.link {
                let mut p = *profile;
                ui.horizontal(|ui| {
                    ui.label("Perfil ativo no mouse");
                    if segmented(ui, &mut p, &[(0u8, "1"), (1, "2"), (2, "3"), (3, "4")]) {
                        self.send(Job::SetProfile(p));
                    }
                });
                ui.label(muted("Nem todos os mouses trocam de perfil por software; se o seu não responder, use o botão do mouse."));
            }
        });
        card(ui, |ui| {
            ui.label(title("Restaurar padrões de fábrica"));
            ui.label(muted("Apaga todas as configurações e macros do mouse. Um backup é salvo antes."));
            if ui.add(egui::Button::new(RichText::new("Apagar configurações…").color(Color32::WHITE)).fill(ACCENT.gamma_multiply(0.8))).clicked() {
                self.confirm = Some(Confirm::Reset);
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut done = None;
        let mut toast_msg: Option<(String, bool)> = None;
        match &self.dialog {
            Some(Dialog::ExportBattery(rx)) => {
                if let Ok(p) = rx.try_recv() {
                    if let Some(p) = p {
                        toast_msg = Some(match std::fs::copy(usage::battery_log_path(), &p) {
                            Ok(_) => (format!("Registro de bateria exportado para {}", p.display()), false),
                            Err(e) => (format!("Não consegui exportar (ainda não há registros?): {e}"), true),
                        });
                    }
                    done = Some(None);
                }
            }
            Some(Dialog::SaveBackup(rx)) => {
                if let Ok(p) = rx.try_recv() {
                    done = Some(p.map(|p| Job::Backup(p)));
                }
            }
            Some(Dialog::OpenBackup(rx)) => {
                if let Ok(p) = rx.try_recv() {
                    match p {
                        Some(p) => match std::fs::read(&p) {
                            Ok(b) => {
                                self.confirm = Some(Confirm::Restore(b, p.display().to_string()));
                                done = Some(None);
                            }
                            Err(e) => {
                                self.say(format!("Não consegui ler o arquivo: {e}"), true);
                                done = Some(None);
                            }
                        },
                        None => done = Some(None),
                    }
                }
            }
            None => {}
        }
        if let Some((m, e)) = toast_msg {
            self.say(m, e);
        }
        if let Some(job) = done {
            self.dialog = None;
            if let Some(j) = job {
                self.busy = true;
                self.send(j);
            }
        }

        let mut action: Option<bool> = None;
        if let Some(c) = &self.confirm {
            let (head, body) = match c {
                Confirm::Reset => ("Apagar as configurações do mouse?", "Todas as configurações e macros voltam ao padrão de fábrica. Um backup será salvo antes.".to_string()),
                Confirm::Restore(b, p) => ("Restaurar este backup?", format!("{p}\n({} bytes) vai substituir a configuração atual do mouse. Um backup da configuração atual será salvo antes.", b.len())),
                Confirm::DeleteMacro(s) => ("Apagar a macro?", format!("A macro {} será apagada (só vai para o mouse quando você clicar em Aplicar).", s + 1)),
            };
            egui::Window::new(head).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.label(body);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Confirmar").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                        action = Some(true);
                    }
                    if ui.button("Cancelar").clicked() {
                        action = Some(false);
                    }
                });
            });
        }
        if let Some(yes) = action {
            let c = self.confirm.take();
            if yes {
                match c {
                    Some(Confirm::Reset) => {
                        self.busy = true;
                        self.send(Job::Reset);
                    }
                    Some(Confirm::Restore(b, _)) => {
                        self.busy = true;
                        self.send(Job::Restore(b));
                    }
                    Some(Confirm::DeleteMacro(s)) => {
                        let o = OFF_MACROS + s * macros::MACRO_SIZE;
                        self.edit.0[o..o + macros::MACRO_SIZE].fill(0xFF);
                        self.macro_draft = None;
                    }
                    None => {}
                }
            }
        }
    }

    fn toast_ui(&mut self, ctx: &egui::Context) {
        if let Some(t) = &self.toast {
            egui::Area::new(egui::Id::new("toast")).anchor(egui::Align2::RIGHT_BOTTOM, [-18.0, -18.0]).show(ctx, |ui| {
                egui::Frame::none()
                    .fill(if t.error { Color32::from_rgb(0x4A, 0x1E, 0x21) } else { Color32::from_rgb(0x1E, 0x3A, 0x2A) })
                    .stroke(egui::Stroke::new(1.0, if t.error { ACCENT } else { GOOD }))
                    .rounding(egui::Rounding::same(10.0))
                    .inner_margin(egui::Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.label(&t.text);
                    });
            });
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.h.tx.send(Job::Shutdown);
        std::thread::sleep(Duration::from_millis(150));
    }
}

impl App {
    fn frame(&mut self, ctx: &egui::Context) {
        if !self.centered {
            self.centered = true;
            if let Some(cmd) = egui::ViewportCommand::center_on_screen(ctx) {
                ctx.send_viewport_cmd(cmd);
            }
        }
        self.poll();
        self.refresh_devices(ctx);
        if let Some(m) = page_mouse(self.page) {
            self.active = m;
        }
        self.x11_pump();
        // bytes diferentes sem nenhuma mudanca real (ex.: valor padrao escrito sobre bloco invalido): descarta
        if self.have_data && self.loaded.0[..self.end] != self.edit.0[..self.end] && self.pending().is_empty() {
            let end = self.end;
            self.edit.0[..end].copy_from_slice(&self.loaded.0[..end]);
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.apply();
        }
        self.top_bar(ctx);
        self.nav(ctx);
        egui::CentralPanel::default().frame(egui::Frame::none().fill(PANEL).inner_margin(egui::Margin::same(20.0))).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1000.0));
                // bateria (por Bluetooth) e teste de polling funcionam mesmo sem o mouse configuravel conectado
                if matches!(self.page, Page::Start | Page::Battery | Page::PollTest | Page::X11 | Page::X11Dpi) {
                    match self.page {
                        Page::Battery => self.page_battery(ui),
                        Page::Start => self.page_start(ui),
                        Page::X11 => self.page_x11(ui),
                        Page::X11Dpi => self.page_x11_dpi(ui),
                        _ => self.page_poll(ui),
                    }
                    return;
                }
                if !self.connected() {
                    self.offline_page(ui);
                    return;
                }
                if self.mouse_missing() {
                    egui::Frame::none()
                        .fill(WARN.gamma_multiply(0.14))
                        .stroke(egui::Stroke::new(1.0, WARN.gamma_multiply(0.7)))
                        .rounding(egui::Rounding::same(10.0))
                        .inner_margin(egui::Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("O dongle está conectado, mas o mouse não está ligado a ele.").strong().color(WARN));
                            ui.label("Ligue o mouse no modo 2.4G (ou conecte o cabo USB). Você pode olhar as configurações, mas elas são as guardadas no dongle e não dá para gravar agora. No Bluetooth o mouse só informa a bateria.");
                        });
                    ui.add_space(8.0);
                }
                ui.add_enabled_ui(!self.busy, |ui| match self.page {
                    Page::Home => self.page_home(ui),
                    Page::Dpi => self.page_dpi(ui),
                    Page::Buttons => self.page_buttons(ui),
                    Page::Macros => self.page_macros(ui),
                    Page::Lighting => self.page_lighting(ui),
                    Page::Sensor => self.page_sensor(ui),
                    Page::Backup => self.page_backup(ui),
                    Page::Start | Page::PollTest | Page::Battery | Page::X11 | Page::X11Dpi => {}
                });
            });
        });
        self.dialogs(ctx);
        self.toast_ui(ctx);
    }
}


// ---------------------------------------------------------------------------------------------
// Paginas "Bateria" e "Teste de polling" (funcionam mesmo sem o mouse configuravel conectado)
// ---------------------------------------------------------------------------------------------

struct PollRun {
    started: Instant,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx: Receiver<m815_rs::pollrate::capture::Msg>,
    names: std::collections::HashMap<isize, String>,
    samples: std::collections::HashMap<isize, Vec<u64>>,
}

struct PollResult {
    handle: isize,
    name: String,
    count: usize,
    stats: Option<m815_rs::pollrate::Stats>,
}

const POLL_SECS: u64 = 6;

fn hm(ts: u64) -> String {
    usage::fmt_local(ts).get(11..16).unwrap_or("").to_string()
}

fn dm(ts: u64) -> String {
    usage::fmt_local(ts).get(5..10).map(|s| format!("{}/{}", &s[3..5], &s[0..2])).unwrap_or_default()
}

fn likely_mouse_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.contains("VID_3554") || n.contains("VID&0225A7") || n.contains("VID_25A7")
}

/// Grafico de linha simples (nivel de bateria x tempo).
fn battery_chart(ui: &mut egui::Ui, pts: &[(u64, u8)], t0: u64, t1: u64) {
    let (resp, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 190.0), egui::Sense::hover());
    let r = resp.rect;
    painter.rect_filled(r, 8.0, BG);
    let plot = egui::Rect::from_min_max(r.min + egui::vec2(38.0, 10.0), r.max - egui::vec2(12.0, 24.0));
    for p in [0, 25, 50, 75, 100] {
        let y = plot.bottom() - plot.height() * p as f32 / 100.0;
        painter.line_segment([egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)], egui::Stroke::new(1.0, Color32::from_rgb(0x2E, 0x33, 0x3D)));
        painter.text(egui::pos2(r.left() + 6.0, y), egui::Align2::LEFT_CENTER, format!("{p}%"), egui::FontId::proportional(11.0), MUTED);
    }
    let span = (t1.saturating_sub(t0)).max(1) as f32;
    for k in 0..=4 {
        let ts = t0 + (span as u64) * k / 4;
        let x = plot.left() + plot.width() * k as f32 / 4.0;
        painter.text(egui::pos2(x, r.bottom() - 4.0), egui::Align2::CENTER_BOTTOM, format!("{} {}", dm(ts), hm(ts)), egui::FontId::proportional(11.0), MUTED);
    }
    let xy = |ts: u64, lv: u8| egui::pos2(plot.left() + plot.width() * (ts.saturating_sub(t0)) as f32 / span, plot.bottom() - plot.height() * lv as f32 / 100.0);
    let line: Vec<egui::Pos2> = pts.iter().filter(|(t, _)| *t >= t0 && *t <= t1).map(|(t, l)| xy(*t, *l)).collect();
    if line.len() >= 2 {
        painter.add(egui::Shape::line(line.clone(), egui::Stroke::new(2.0, ACCENT)));
    }
    for p in &line {
        painter.circle_filled(*p, 2.0, ACCENT);
    }
    if line.is_empty() {
        painter.text(plot.center(), egui::Align2::CENTER_CENTER, "Sem registros neste período", egui::FontId::proportional(14.0), MUTED);
    }
}

fn histogram_chart(ui: &mut egui::Ui, hist: &[u32], expected_ms: Option<f64>) {
    let (resp, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 130.0), egui::Sense::hover());
    let r = resp.rect;
    painter.rect_filled(r, 8.0, BG);
    let plot = egui::Rect::from_min_max(r.min + egui::vec2(10.0, 8.0), r.max - egui::vec2(10.0, 22.0));
    let max = hist.iter().copied().max().unwrap_or(1).max(1) as f32;
    let bw = plot.width() / hist.len() as f32;
    for (i, c) in hist.iter().enumerate() {
        if *c == 0 {
            continue;
        }
        let h = plot.height() * *c as f32 / max;
        let x = plot.left() + bw * i as f32;
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x + 1.0, plot.bottom() - h), egui::pos2(x + bw - 1.0, plot.bottom())), 2.0, ACCENT);
    }
    for ms in [0.0, 2.5, 5.0, 7.5, 10.0] {
        let x = plot.left() + plot.width() * (ms / 10.0) as f32;
        painter.text(egui::pos2(x, r.bottom() - 4.0), egui::Align2::CENTER_BOTTOM, format!("{ms} ms"), egui::FontId::proportional(11.0), MUTED);
    }
    if let Some(ms) = expected_ms {
        let x = plot.left() + plot.width() * (ms / 10.0).min(1.0) as f32;
        painter.line_segment([egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())], egui::Stroke::new(1.5, GOOD));
    }
}

impl App {
    // ---------------------------------- Bateria ----------------------------------

    fn refresh_battery_cache(&mut self) {
        if self.batt_loaded.map_or(true, |t| t.elapsed() > Duration::from_secs(5)) {
            self.batt_samples = usage::read_battery_log();
            self.usage_events = usage::read_usage_log(40);
            self.batt_loaded = Some(Instant::now());
        }
    }

    /// Atualiza a lista de mouses (M815 e X11) a cada 2 s.
    fn refresh_devices(&mut self, ctx: &egui::Context) {
        if self.devs_at.map_or(true, |t| t.elapsed() >= Duration::from_secs(2)) {
            if let Ok(api) = hidapi::HidApi::new() {
                self.devs = m815_rs::x11::scan(&api);
            }
            self.devs_at = Some(Instant::now());
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    /// Um item por modelo, com todas as conexoes ativas dele (cabo, dongle, Bluetooth).
    fn hub_mice(&self) -> Vec<HubMouse> {
        let mut v: Vec<HubMouse> = vec![];
        for r in &self.devs {
            let target = if r.vid == m815_rs::x11::VID { Page::X11 } else { Page::Home };
            match v.iter_mut().find(|m| m.name == r.model) {
                Some(m) => m.conns.push(r.link),
                None => v.push(HubMouse { name: r.model, conns: vec![r.link], target, battery: None }),
            }
        }
        if matches!(self.link, Link::Connected { conn: Conn::Demo, .. }) && !v.iter().any(|m| m.name == "Redragon M815") {
            v.push(HubMouse { name: "Redragon M815", conns: vec!["modo demonstração"], target: Page::Home, battery: None });
        }
        if let (Some(m), Some(b)) = (v.iter_mut().find(|m| m.name == "Attack Shark X11"), self.x11_battery()) {
            m.battery = Some(b.percent);
        }
        let level = self.battery.as_ref().map(|b| b.level);
        match (v.iter_mut().find(|m| m.name == "Redragon M815"), &self.ble) {
            (Some(m), Some((_, l))) => {
                m.conns.push("Bluetooth");
                m.battery = level.or(Some(*l));
            }
            (Some(m), None) => m.battery = level,
            (None, Some((_, l))) => v.push(HubMouse { name: "Redragon M815", conns: vec!["Bluetooth (só bateria)"], target: Page::Battery, battery: Some(*l) }),
            (None, None) => {}
        }
        v
    }

    fn page_start(&mut self, ui: &mut egui::Ui) {
        ui.heading("Início");
        let mice = self.hub_mice();
        if mice.is_empty() {
            card(ui, |ui| {
                ui.label(RichText::new("Nenhum mouse conectado").size(20.0).strong());
                ui.label(muted("Conecte o Redragon M815 ou o Attack Shark X11 por cabo USB ou pelo dongle 2.4G. O app procura sozinho e o mouse aparece aqui."));
                ui.add_space(6.0);
                if ui.button("🔄 Procurar novamente").clicked() {
                    self.devs_at = None;
                    self.send(Job::Rescan);
                }
            });
            return;
        }
        ui.label(muted("Mouses conectados agora. Clique em um para abrir a configuração dele."));
        ui.add_space(8.0);
        for m in mice {
            let open = click_card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("🖱").size(36.0));
                    ui.vertical(|ui| {
                        ui.label(title(m.name));
                        ui.horizontal(|ui| {
                            for c in &m.conns {
                                pill(ui, &format!("● {c}"), GOOD);
                            }
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Configurar  ›").color(ACCENT).strong());
                        if let Some(l) = m.battery {
                            pill(ui, &format!("🔋 {l}%"), if l <= 15 { ACCENT } else if l <= 30 { WARN } else { GOOD });
                        }
                    });
                });
            });
            if open {
                self.page = m.target;
            }
            ui.add_space(8.0);
        }
        ui.add_space(4.0);
        ui.label(muted("Por Bluetooth o mouse só informa a bateria. Para configurar, use o cabo ou o dongle."));
    }

    /// Liga/desliga a releitura e consome as leituras novas: se nao ha edicao pendente, a tela segue o mouse.
    fn x11_pump(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.x11_want.store(matches!(self.page, Page::X11 | Page::X11Dpi) && self.x11_present(), Relaxed);
        while let Ok(b) = self.x11_batt_rx.try_recv() {
            self.x11_batt = Some((b, Instant::now()));
        }
        while let Ok(r) = self.x11_rd.try_recv() {
            match r {
                Ok(st) => {
                    self.x11_err = None;
                    self.x11_read_at = Some(Instant::now());
                    let dirty = self.x11_dirty();
                    if self.x11_state.as_ref() != Some(&st) {
                        if dirty {
                            self.x11_ext = true;
                        } else {
                            self.x11_edit = Some(X11Edit::from_state(&st));
                            self.x11_ext = false;
                        }
                        self.x11_state = Some(st);
                    } else if self.x11_edit.is_none() {
                        self.x11_edit = Some(X11Edit::from_state(&st));
                    }
                }
                Err(e) => self.x11_err = Some(e),
            }
        }
    }

    fn x11_dirty(&self) -> bool {
        match (&self.x11_state, &self.x11_edit) {
            (Some(st), Some(e)) => *e != X11Edit::from_state(st),
            _ => false,
        }
    }

    /// Cabecalho comum das paginas do X11: resultado da gravacao, conexao, erros. Devolve o estado lido e a edicao atual.
    fn x11_head(&mut self, ui: &mut egui::Ui, heading: &str) -> Option<(m815_rs::x11::State, X11Edit)> {
        ui.heading(heading);
        if let Some(rx) = &self.x11_rx {
            match rx.try_recv() {
                Ok(Ok(m)) => {
                    self.x11_rx = None;
                    self.x11_force.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.say(m, false);
                }
                Ok(Err(e)) => {
                    self.x11_rx = None;
                    self.say(e, true);
                }
                Err(_) => ui.ctx().request_repaint_after(Duration::from_millis(150)),
            }
        }
        ui.horizontal(|ui| {
            match self.devs.iter().find(|r| r.vid == m815_rs::x11::VID) {
                Some(r) => pill(ui, &format!("● conectado via {}", r.link), GOOD),
                None => pill(ui, "○ X11 não encontrado (cabo ou dongle)", WARN),
            };
            if let Some(t) = self.x11_read_at {
                ui.label(muted(&format!("lido do mouse há {} s", t.elapsed().as_secs())));
            }
            if ui.button("🔄 Reler agora").clicked() {
                self.x11_force.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if let Some(e) = &self.x11_err {
            ui.label(RichText::new(format!("Não consegui ler o mouse: {e}")).color(WARN));
            ui.label(muted("No dongle o mouse dorme quando parado: mova-o. O app tenta de novo sozinho."));
        }
        if !self.x11_present() {
            return None;
        }
        let (Some(state), Some(edit)) = (self.x11_state.clone(), self.x11_edit.clone()) else {
            ui.add_space(8.0);
            ui.label("Lendo o mouse…");
            return None;
        };
        if self.x11_ext {
            ui.add_space(4.0);
            ui.label(RichText::new("O mouse mudou enquanto você editava (talvez pelo app oficial). Descarte para ver o valor atual.").color(WARN));
        }
        ui.add_space(8.0);
        Some((state, edit))
    }

    /// Rodape comum: guarda a edicao e mostra Aplicar/Descartar quando ha mudancas.
    fn x11_foot(&mut self, ui: &mut egui::Ui, state: &m815_rs::x11::State, edit: X11Edit) {
        let busy = self.x11_rx.is_some();
        self.x11_edit = Some(edit.clone());
        let dirty = edit != X11Edit::from_state(state);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(dirty && !busy, egui::Button::new(RichText::new("✔ Aplicar no mouse").strong().color(Color32::WHITE)).fill(ACCENT)).clicked() {
                let (old, new) = (state.clone(), edit.clone());
                self.x11_job(move || {
                    m815_rs::x11::X11::open()?.apply(&old, Some(new.polling), &new.cfg, new.current)?;
                    Ok("X11 atualizado".to_string())
                });
            }
            if ui.add_enabled(dirty && !busy, egui::Button::new("Descartar")).clicked() {
                self.x11_edit = Some(X11Edit::from_state(state));
                self.x11_ext = false;
            }
            if dirty {
                ui.label(muted("Há alterações ainda não gravadas no mouse."));
            }
        });
    }

    fn page_x11(&mut self, ui: &mut egui::Ui) {
        let Some((state, mut edit)) = self.x11_head(ui, "Attack Shark X11 · Visão geral") else { return };
        ui.label(muted("Esta tela mostra o que está gravado no mouse e se atualiza sozinha. O app oficial da Attack Shark não lê o mouse: ele mostra o perfil dele e sobrescreve o mouse quando você aplica lá."));
        ui.add_space(8.0);
        let busy = self.x11_rx.is_some();
        card(ui, |ui| {
            ui.label(title("Bateria"));
            match self.x11_battery() {
                Some(b) => {
                    ui.label(RichText::new(format!("{}%", b.percent)).size(40.0).strong().color(if b.percent <= 15 { ACCENT } else if b.percent <= 30 { WARN } else { GOOD }));
                    ui.add(egui::ProgressBar::new(b.percent as f32 / 100.0).desired_height(10.0));
                    ui.label(muted(&format!("estado informado pelo mouse: {}{}", b.state, if b.state == 2 { " (cabo ligado)" } else { "" })));
                }
                None => {
                    ui.label("—");
                    ui.label(muted("Sem leitura agora (o mouse pode estar dormindo: mova-o)."));
                }
            }
        });
        ui.add_space(8.0);
        ui.add_enabled_ui(!busy, |ui| {
            card(ui, |ui| {
                ui.label(title("Taxa de polling"));
                let items: [(u16, &str); 4] = [(125, "125 Hz"), (250, "250 Hz"), (500, "500 Hz"), (1000, "1000 Hz")];
                segmented(ui, &mut edit.polling, &items);
            });
            ui.add_space(8.0);
            card(ui, |ui| {
                ui.label(title("Opções"));
                ui.checkbox(&mut edit.cfg.line_correction, "Correção de linha");
            });
        });
        self.x11_foot(ui, &state, edit);
    }

    fn page_x11_dpi(&mut self, ui: &mut egui::Ui) {
        use m815_rs::x11 as x;
        let Some((state, mut edit)) = self.x11_head(ui, "DPI") else { return };
        let busy = self.x11_rx.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            card(ui, |ui| {
                ui.label(title("Quantidade de estágios"));
                ui.label(muted("Quantos níveis de DPI o botão de DPI percorre."));
                let items: Vec<(u8, String)> = (1..=x::STAGES as u8).map(|n| (n, n.to_string())).collect();
                let items: Vec<(u8, &str)> = items.iter().map(|(n, s)| (*n, s.as_str())).collect();
                if segmented(ui, &mut edit.cfg.stage_count, &items) && edit.current >= edit.cfg.stage_count {
                    edit.current = 0;
                }
            });
            for i in 0..edit.cfg.stage_count as usize {
                let mut value = edit.cfg.stages[i].dpi as u32;
                let mut changed = false;
                let mut color = edit.cfg.stages[i].color;
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Estágio {}", i + 1)).strong().size(16.0));
                        if edit.current as usize == i {
                            pill(ui, "em uso", GOOD);
                        } else if ui.small_button("Usar este").on_hover_text("Define este como o estágio atual do mouse").clicked() {
                            edit.current = i as u8;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.color_edit_button_srgb(&mut color).on_hover_text("Cor do LED neste estágio");
                            ui.label(muted("Cor"));
                        });
                    });
                    ui.horizontal(|ui| {
                        let mut v = value as f64;
                        let s = egui::Slider::new(&mut v, 50.0..=x::MAX_DPI as f64).logarithmic(true).show_value(false);
                        if ui.add_sized([ui.available_width() - 150.0, 24.0], s).changed() {
                            value = v as u32;
                            changed = true;
                        }
                        let mut dv = value;
                        if ui.add(egui::DragValue::new(&mut dv).range(50..=x::MAX_DPI as u32).speed(10)).changed() {
                            value = dv;
                            changed = true;
                        }
                        ui.label(muted("DPI"));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for p in [400u32, 800, 1200, 1600, 2400, 3200, 4000, 6400] {
                            if ui.add(egui::Button::new(RichText::new(p.to_string()).size(13.0)).min_size(egui::vec2(46.0, 24.0))).clicked() {
                                value = p;
                                changed = true;
                            }
                        }
                    });
                    if value > x::MAX_LOW_DPI as u32 {
                        ui.label(RichText::new("Acima de 10000 DPI o sensor trabalha em passos de 100.").color(WARN).size(13.0));
                    }
                });
                if changed {
                    edit.cfg.stages[i].dpi = x::snap_dpi(value.min(u16::MAX as u32) as u16);
                }
                edit.cfg.stages[i].color = color;
            }
        });
        self.x11_foot(ui, &state, edit);
    }

    /// Roda uma gravacao no X11 fora da thread da interface e devolve a mensagem para o aviso.
    fn x11_job(&mut self, job: impl FnOnce() -> anyhow::Result<String> + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job().map_err(|e| format!("{e:#}")));
        });
        self.x11_rx = Some(rx);
    }

    fn page_battery(&mut self, ui: &mut egui::Ui) {
        ui.heading("Bateria");
        self.refresh_battery_cache();
        ui.ctx().request_repaint_after(Duration::from_secs(5));

        card(ui, |ui| {
            ui.label(title("Agora"));
            let live: Option<(u8, bool, u16, &str)> = match (&self.battery, &self.ble, &self.link) {
                (Some(b), _, Link::Connected { conn: Conn::Usb { pid }, .. }) => Some((b.level, b.charging, b.millivolts, if *pid == 0xF5D5 { "dongle 2.4G" } else { "cabo USB" })),
                (Some(b), _, Link::Connected { conn: Conn::Demo, .. }) => Some((b.level, b.charging, b.millivolts, "mouse simulado")),
                (_, Some((_, l)), _) => Some((*l, false, 0, "Bluetooth")),
                _ => None,
            };
            match live {
                Some((level, charging, mv, src)) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{level}%")).size(40.0).strong().color(if level <= 15 { ACCENT } else if level <= 30 { WARN } else { GOOD }));
                        ui.vertical(|ui| {
                            ui.label(format!("via {src}{}", if charging { " · carregando" } else { "" }));
                            if mv > 0 {
                                ui.label(muted(&format!("{mv} mV")));
                            }
                        });
                    });
                }
                None => {
                    ui.label("Sem leitura de bateria agora.");
                    ui.label(muted("Por Bluetooth a bateria aparece sozinha quando o mouse está conectado. Por dongle/cabo, o mouse precisa estar acordado (mova-o)."));
                }
            }
        });

        let cycles = usage::cycles(&self.batt_samples);
        card(ui, |ui| {
            ui.label(title("Quanto tempo a bateria dura"));
            match cycles.last() {
                None => {
                    ui.label("Ainda não há registros. O app anota o nível a cada mudança (e a cada 5 min) enquanto estiver aberto; pode minimizar a janela.");
                }
                Some(c) => {
                    egui::Grid::new("cycle").num_columns(2).spacing([20.0, 6.0]).show(ui, |ui| {
                        ui.label(muted("Ciclo atual começou"));
                        ui.label(format!("{} com {}%", usage::fmt_local(c.start_ts), c.start_level));
                        ui.end_row();
                        ui.label(muted("Último registro"));
                        ui.label(format!("{} com {}%", usage::fmt_local(c.end_ts), c.end_level));
                        ui.end_row();
                        ui.label(muted("Tempo medido"));
                        ui.label(RichText::new(usage::fmt_duration(c.duration())).strong());
                        ui.end_row();
                        ui.label(muted("Queda"));
                        ui.label(format!("{} pontos percentuais", c.drop()));
                        ui.end_row();
                        match c.rate_per_hour() {
                            Some(r) => {
                                ui.label(muted("Consumo médio"));
                                ui.label(format!("{r:.2} % por hora"));
                                ui.end_row();
                                ui.label(muted("Duração total estimada (de 100% a 0%)"));
                                ui.label(RichText::new(usage::fmt_duration(c.projected_total_secs().unwrap_or(0))).strong());
                                ui.end_row();
                                ui.label(muted("Restante estimado"));
                                ui.label(usage::fmt_duration(c.projected_remaining_secs().unwrap_or(0)));
                                ui.end_row();
                            }
                            None => {
                                ui.label(muted("Estimativa"));
                                ui.label("coletando… precisa de pelo menos 10 min e 1% de queda");
                                ui.end_row();
                            }
                        }
                    });
                    if cycles.len() > 1 {
                        ui.separator();
                        ui.label(RichText::new("Ciclos anteriores").strong());
                        for c in cycles.iter().rev().skip(1).take(6) {
                            ui.label(format!(
                                "{} -> {}:  {}% -> {}%  em {}{}",
                                usage::fmt_local(c.start_ts), hm(c.end_ts), c.start_level, c.end_level, usage::fmt_duration(c.duration()),
                                if c.is_full() { "  (ciclo completo)" } else { "" }
                            ));
                        }
                    }
                }
            }
        });

        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(title("Histórico"));
                segmented(ui, &mut self.batt_window, &[(0u8, "6 h"), (1, "24 h"), (2, "7 dias"), (3, "Tudo")]);
            });
            let pts: Vec<(u64, u8)> = self.batt_samples.iter().map(|s| (s.ts, s.level)).collect();
            let now = usage::now();
            let (t0, t1) = match (self.batt_window, pts.first()) {
                (0, _) => (now.saturating_sub(6 * 3600), now),
                (1, _) => (now.saturating_sub(24 * 3600), now),
                (2, _) => (now.saturating_sub(7 * 86400), now),
                (_, Some(f)) => (f.0, now.max(f.0 + 60)),
                _ => (now.saturating_sub(3600), now),
            };
            battery_chart(ui, &pts, t0, t1);
        });

        card(ui, |ui| {
            ui.label(title("Tempo em cada nível"));
            match cycles.last() {
                Some(c) if c.steps.len() > 1 => {
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        egui::Grid::new("steps").num_columns(3).spacing([24.0, 4.0]).show(ui, |ui| {
                            ui.label(muted("Nível"));
                            ui.label(muted("Chegou às"));
                            ui.label(muted("Tempo desde o nível anterior"));
                            ui.end_row();
                            for w in c.steps.windows(2).rev().take(40) {
                                ui.label(format!("{}%", w[1].0));
                                ui.label(usage::fmt_local(w[1].1));
                                ui.label(usage::fmt_duration(w[1].1.saturating_sub(w[0].1)));
                                ui.end_row();
                            }
                        });
                    });
                }
                _ => {
                    ui.label(muted("Aparece aqui quando o nível cair pelo menos 1%."));
                }
            }
        });

        card(ui, |ui| {
            ui.label(title("Registros"));
            ui.label(muted(&format!("Bateria: {}\nUso: {}", usage::battery_log_path().display(), usage::usage_log_path().display())));
            ui.horizontal(|ui| {
                if ui.button("📂 Abrir pasta dos registros").clicked() {
                    let _ = std::fs::create_dir_all(usage::data_dir());
                    let _ = std::process::Command::new("explorer").arg(usage::data_dir()).spawn();
                }
                if ui.button("💾 Exportar CSV da bateria…").clicked() && self.dialog.is_none() {
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(rfd::FileDialog::new().set_file_name("bateria-m815.csv").add_filter("CSV", &["csv"]).save_file());
                    });
                    self.dialog = Some(Dialog::ExportBattery(rx));
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Últimos eventos").strong());
            if self.usage_events.is_empty() {
                ui.label(muted("Nenhum evento ainda."));
            }
            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                for (ts, ev, detail) in self.usage_events.iter().rev() {
                    ui.label(format!("{}  {}  {}", usage::fmt_local(*ts), ev, detail));
                }
            });
        });
    }

    // ------------------------------- Teste de polling -------------------------------

    fn start_poll(&mut self) {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let rx = m815_rs::pollrate::capture::start(stop.clone());
        self.poll_result = None;
        self.poll_run = Some(PollRun { started: Instant::now(), stop, rx, names: Default::default(), samples: Default::default() });
    }

    fn pump_poll(&mut self) {
        use m815_rs::pollrate::capture::Msg;
        let Some(run) = self.poll_run.as_mut() else { return };
        while let Ok(m) = run.rx.try_recv() {
            match m {
                Msg::Device { handle, name } => {
                    run.names.insert(handle, name);
                }
                Msg::Sample { handle, t_us, .. } => run.samples.entry(handle).or_default().push(t_us),
            }
        }
        if run.started.elapsed() >= Duration::from_secs(POLL_SECS) {
            let run = self.poll_run.take().unwrap();
            run.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut results: Vec<PollResult> = run
                .samples
                .into_iter()
                .map(|(handle, ts)| PollResult {
                    handle,
                    name: run.names.get(&handle).cloned().unwrap_or_else(|| "(mouse virtual / sem nome)".into()),
                    count: ts.len(),
                    stats: m815_rs::pollrate::analyze(&ts),
                })
                .collect();
            results.sort_by_key(|r| (!likely_mouse_name(&r.name), std::cmp::Reverse(r.count)));
            if let Some(r) = results.first() {
                if let Some(s) = &r.stats {
                    usage::event("teste de polling", &format!("{:.0} Hz medidos ({} relatorios) em {}", s.median_hz, r.count, r.name));
                }
                self.poll_sel = Some(r.handle);
            }
            self.poll_result = Some(results);
        }
    }

    fn page_poll(&mut self, ui: &mut egui::Ui) {
        ui.heading("Teste de polling");
        ui.label(muted("Mede quantos relatórios por segundo o mouse realmente envia ao Windows. Funciona por cabo, dongle e Bluetooth."));
        self.pump_poll();
        let running = self.poll_run.is_some();
        card(ui, |ui| {
            ui.label(title("Como fazer"));
            ui.label(format!("1. Clique em “Iniciar teste”.\n2. Durante {POLL_SECS} segundos, mova o mouse em círculos rápidos e contínuos (sem parar).\n3. Veja a taxa medida abaixo."));
            ui.horizontal(|ui| {
                let btn = egui::Button::new(RichText::new(if running { "Medindo…" } else { "▶ Iniciar teste" }).strong().color(Color32::WHITE)).fill(ACCENT);
                if ui.add_enabled(!running, btn).clicked() {
                    self.start_poll();
                }
                if let Some(run) = &self.poll_run {
                    let left = POLL_SECS as f32 - run.started.elapsed().as_secs_f32();
                    let n: usize = run.samples.values().map(|v| v.len()).sum();
                    ui.add(egui::ProgressBar::new((1.0 - left / POLL_SECS as f32).clamp(0.0, 1.0)).desired_width(220.0));
                    ui.label(format!("{} relatórios · {:.0}s", n, left.max(0.0)));
                    ui.ctx().request_repaint();
                }
            });
        });

        let configured = if self.connected() { report_rate_hz(self.edit.get(Field::ReportRate)) } else { None };
        let Some(results) = self.poll_result.as_ref() else { return };
        if results.is_empty() {
            card(ui, |ui| {
                ui.label(RichText::new("Nenhum movimento foi capturado.").color(WARN));
                ui.label("Mova o mouse durante o teste. Se usar um mouse conectado a outro lugar (por exemplo, remoto), o Windows não o enxerga.");
            });
            return;
        }
        let sel = self.poll_sel.unwrap_or(results[0].handle);
        let mut new_sel = sel;
        card(ui, |ui| {
            ui.label(title("Dispositivo medido"));
            for r in results {
                let label = format!("{}  ·  {} relatórios{}", r.name, r.count, if likely_mouse_name(&r.name) { "   (provável M815)" } else { "" });
                ui.radio_value(&mut new_sel, r.handle, label);
            }
        });
        self.poll_sel = Some(new_sel);
        let r = results.iter().find(|r| r.handle == new_sel).unwrap_or(&results[0]);
        card(ui, |ui| match &r.stats {
            None => {
                ui.label(RichText::new("Poucos dados para medir.").color(WARN));
                ui.label("Mova o mouse mais rápido e continuamente durante todo o teste.");
            }
            Some(s) => {
                let nearest = m815_rs::pollrate::nearest_standard(s.median_hz);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:.0} Hz", s.median_hz)).size(44.0).strong().color(GOOD));
                    ui.vertical(|ui| {
                        ui.label(RichText::new("taxa medida").strong());
                        ui.label(muted(&format!("mais próxima do padrão: {nearest} Hz")));
                    });
                });
                if let Some(cfg) = configured {
                    let matches = (nearest as f64 / cfg as f64 - 1.0).abs() < 0.2;
                    if matches {
                        ui.label(RichText::new(format!("✔ Confere com a taxa configurada no mouse ({cfg} Hz).")).color(GOOD));
                    } else if cfg >= 2000 && (nearest as u32) < cfg {
                        ui.label(RichText::new(format!("⚠ O mouse está configurado para {cfg} Hz, mas só envia ~{nearest} Hz. Ele provavelmente NÃO suporta essa taxa: volte para 1000 Hz.")).color(WARN));
                    } else {
                        ui.label(RichText::new(format!("⚠ Configurado: {cfg} Hz, medido: ~{nearest} Hz. Mova o mouse mais rápido e continuamente e repita; se persistir, o mouse não está usando a taxa configurada.")).color(WARN));
                    }
                } else if nearest <= 150 {
                    ui.label(muted("Por Bluetooth o mouse fica limitado pelo intervalo de conexão (~7,5 ms ≈ 133 Hz): é normal."));
                }
                egui::Grid::new("pollstats").num_columns(2).spacing([20.0, 4.0]).show(ui, |ui| {
                    ui.label(muted("Relatórios"));
                    ui.label(format!("{}", s.samples));
                    ui.end_row();
                    ui.label(muted("Pico em 1 s"));
                    ui.label(format!("{:.0} Hz", s.peak_hz));
                    ui.end_row();
                    ui.label(muted("95% dos intervalos até"));
                    ui.label(format!("{:.2} ms", 1000.0 / s.slow_hz));
                    ui.end_row();
                    ui.label(muted("Pior pausa durante o movimento"));
                    ui.label(format!("{:.1} ms", s.worst_gap_ms));
                    ui.end_row();
                });
                ui.label(muted("Distribuição dos intervalos entre relatórios (linha verde = intervalo esperado pela taxa medida)"));
                histogram_chart(ui, &s.histogram, Some(1000.0 / nearest as f64));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(app: &mut App, ctx: &egui::Context, what: &str, cond: impl Fn(&App) -> bool) {
        let t = Instant::now();
        while !cond(app) {
            assert!(t.elapsed() < Duration::from_secs(20), "tempo esgotado esperando: {what}");
            let _ = ctx.run(egui::RawInput::default(), |c| app.frame(c));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn demo_app() -> (App, egui::Context) {
        m815_rs::usage::isolate_for_tests();
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(worker::demo_flash()));
        wait_until(&mut app, &ctx, "conectar", |a| a.connected());
        wait_until(&mut app, &ctx, "ler macros", |a| a.end == FLASH_SIZE);
        (app, ctx)
    }

    fn fixture_app(name: &str) -> (App, egui::Context) {
        m815_rs::usage::isolate_for_tests();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name);
        let data = std::fs::read(path).expect("fixture");
        let mut f = Flash::blank();
        f.0[..data.len().min(FLASH_SIZE)].copy_from_slice(&data[..data.len().min(FLASH_SIZE)]);
        let ctx = egui::Context::default();
        let mut app = App::with_ctx(&ctx, Some(f));
        wait_until(&mut app, &ctx, "conectar", |a| a.connected());
        wait_until(&mut app, &ctx, "ler macros", |a| a.end == FLASH_SIZE);
        (app, ctx)
    }

    /// Regressao com a flash REAL do mouse (backups salvos pelo proprio app): ver paginas nunca marca alteracoes.
    #[test]
    fn viewing_pages_with_real_flash_never_dirties() {
        for name in ["real-original.bin", "real-latest.bin"] {
            let (mut app, ctx) = fixture_app(name);
            for (page, _, pname) in PAGES {
                app.page = *page;
                for _ in 0..4 {
                    let _ = ctx.run(egui::RawInput::default(), |c| app.frame(c));
                }
                if app.dirty() {
                    let diff: Vec<String> = (0..app.end).filter(|i| app.loaded.0[*i] != app.edit.0[*i]).take(12).map(|i| format!("{i:#x}")).collect();
                    panic!("{name}: a pagina {pname} marcou alteracoes sem interacao (bytes {diff:?})");
                }
            }
        }
    }

    /// Rolar a pagina com a roda do mouse por cima de qualquer controle NAO pode alterar valores.
    #[test]
    fn mouse_wheel_over_widgets_never_edits() {
        let (mut app, ctx) = fixture_app("real-latest.bin");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let mut culprits = vec![];
        for page in [Page::Dpi, Page::Lighting, Page::Sensor, Page::Buttons] {
            app.page = page;
            for y in (90..690).step_by(20) {
                for x in (260..980).step_by(40) {
                    let pos = egui::pos2(x as f32, y as f32);
                    let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                    input.events.push(egui::Event::PointerMoved(pos));
                    let _ = ctx.run(input, |c| app.frame(c));
                    let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                    input.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, -3.0), modifiers: egui::Modifiers::NONE });
                    let _ = ctx.run(input, |c| app.frame(c));
                    if app.dirty() {
                        let d: Vec<String> = (0..app.end).filter(|i| app.loaded.0[*i] != app.edit.0[*i]).take(6).map(|i| format!("{i:#x}")).collect();
                        culprits.push(format!("{:?}@({x},{y}) bytes {d:?}", PAGES.iter().find(|p| p.0 == page).map(|p| p.2)));
                        app.discard();
                    }
                }
            }
        }
        assert!(culprits.is_empty(), "a roda do mouse alterou valores: {culprits:#?}");
    }

    /// Exploratorio: clica em cada ponto da pagina de DPI e mostra o que mudou.
    #[test]
    #[ignore]
    fn explore_clicks_on_dpi_page() {
        let (mut app, ctx) = fixture_app("real-latest.bin");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        app.page = Page::Dpi;
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |c| app.frame(c));
        }
        let mut hits = vec![];
        for y in (100..690).step_by(10) {
            for x in (250..990).step_by(12) {
                let pos = egui::pos2(x as f32, y as f32);
                for pressed in [true, false] {
                    let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                    input.events.push(egui::Event::PointerMoved(pos));
                    input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                    let _ = ctx.run(input, |c| app.frame(c));
                }
                // sai do campo para confirmar eventual edicao de texto
                let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                input.events.push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
                let _ = ctx.run(input, |c| app.frame(c));
                if app.dirty() {
                    let d: Vec<String> = (0..app.end).filter(|i| app.loaded.0[*i] != app.edit.0[*i]).take(8).map(|i| format!("{i:#x}")).collect();
                    hits.push(format!("({x},{y}) {d:?}"));
                    app.discard();
                }
            }
        }
        println!("PONTOS QUE ALTERARAM: {}", hits.len());
        let mut groups: std::collections::BTreeMap<String, (i32, i32, i32, i32, usize)> = Default::default();
        for h in &hits {
            let (pos, bytes) = h.split_once(") ").unwrap();
            let (x, y) = pos.trim_start_matches('(').split_once(',').unwrap();
            let (x, y): (i32, i32) = (x.parse().unwrap(), y.parse().unwrap());
            let g = groups.entry(bytes.to_string()).or_insert((9999, 9999, 0, 0, 0));
            g.0 = g.0.min(x);
            g.1 = g.1.min(y);
            g.2 = g.2.max(x);
            g.3 = g.3.max(y);
            g.4 += 1;
        }
        for (bytes, (x0, y0, x1, y1, n)) in groups {
            println!("  GRUPO {bytes}: {n} pontos, x {x0}..{x1}, y {y0}..{y1}");
        }
    }

    /// Regressao: abrir uma pagina nunca pode alterar a configuracao (nao gravar valores so por exibir).
    #[test]
    fn viewing_any_page_never_dirties() {
        let (mut app, ctx) = demo_app();
        for (page, _, name) in PAGES {
            app.page = *page;
            for _ in 0..3 {
                let _ = ctx.run(egui::RawInput::default(), |c| app.frame(c));
            }
            assert!(!app.dirty(), "a pagina {name} marcou alteracoes sem interacao");
        }
        // todos os botoes selecionados, um por um (inclusive combo e macro)
        app.page = Page::Buttons;
        for (i, ..) in PHYSICAL_KEYS {
            app.sel_key = *i;
            app.load_combo_draft();
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |c| app.frame(c));
            }
            assert!(!app.dirty(), "selecionar o botao {i} marcou alteracoes");
        }
    }

    #[test]
    fn button_edit_applies_and_verifies() {
        let (mut app, ctx) = demo_app();
        app.apply_key(3, KeyAction::Dpi(DpiKey::Add));
        assert!(app.dirty());
        app.apply();
        wait_until(&mut app, &ctx, "aplicar", |a| !a.busy);
        assert!(!app.dirty(), "apos aplicar, loaded e edit devem coincidir");
        assert_eq!(KeyAction::from_key(app.loaded.key(3)), KeyAction::Dpi(DpiKey::Add));
        assert!(app.toast.as_ref().is_some_and(|t| !t.error), "esperava mensagem de sucesso");
    }

    #[test]
    fn cannot_remove_the_last_left_button() {
        let (mut app, _ctx) = demo_app();
        app.apply_key(0, KeyAction::Off);
        assert!(!app.dirty());
        assert!(keyfn::has_left_button(&app.edit));
        assert!(app.toast.as_ref().is_some_and(|t| t.error));
        // mas pode mover o botao esquerdo para outra posicao e so depois desativar o original
        app.apply_key(4, KeyAction::Mouse(keyfn::MOUSE_LEFT));
        app.apply_key(0, KeyAction::Off);
        assert!(keyfn::has_left_button(&app.edit));
        assert_eq!(KeyAction::from_key(app.edit.key(0)), KeyAction::Off);
    }

    #[test]
    fn combo_and_media_write_their_shortcut_slot() {
        let (mut app, _ctx) = demo_app();
        app.combo_draft = vec![(CodeType::Modify, 1), (CodeType::Normal, 6)];
        app.apply_key(9, KeyAction::Combo);
        let o = OFF_SHORTCUTS + 9 * macros::SHORTCUT_SIZE;
        let sc = Shortcut::decode(&app.edit.0[o..o + macros::SHORTCUT_SIZE]).expect("atalho gravado");
        assert_eq!(sc.actions.len(), 4);
        app.apply_key(10, KeyAction::Media(0xCD));
        let o = OFF_SHORTCUTS + 10 * macros::SHORTCUT_SIZE;
        let sc = Shortcut::decode(&app.edit.0[o..o + macros::SHORTCUT_SIZE]).expect("atalho de midia");
        assert_eq!((sc.actions[0].kind, sc.actions[0].code), (CodeType::Media, 0xCD));
        assert_eq!(app.edit.key(10), KeyFn { kind: 5, p1: 0xCD, p2: 0 });
    }

    #[test]
    fn external_dpi_change_is_merged_without_losing_edits() {
        let (mut app, _ctx) = demo_app();
        app.edit.set(Field::KeyDebounce, 3); // edicao do usuario ainda nao aplicada
        let mut changed = app.loaded.clone();
        changed.set(Field::CurrentDpi, 3);
        let mut h = [0u8; 16];
        h.copy_from_slice(&changed.0[..16]);
        app.merge_header(&h);
        assert_eq!(app.edit.get(Field::CurrentDpi), 3);
        assert_eq!(app.loaded.get(Field::CurrentDpi), 3);
        assert_eq!(app.edit.get(Field::KeyDebounce), 3, "edicao do usuario preservada");
    }
}
