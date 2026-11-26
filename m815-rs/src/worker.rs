//! Thread que fala com o mouse. A interface so troca mensagens com ela, entao nunca trava esperando o hardware.
use crate::client::{sim::SimMouse, Client};
use crate::device::{HidTransport, Transport};
use crate::flash::{Flash, FLASH_SIZE};
use crate::protocol::{Battery, Cmd};
use crate::usage::{self, BatterySample, Source};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Area lida logo que o mouse conecta (config, DPI, LEDs, botoes e atalhos): a interface fica usavel em ~1 s.
pub const FIRST_READ_END: usize = crate::flash::OFF_MACROS;
const CHUNK: usize = 0x100;
const BATTERY_EVERY: Duration = Duration::from_secs(30);
/// Intervalo da leitura de bateria por Bluetooth. A cada passada o Windows enumera, abre o dispositivo e le o GATT; em 20 s eram 4.320 por dia
/// (o servico MediaTek MT7921 vazou handles com isso). A bateria muda devagar; conectar/desconectar aparece em ate este prazo.
const BLE_POLL: Duration = Duration::from_secs(90);
const RETRY_CONNECT: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conn {
    Usb { pid: u16 },
    Demo,
}

pub enum Job {
    /// Grava `new` (diferenca contra `old`) em `0..end`, com backup e conferencia.
    Apply { new: Box<Flash>, old: Box<Flash>, end: usize },
    SetProfile(u8),
    /// Salva toda a flash do mouse neste arquivo.
    Backup(PathBuf),
    /// Grava estes bytes (a partir do endereco 0) no mouse.
    Restore(Vec<u8>),
    /// Apaga as configuracoes (ja faz backup).
    Reset,
    StartDemo,
    Rescan,
    Shutdown,
}

pub enum Event {
    Searching,
    /// Dongle/mouse presente no USB, mas o mouse nao responde (dormindo, fora de alcance ou em outro modo).
    DongleWaiting { pid: u16 },
    Connected { conn: Conn, version: String, profile: u8, battery: Option<Battery>, online: bool, flash: Box<Flash>, end: usize },
    /// O mouse ficou online/offline no dongle (ou voltou). Traz versao e bateria quando online.
    Online { online: bool, version: Option<String>, battery: Option<Battery> },
    /// Leitura em segundo plano das macros terminou.
    FullFlash(Box<Flash>),
    Progress { what: &'static str, frac: f32 },
    Battery(Battery),
    Profile(u8),
    /// O mouse mudou algo sozinho (ex.: botao de DPI): bytes 0..16 da flash.
    Header(Box<[u8; 16]>),
    /// `reverted`: o que o mouse nao manteve depois de gravar (ex.: taxa de polling nao suportada). `actual`: estado real relido.
    Applied { packets: usize, backup: Option<PathBuf>, reverted: Vec<String>, actual: Box<Flash> },
    Info(String),
    Failed(String),
    Disconnected,
    Ble(Option<(String, u8)>),
}

pub struct Handle {
    pub tx: Sender<Job>,
    pub rx: Receiver<Event>,
}

type Dev = Client<Box<dyn Transport + Send>>;

pub fn backup_dir() -> PathBuf {
    usage::data_dir().join("backups")
}

fn epoch() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Salva `data` em `%APPDATA%\m815\backups` e mantem so os 30 mais recentes.
pub fn save_backup(data: &[u8]) -> std::io::Result<PathBuf> {
    let dir = backup_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("m815-{}.bin", epoch()));
    std::fs::write(&path, data)?;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin")).collect();
        files.sort();
        for old in files.iter().rev().skip(30) {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(path)
}

pub fn demo_flash() -> Flash {
    use crate::{dpi, flash::*, keyfn::PHYSICAL_KEYS};
    let mut f = Flash::blank();
    f.set(Field::ReportRate, 1);
    f.set(Field::MaxDpi, 5);
    f.set(Field::CurrentDpi, 1);
    for (i, (d, rgb)) in [(400, [255, 0, 0]), (800, [0, 0, 255]), (1600, [0, 255, 0]), (2400, [255, 128, 0]), (3200, [0, 255, 255])]
        .into_iter()
        .enumerate()
    {
        let (c, ex) = dpi::encode(d).unwrap();
        f.set_dpi_stage(i, DpiStage { x: c, y: c, ex, rgb });
    }
    f.set_dpi_led(DpiLed { mode: 2, brightness: 128, breath_speed: 3, enable: 1 });
    f.set_led_bar(LedBar { mode: 2, rgb: [255, 0, 0], speed: 4, brightness: 7, enable: 1 });
    for (i, _, k) in PHYSICAL_KEYS {
        f.set_key(*i, *k);
    }
    f
}

fn connect(demo: &Option<Flash>, tx: &Sender<Event>, repaint: &dyn Fn()) -> anyhow::Result<(Dev, Conn, bool)> {
    let (transport, conn): (Box<dyn Transport + Send>, Conn) = if let Some(f) = demo {
        let mut sim = SimMouse::new();
        sim.flash = f.clone();
        (Box::new(sim), Conn::Demo)
    } else {
        let t = HidTransport::open_first()?;
        let pid = t.pid;
        (Box::new(t), Conn::Usb { pid })
    };
    let mut c = Client::new(transport);
    c.set_pc_driver_status(true)?;
    // Com o dongle sem mouse conectado, versao/bateria nao respondem: so consultamos quando o mouse esta online.
    let online = c.online().unwrap_or(false);
    let (version, profile, battery) = if online {
        (c.version().unwrap_or_else(|_| "?".into()), c.current_config().unwrap_or(0), c.battery().ok())
    } else {
        ("—".to_string(), 0, None)
    };
    let mut flash = Flash::blank();
    c.read_range(0, FIRST_READ_END, &mut flash, |n| {
        let _ = tx.send(Event::Progress { what: "Lendo configuracao do mouse", frac: n as f32 / FIRST_READ_END as f32 });
        repaint();
    })?;
    if let Some(src) = usb_source(&conn) {
        usage::event("conectado", &format!("{} · mouse {}", src.as_str(), if online { "online" } else { "offline" }));
        if let Some(b) = &battery {
            log_usb_battery(&Some(conn.clone()), b);
        }
    }
    let _ = tx.send(Event::Connected { conn: conn.clone(), version, profile, battery, online, flash: Box::new(flash), end: FIRST_READ_END });
    Ok((c, conn, online))
}

struct Reader {
    next: usize,
    flash: Flash,
}

/// Inicia a thread do mouse. `repaint` acorda a interface quando ha evento novo.
/// `demo`: `Some(flash)` usa um mouse simulado com essa flash (modo demonstracao e testes).
pub fn spawn(repaint: impl Fn() + Send + Sync + 'static, demo: Option<Flash>) -> (Handle, Arc<AtomicBool>) {
    let (jtx, jrx) = channel::<Job>();
    let (etx, erx) = channel::<Event>();
    let usb_connected = Arc::new(AtomicBool::new(false));
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(repaint);

    {
        let (etx, repaint, flag) = (etx.clone(), repaint.clone(), usb_connected.clone());
        std::thread::Builder::new()
            .name("m815-mouse".into())
            .spawn(move || run(jrx, etx, repaint, flag, demo))
            .expect("thread do mouse");
    }
    #[cfg(windows)]
    {
        let (etx, repaint, flag) = (etx, repaint, usb_connected.clone());
        std::thread::Builder::new().name("m815-ble".into()).spawn(move || ble_monitor(etx, repaint, flag)).ok();
    }
    (Handle { tx: jtx, rx: erx }, usb_connected)
}

#[cfg(windows)]
fn ble_monitor(tx: Sender<Event>, repaint: Arc<dyn Fn() + Send + Sync>, usb: Arc<AtomicBool>) {
    let mut last: Option<Option<(String, u8)>> = None;
    let mut was_connected: Option<bool> = None;
    loop {
        if !usb.load(Ordering::Relaxed) {
            let r = (|| -> anyhow::Result<Option<(String, u8)>> {
                let found = crate::ble::find("mouse")?;
                Ok(match found.iter().find(|d| d.connected) {
                    Some(d) => Some((d.name.clone(), crate::ble::read_battery(d.address)?)),
                    None => None,
                })
            })()
            .unwrap_or(None);
            let connected = r.is_some();
            if was_connected != Some(connected) {
                if was_connected.is_some() || connected {
                    usage::event(if connected { "bluetooth conectado" } else { "bluetooth desconectado" }, r.as_ref().map(|(n, _)| n.as_str()).unwrap_or(""));
                }
                was_connected = Some(connected);
            }
            if let Some((_, level)) = &r {
                usage::log_battery(BatterySample { ts: usage::now(), source: Source::Ble, level: *level, charging: false, millivolts: 0 });
            }
            if last.as_ref() != Some(&r) {
                last = Some(r.clone());
                let _ = tx.send(Event::Ble(r));
                repaint();
            }
        } else if last.is_some() {
            last = None;
            let _ = tx.send(Event::Ble(None));
            repaint();
        }
        std::thread::sleep(BLE_POLL);
    }
}

fn run(jobs: Receiver<Job>, tx: Sender<Event>, repaint: Arc<dyn Fn() + Send + Sync>, usb: Arc<AtomicBool>, start_demo: Option<Flash>) {
    let send = |e: Event| {
        let _ = tx.send(e);
        repaint();
    };
    let mut dev: Option<Dev> = None;
    let mut want_demo: Option<Flash> = start_demo;
    let mut reader: Option<Reader> = None;
    let mut last_try = Instant::now() - RETRY_CONNECT;
    let mut last_battery = Instant::now();
    let mut searching_sent = false;
    let mut known_online = true;
    let mut cur_conn: Option<Conn> = None;
    let mut waiting_sent = false;
    let mut last_online_check = Instant::now();

    loop {
        let job = if dev.is_some() {
            match jobs.try_recv() {
                Ok(j) => Some(j),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            match jobs.recv_timeout(Duration::from_millis(200)) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };

        if let Some(job) = job {
            match job {
                Job::Shutdown => {
                    if let Some(c) = dev.as_mut() {
                        let _ = c.set_pc_driver_status(false);
                    }
                    return;
                }
                Job::StartDemo => {
                    dev = None;
                    usb.store(false, Ordering::Relaxed);
                    want_demo = Some(demo_flash());
                    last_try = Instant::now() - RETRY_CONNECT;
                }
                Job::Rescan => {
                    if dev.is_some() {
                        let _ = dev.as_mut().unwrap().set_pc_driver_status(false);
                    }
                    dev = None;
                    reader = None;
                    usb.store(false, Ordering::Relaxed);
                    want_demo = None;
                    last_try = Instant::now() - RETRY_CONNECT;
                }
                other => match dev.as_mut() {
                    None => send(Event::Failed("Nenhum mouse conectado por cabo ou dongle.".into())),
                    Some(c) => {
                        match handle_job(c, other, &send) {
                            Ok(false) => {}
                            Ok(true) => {
                                dev = None;
                                reader = None;
                                usb.store(false, Ordering::Relaxed);
                                searching_sent = false;
                                last_try = Instant::now() - RETRY_CONNECT;
                                send(Event::Searching);
                            }
                            Err(e) => {
                                send(Event::Failed(format!("{e:#}")));
                                if is_io_error(&e) {
                                    dev = None;
                                    reader = None;
                                    usb.store(false, Ordering::Relaxed);
                                    usage::event("desconectado", "");
                                    send(Event::Disconnected);
                                }
                            }
                        }
                    }
                },
            }
            continue;
        }

        match dev.as_mut() {
            None => {
                if last_try.elapsed() >= RETRY_CONNECT {
                    last_try = Instant::now();
                    if !searching_sent {
                        searching_sent = true;
                        send(Event::Searching);
                    }
                    match connect(&want_demo, &tx, &*repaint) {
                        Ok((c, conn, online)) => {
                            cur_conn = Some(conn.clone());
                            known_online = online;
                            last_online_check = Instant::now();
                            usb.store(matches!(conn, Conn::Usb { .. }), Ordering::Relaxed);
                            reader = Some(Reader { next: FIRST_READ_END, flash: Flash::blank() });
                            dev = Some(c);
                            last_battery = Instant::now();
                            searching_sent = false;
                            waiting_sent = false;
                            repaint();
                        }
                        Err(_) => {
                            // sem mouse: tenta de novo em 1,5 s; avisa se o dongle esta plugado mas o mouse nao responde
                            match crate::device::present() {
                                Some(pid) if want_demo.is_none() && !waiting_sent => {
                                    waiting_sent = true;
                                    send(Event::DongleWaiting { pid });
                                }
                                None if waiting_sent => {
                                    waiting_sent = false;
                                    send(Event::Searching);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            Some(c) => {
                // le as macros aos poucos, deixando passar comandos da interface entre os blocos
                if let Some(r) = reader.as_mut() {
                    let end = (r.next + CHUNK).min(FLASH_SIZE);
                    let mut f = std::mem::replace(&mut r.flash, Flash::blank());
                    match c.read_range(r.next, end, &mut f, |_| {}) {
                        Ok(()) => {
                            r.flash = f;
                            r.next = end;
                            let frac = (r.next - FIRST_READ_END) as f32 / (FLASH_SIZE - FIRST_READ_END) as f32;
                            send(Event::Progress { what: "Lendo macros", frac });
                            if r.next >= FLASH_SIZE {
                                // o front-end junta com o que ja tem (so a parte das macros e nova)
                                let done = reader.take().unwrap();
                                send(Event::FullFlash(Box::new(done.flash)));
                            }
                        }
                        Err(e) => {
                            send(Event::Failed(format!("{e:#}")));
                            dev = None;
                            reader = None;
                            usb.store(false, Ordering::Relaxed);
                            usage::event("desconectado", "");
                                    send(Event::Disconnected);
                        }
                    }
                    continue;
                }
                // ocioso: escuta notificacoes do mouse e atualiza a bateria de vez em quando
                let mut lost = false;
                let polled = Instant::now();
                match c.t.recv(Duration::from_millis(60)) {
                    Ok(Some(p)) if p.cmd() == Cmd::StatusChanged as u8 => {
                        let st = crate::protocol::status_changed(p.data());
                        if st.dpi || st.report_rate || st.config {
                            let mut f = Flash::blank();
                            if c.read_range(0, 16, &mut f, |_| {}).is_ok() {
                                let mut h = [0u8; 16];
                                h.copy_from_slice(&f.0[..16]);
                                send(Event::Header(Box::new(h)));
                            }
                        }
                        if st.config {
                            if let Ok(p) = c.current_config() {
                                send(Event::Profile(p));
                            }
                        }
                        if st.battery {
                            if let Ok(b) = c.battery() {
                                send(Event::Battery(b));
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(_) => lost = true,
                }
                if polled.elapsed() < Duration::from_millis(10) {
                    std::thread::sleep(Duration::from_millis(40)); // transporte sem espera (demo): evita laco quente
                }
                if !lost && last_online_check.elapsed() >= Duration::from_secs(2) {
                    last_online_check = Instant::now();
                    if let Ok(on) = c.online() {
                        if on != known_online {
                            known_online = on;
                            let (version, battery) = if on { (c.version().ok(), c.battery().ok()) } else { (None, None) };
                            usage::event(if on { "mouse online" } else { "mouse offline" }, "");
                            if let Some(b) = &battery {
                                log_usb_battery(&cur_conn, b);
                            }
                            send(Event::Online { online: on, version, battery });
                        }
                    }
                }
                if !lost && known_online && last_battery.elapsed() >= BATTERY_EVERY {
                    last_battery = Instant::now();
                    match c.battery() {
                        Ok(b) => {
                            log_usb_battery(&cur_conn, &b);
                            send(Event::Battery(b));
                        }
                        Err(e) if is_io_error(&e) => lost = true,
                        Err(_) => {} // pedido recusado (mouse dormindo): tenta de novo no proximo ciclo
                    }
                }
                if lost {
                    dev = None;
                    reader = None;
                    usb.store(false, Ordering::Relaxed);
                    usage::event("desconectado", "");
                                    send(Event::Disconnected);
                }
            }
        }
    }
}

fn usb_source(conn: &Conn) -> Option<Source> {
    match conn {
        Conn::Usb { pid } if *pid == crate::device::PID_DONGLE => Some(Source::Dongle),
        Conn::Usb { .. } => Some(Source::Usb),
        Conn::Demo => None,
    }
}

fn log_usb_battery(conn: &Option<Conn>, b: &Battery) {
    if let Some(src) = conn.as_ref().and_then(usb_source) {
        usage::log_battery(BatterySample { ts: usage::now(), source: src, level: b.level, charging: b.charging, millivolts: b.millivolts });
    }
}

fn is_io_error(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("sem resposta") || s.contains("WriteFile") || s.contains("ReadFile") || s.contains("escrita parcial")
}

/// `Ok(true)`: o mouse precisa ser relido do zero (depois de restaurar ou apagar).
fn handle_job(c: &mut Dev, job: Job, send: &dyn Fn(Event)) -> anyhow::Result<bool> {
    use anyhow::{bail, Context};
    match job {
        Job::SetProfile(id) => {
            c.set_current_config(id)?;
            send(Event::Profile(id));
            send(Event::Info(format!("Perfil {} ativado", id + 1)));
        }
        Job::Apply { new, old, end } => {
            let chunks = new.diff_chunks_upto(&old, end);
            if chunks.is_empty() {
                send(Event::Info("Nada a alterar".into()));
                return Ok(false);
            }
            let backup = save_backup(&old.0[..end]).ok();
            let total = chunks.len();
            for (i, (addr, data)) in chunks.iter().enumerate() {
                c.request(crate::protocol::Packet::write_flash(*addr, data))?;
                send(Event::Progress { what: "Gravando no mouse", frac: (i + 1) as f32 / total as f32 });
            }
            let mut back = Flash::blank();
            c.read_range(0, end, &mut back, |n| send(Event::Progress { what: "Conferindo", frac: n as f32 / end as f32 }))?;
            if back.0[..end] != new.0[..end] {
                bail!(
                    "A conferencia falhou: o mouse nao guardou exatamente o que foi enviado. Backup anterior: {}",
                    backup.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "indisponivel".into())
                );
            }
            // Alguns valores o firmware aceita e depois desfaz (ex.: taxa de polling nao suportada): espera e confere de novo.
            let mut actual = back;
            let mut reverted = Vec::new();
            send(Event::Progress { what: "Conferindo se o mouse manteve", frac: 0.0 });
            std::thread::sleep(Duration::from_millis(2500));
            let mut later = Flash::blank();
            if c.read_range(0, end, &mut later, |n| send(Event::Progress { what: "Conferindo se o mouse manteve", frac: n as f32 / end as f32 })).is_ok() {
                reverted = crate::diff::reverted(&old, &new, &later, end).iter().map(|c| c.text()).collect();
                actual = later;
            }
            let asked: Vec<String> = crate::diff::changes(&old, &new, end).iter().map(|c| c.text()).collect();
            usage::event("gravado", &asked.join(" | "));
            if !reverted.is_empty() {
                usage::event("revertido pelo mouse", &reverted.join(" | "));
            }
            send(Event::Applied { packets: total, backup, reverted, actual: Box::new(actual) });
        }
        Job::Backup(path) => {
            let mut f = Flash::blank();
            c.read_range(0, FLASH_SIZE, &mut f, |n| send(Event::Progress { what: "Salvando backup", frac: n as f32 / FLASH_SIZE as f32 }))?;
            std::fs::write(&path, &f.0).with_context(|| format!("gravar {}", path.display()))?;
            send(Event::Info(format!("Backup salvo em {}", path.display())));
        }
        Job::Restore(data) => {
            if data.is_empty() || data.len() > FLASH_SIZE {
                bail!("Arquivo invalido ({} bytes; o esperado e ate {FLASH_SIZE}).", data.len());
            }
            let end = data.len();
            let mut old = Flash::blank();
            c.read_range(0, end, &mut old, |n| send(Event::Progress { what: "Lendo estado atual", frac: n as f32 / end as f32 }))?;
            save_backup(&old.0[..end]).ok();
            let mut new = old.clone();
            new.0[..end].copy_from_slice(&data);
            let chunks = new.diff_chunks_upto(&old, end);
            for (i, (addr, d)) in chunks.iter().enumerate() {
                c.request(crate::protocol::Packet::write_flash(*addr, d))?;
                send(Event::Progress { what: "Restaurando", frac: (i + 1) as f32 / chunks.len().max(1) as f32 });
            }
            send(Event::Info("Backup restaurado. Recarregando o mouse...".into()));
            return Ok(true);
        }
        Job::Reset => {
            let mut old = Flash::blank();
            c.read_range(0, FLASH_SIZE, &mut old, |n| send(Event::Progress { what: "Backup antes de apagar", frac: n as f32 / FLASH_SIZE as f32 }))?;
            save_backup(&old.0)?;
            c.clear_settings()?;
            send(Event::Info("Configuracoes apagadas. Recarregando o mouse...".into()));
            return Ok(true);
        }
        Job::StartDemo | Job::Rescan | Job::Shutdown => {}
    }
    Ok(false)
}
