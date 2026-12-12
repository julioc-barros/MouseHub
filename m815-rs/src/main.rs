use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use m815_rs::client::Client;
use m815_rs::device::{self, HidTransport, Transport};
use m815_rs::dpi;
use m815_rs::flash::{self, report_rate_hz, DpiLed, DpiStage, Field, Flash, LedBar, DPI_MAX_STAGES, FLASH_SIZE};
use m815_rs::keyfn::{self, DpiKey, KeyAction, MacroRepeat};
use m815_rs::macros::{self, Macro, Shortcut};
use std::path::PathBuf;

/// Area da flash com configuracoes (DPI, LEDs, teclas, atalhos nao inclusos): leitura rapida.
const CONFIG_END: usize = 0x100;
/// Ate o fim dos atalhos.
const SHORTCUT_END: usize = flash::OFF_MACROS;

#[derive(Parser)]
#[command(name = "m815", version, about = "Configuracao do Redragon M815 (cabo/dongle) e bateria por Bluetooth")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lista os dispositivos HID do mouse encontrados (cabo/dongle)
    Devices,
    /// Attack Shark X11 (VID 1D57): lista os dispositivos e, com --hz, ajusta a taxa de polling
    X11 {
        /// taxa de polling: 125, 250, 500 ou 1000
        #[arg(long)]
        hz: Option<u16>,
        /// DPI de um estagio: --dpi ESTAGIO DPI (ex.: --dpi 2 1600)
        #[arg(long, num_args = 2, value_names = ["ESTAGIO", "DPI"])]
        dpi: Option<Vec<u16>>,
        /// le e mostra o estado atual do mouse (polling, luz, estagios de DPI)
        #[arg(long)]
        read: bool,
    },
    /// Mostra o estado e toda a configuracao atual
    Info,
    /// Bateria do mouse (cabo/dongle)
    Battery,
    /// Bateria por Bluetooth (unica funcao disponivel por BT)
    BleBattery {
        /// parte do nome do dispositivo pareado
        #[arg(long, default_value = "mouse")]
        name: String,
        /// endereco Bluetooth (ex.: AA:BB:CC:DD:EE:FF)
        #[arg(long)]
        address: Option<String>,
    },
    /// Estagios e valor de DPI
    #[command(subcommand)]
    Dpi(DpiCmd),
    /// Taxa de polling em Hz (125, 250, 500, 1000, 2000, 4000)
    Rate { hz: u32 },
    /// Ajusta uma opcao do sensor/mouse
    Set { option: Opt, value: u8 },
    /// Iluminacao
    #[command(subcommand)]
    Led(LedCmd),
    /// Funcao dos botoes
    #[command(subcommand)]
    Key(KeyCmd),
    /// Macros (16 posicoes)
    #[command(subcommand)]
    Macro(MacroCmd),
    /// Atalhos de teclado dos botoes (16 posicoes)
    #[command(subcommand)]
    Shortcut(ShortcutCmd),
    /// Perfil ativo (config atual do mouse)
    Profile { id: Option<u8> },
    /// Salva toda a flash do mouse em um arquivo
    Backup { file: PathBuf },
    /// Restaura a flash a partir de um arquivo salvo por `backup`
    Restore { file: PathBuf },
    /// Apaga todas as configuracoes (volta ao padrao de fabrica)
    Reset {
        #[arg(long)]
        yes: bool,
    },
    /// Dongle: entra em modo de pareamento
    Pair,
    /// Dongle/BT: modo de longo alcance
    LongRange { on: OnOff },
    /// Depuracao: envia um comando cru e mostra todos os pacotes recebidos. Ex.: `raw 04` (bateria), `raw 03` (online)
    Raw {
        /// comando em hexadecimal
        cmd: String,
        /// campo de tamanho (padrao 1)
        #[arg(long, default_value_t = 1)]
        len: u8,
        /// bytes de dados em hexadecimal, ex.: 0102
        #[arg(long, default_value = "")]
        data: String,
        /// quantos segundos escutar
        #[arg(long, default_value_t = 2)]
        secs: u64,
    },
    /// Diagnostico do mouse Bluetooth que "bugia" depois de ficar parado: registra conexao BLE e movimento bruto
    BtDiag {
        /// duracao em segundos (deixe 120 a 300 e use o mouse normalmente, com pausas de ~10 s)
        #[arg(long, default_value_t = 180)]
        secs: u64,
        /// parte do nome do mouse Bluetooth pareado
        #[arg(long, default_value = "mouse")]
        name: String,
    },
    /// Teste GUIADO do bug do despertar Bluetooth: espera parado (padrao 5 min), pede DIREITA/ESQUERDA com bipes e mede se veio invertido
    BtGuided {
        #[arg(long, default_value_t = 2)]
        trials: u32,
        /// segundos de mouse PARADO antes de cada tentativa (o bug parece precisar de uns 5 min)
        #[arg(long, default_value_t = 300)]
        idle: u64,
        /// parte do nome do mouse Bluetooth pareado
        #[arg(long, default_value = "mouse")]
        name: String,
    },
    /// Registra a bateria (e eventos de uso) em %APPDATA%\m815 sem abrir a janela. Deixe rodando; Ctrl+C encerra.
    Log,
    /// Teste de taxa de polling: mova o mouse em circulos rapidos durante o teste (funciona por cabo, dongle e Bluetooth)
    Pollrate {
        #[arg(long, default_value_t = 6)]
        secs: u64,
    },
    /// Depuracao: mostra todos os pacotes que o mouse enviar (mexa o mouse, aperte botoes, troque o DPI)
    Sniff {
        #[arg(long, default_value_t = 15)]
        secs: u64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum Opt {
    /// tempo de debounce dos botoes, em ms
    Debounce,
    /// motion sync (0/1)
    MotionSync,
    /// angle snapping / correcao linear (0/1)
    AngleSnapping,
    /// ripple control (0/1)
    Ripple,
    /// tempo para apagar os LEDs sem uso (unidade do firmware)
    LedOffTime,
    /// apagar LED ao mover o mouse (0/1)
    MoveOffLed,
    /// tempo de sleep do sensor personalizado ligado (0/1)
    SensorSleepCustom,
    /// tempo de sleep do sensor
    SensorSleepTime,
    /// modo de economia do sensor (0/1)
    PowerSaving,
    /// altura de silencio (LOD)
    SilenceHeight,
}

#[derive(Subcommand)]
enum DpiCmd {
    /// Mostra os estagios
    List,
    /// Define o DPI de um estagio (1 a 5)
    Set { stage: usize, dpi: u32 },
    /// Quantidade de estagios ativos (1 a 5)
    Count { n: u8 },
    /// Seleciona o estagio atual (1 a 5)
    Select { stage: usize },
    /// Cor do estagio (0-255 cada)
    Color { stage: usize, r: u8, g: u8, b: u8 },
}

#[derive(Subcommand)]
enum LedCmd {
    /// LED indicador de DPI
    Dpi {
        #[arg(long)]
        mode: Option<u8>,
        #[arg(long)]
        brightness: Option<u8>,
        #[arg(long)]
        speed: Option<u8>,
        #[arg(long)]
        enable: Option<u8>,
    },
    /// Barra/logo de LED
    Bar {
        #[arg(long)]
        mode: Option<u8>,
        #[arg(long, num_args = 3, value_names = ["R", "G", "B"])]
        rgb: Option<Vec<u8>>,
        #[arg(long)]
        speed: Option<u8>,
        #[arg(long)]
        brightness: Option<u8>,
        #[arg(long)]
        enable: Option<u8>,
    },
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Mostra os botoes do M815
    List,
    /// Define um botao. ACAO: off | mouse:left|right|middle|back|forward | dpi:loop|add|dec |
    /// scroll:left|right|up|down | fire:INTERVALO:VEZES | combo (com --combo ctrl+c) | media:NOME |
    /// macro:ID[:N|hold|until-press|until-any] | rate | profile | dpilock:DPI | light-toggle | light-effect
    Set {
        slot: usize,
        action: String,
        #[arg(long)]
        combo: Option<String>,
    },
}

#[derive(Subcommand)]
enum MacroCmd {
    List,
    Show { slot: usize },
    /// Grava uma macro a partir de um roteiro de texto (veja o README)
    Set { slot: usize, name: String, script: PathBuf },
    Delete { slot: usize },
}

#[derive(Subcommand)]
enum ShortcutCmd {
    List,
    /// Ex.: `shortcut set 0 "down ctrl, down c, up c, up ctrl"`
    Set { slot: usize, script: String },
    Delete { slot: usize },
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("erro: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Cmd::Devices => {
            let api = hidapi::HidApi::new()?;
            let v = device::find_devices(&api);
            if v.is_empty() {
                println!("nenhum mouse/dongle (3554:F55E / F5D5) encontrado");
            }
            for f in v {
                println!("PID {:04X}  usage_page {:04X}  {}", f.pid, f.usage_page, f.path);
            }
            Ok(())
        }
        Cmd::X11 { hz, dpi, read } => {
            let api = hidapi::HidApi::new()?;
            let v = m815_rs::x11::find_devices(&api);
            if v.is_empty() {
                println!("nenhum Attack Shark X11 (1D57:FA55 / FA60) encontrado");
            }
            for f in v {
                println!("PID {:04X}  usage_page {:04X}  {}", f.pid, f.usage_page, f.path);
            }
            if read {
                let st = m815_rs::x11::X11::open()?.read_state()?;
                println!("polling: {:?} Hz   estagio ativo: {}   correcao de linha: {}", st.polling_hz, st.current_stage + 1, st.config.line_correction);
                for (i, s) in st.config.stages.iter().enumerate() {
                    println!("  estagio {}: {:>5} DPI  cor {:02x}{:02x}{:02x}", i + 1, s.dpi, s.color[0], s.color[1], s.color[2]);
                }
                println!("bloco 04: {}", st.raw_cfg.iter().map(|b| format!("{b:02x}")).collect::<String>());
                println!("luz 05:   {}", st.raw_light.iter().map(|b| format!("{b:02x}")).collect::<String>());
            }
            if let Some(hz) = hz {
                m815_rs::x11::X11::open()?.set_polling(hz)?;
                println!("polling do X11 ajustado para {hz} Hz");
            }
            if let Some(v) = dpi {
                if v.len() != 2 || !(1..=6).contains(&v[0]) {
                    bail!("use --dpi ESTAGIO DPI (estagio de 1 a 6)");
                }
                m815_rs::x11::X11::open()?.set_stage_dpi(v[0] as usize, v[1])?;
                println!("estagio {} do X11 ajustado para {} DPI", v[0], v[1]);
            }
            Ok(())
        }
        Cmd::BleBattery { name, address } => ble_battery(&name, address.as_deref()),
        Cmd::Battery => with_client(|c| {
            if !c.online()? {
                bail!("o mouse nao esta conectado ao dongle (ligue-o no modo 2.4G ou use o cabo)");
            }
            let b = c.battery()?;
            println!("bateria: {}%{}  ({} mV)", b.level, if b.charging { " (carregando)" } else { "" }, b.millivolts);
            Ok(())
        }),
        Cmd::Info => with_client(info),
        Cmd::Dpi(d) => dpi_cmd(d),
        Cmd::Rate { hz } => {
            let v = [1u8, 2, 4, 8, 0x10, 0x20]
                .into_iter()
                .find(|v| report_rate_hz(*v) == Some(hz))
                .with_context(|| format!("taxa invalida: {hz} (use 125, 250, 500, 1000, 2000 ou 4000)"))?;
            modify(CONFIG_END, |f| {
                f.set(Field::ReportRate, v);
                Ok(())
            })
        }
        Cmd::Set { option, value } => {
            let (field, max) = match option {
                Opt::Debounce => (Field::KeyDebounce, 255),
                Opt::MotionSync => (Field::MotionSync, 1),
                Opt::AngleSnapping => (Field::LinearCorrection, 1),
                Opt::Ripple => (Field::Ripple, 1),
                Opt::LedOffTime => (Field::AllLedOffTime, 255),
                Opt::MoveOffLed => (Field::MoveOffLed, 1),
                Opt::SensorSleepCustom => (Field::SensorCustomSleep, 1),
                Opt::SensorSleepTime => (Field::SensorSleepTime, 255),
                Opt::PowerSaving => (Field::SensorPowerSaving, 1),
                Opt::SilenceHeight => (Field::SilenceHeight, 255),
            };
            if value > max {
                bail!("valor maximo para esta opcao: {max}");
            }
            modify(CONFIG_END, |f| {
                f.set(field, value);
                Ok(())
            })
        }
        Cmd::Led(l) => led_cmd(l),
        Cmd::Key(k) => key_cmd(k),
        Cmd::Macro(m) => macro_cmd(m),
        Cmd::Shortcut(s) => shortcut_cmd(s),
        Cmd::Profile { id } => with_client(|c| {
            match id {
                Some(id) => {
                    c.set_current_config(id)?;
                    println!("perfil {id} ativado");
                }
                None => println!("perfil atual: {}", c.current_config()?),
            }
            Ok(())
        }),
        Cmd::Backup { file } => with_client(|c| {
            let f = c.read_flash(FLASH_SIZE)?;
            std::fs::write(&file, &f.0)?;
            println!("flash salva em {} ({} bytes)", file.display(), f.0.len());
            Ok(())
        }),
        Cmd::Restore { file } => {
            let data = std::fs::read(&file)?;
            if data.is_empty() || data.len() > FLASH_SIZE {
                bail!("arquivo invalido: {} bytes (maximo {FLASH_SIZE})", data.len());
            }
            let mut new = Flash::blank();
            new.0[..data.len()].copy_from_slice(&data);
            let end = data.len();
            modify(end, move |f| {
                f.0[..end].copy_from_slice(&new.0[..end]);
                Ok(())
            })
        }
        Cmd::Reset { yes } => {
            if !yes {
                bail!("isto apaga todas as configuracoes e macros; repita com --yes (um backup e salvo antes)");
            }
            with_client(|c| {
                let full = c.read_flash(FLASH_SIZE)?;
                let path = backup_path();
                std::fs::write(&path, &full.0)?;
                println!("backup: {}", path.display());
                c.clear_settings()?;
                println!("configuracoes apagadas");
                Ok(())
            })
        }
        Cmd::Pair => with_client(|c| {
            c.enter_dongle_pair()?;
            println!("dongle em modo de pareamento (desligue e ligue o mouse / segure o botao de pareamento)");
            Ok(())
        }),
        Cmd::LongRange { on } => with_client(|c| c.set_long_range(matches!(on, OnOff::On))),
        Cmd::Raw { cmd, len, data, secs } => {
            let cmd = u8::from_str_radix(cmd.trim_start_matches("0x"), 16).context("comando em hexadecimal")?;
            let bytes: Vec<u8> = (0..data.len() / 2).map(|i| u8::from_str_radix(&data[2 * i..2 * i + 2], 16)).collect::<Result<_, _>>().context("dados em hexadecimal")?;
            with_client(|c| {
                let p = m815_rs::protocol::Packet::new(cmd, 0, len, &bytes);
                println!("-> {}", hex(&p.0));
                c.t.send(&p)?;
                dump_packets(c, secs)
            })
        }
        Cmd::Pollrate { secs } => pollrate_cmd(secs),
        Cmd::Log => log_cmd(),
        Cmd::BtGuided { trials, idle, name } => btguided_cmd(trials, idle, &name),
        Cmd::BtDiag { secs, name } => btdiag_cmd(secs, &name),
        Cmd::Sniff { secs } => with_client(|c| {
            println!("escutando {secs} s... (mexa o mouse, aperte botoes, troque o DPI)");
            dump_packets(c, secs)
        }),
    }
}

#[cfg(windows)]
fn btguided_cmd(trials: u32, idle: u64, name: &str) -> Result<()> {
    use m815_rs::{
        ble, btdiag,
        pollrate::capture::{self, Msg},
        usage,
    };
    use std::collections::HashMap;
    use std::io::Write;
    use std::sync::{atomic::AtomicBool, mpsc::Receiver, Arc};
    use std::time::{Duration, Instant};
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    fn drain(rx: &Receiver<Msg>, names: &mut HashMap<isize, String>) -> Vec<btdiag::Move> {
        let mut v = Vec::new();
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Device { handle, name } => {
                    names.insert(handle, name);
                }
                Msg::Sample { handle, t_us, dx, dy, flags } => {
                    let n = names.get(&handle).map(|s| s.to_ascii_uppercase()).unwrap_or_default();
                    if n.contains("VID&0225A7") || n.contains("00001812") {
                        v.push(btdiag::Move { t_us, dx, dy, flags });
                    }
                }
            }
        }
        v
    }
    let cursor = || {
        let mut p = POINT::default();
        // SAFETY: ponteiro valido para uma struct local.
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        (p.x as i64, p.y as i64)
    };
    let flush = || {
        let _ = std::io::stdout().flush();
    };

    // Conexao BLE (opcional): so para registrar quedas/mudancas de parametros durante a espera
    let dev = ble::find(name).ok().and_then(|d| d.iter().find(|x| x.connected).or(d.first()).map(|x| x.address)).and_then(|a| ble::open(a).ok());
    let mut last_conn = dev.as_ref().map(ble::is_connected);
    let mut last_info = dev.as_ref().and_then(ble::conn_info);
    let t_all = Instant::now();
    let mut ble_log: Vec<String> = Vec::new();
    match (&dev, last_info) {
        (None, _) => println!("Aviso: mouse Bluetooth pareado nao encontrado pelo nome '{name}'; seguindo so com o movimento."),
        (Some(_), Some(i)) => println!("Conexao BLE agora: intervalo {:.2} ms, latencia {} eventos, timeout {} ms", i.interval_ms, i.latency, i.timeout_ms),
        _ => {}
    }
    let mut poll_ble = |ble_log: &mut Vec<String>, last_conn: &mut Option<bool>, last_info: &mut Option<ble::ConnInfo>| {
        if let Some(d) = &dev {
            let t = t_all.elapsed().as_secs_f64();
            let c = ble::is_connected(d);
            if Some(c) != *last_conn {
                *last_conn = Some(c);
                let m = format!("[{t:7.1}s] BLE {}", if c { "CONECTADO" } else { "DESCONECTADO" });
                println!("  {m}");
                ble_log.push(m);
            }
            let i = ble::conn_info(d);
            if i != *last_info {
                if let Some(i) = i {
                    let m = format!("[{t:7.1}s] BLE parametros: intervalo {:.2} ms, latencia {} eventos, timeout {} ms", i.interval_ms, i.latency, i.timeout_ms);
                    println!("  {m}");
                    ble_log.push(m);
                }
                *last_info = i;
            }
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let rx = capture::start(stop.clone());
    let mut names: HashMap<isize, String> = HashMap::new();
    let mut report = format!("Teste guiado do despertar Bluetooth | espera {idle} s | sequencia DIREITA/ESQUERDA a cada 1,5 s\n");
    std::fs::create_dir_all(usage::data_dir())?;
    let report_path = usage::data_dir().join(format!("bt-guiado-{}.txt", usage::now()));
    let (mut inverted, mut weak, mut good, mut unclear) = (0u32, 0u32, 0u32, 0u32);
    println!("\nTESTE GUIADO: {trials} tentativa(s), com {idle} s de mouse parado em cada uma. Use SO o mouse Bluetooth (nada de touchpad).");
    println!("Dica: se o bug so aparece depois de varios minutos parado, mantenha a espera longa (--idle 300); para um teste rapido use --idle 30.");

    for t in 1..=trials {
        println!("\n=== Tentativa {t}/{trials} ===");
        println!("Deixe o mouse PARADO por {idle} s (nao encoste nele; pode olhar o celular :)");
        let mut quiet = Instant::now();
        let mut last_printed = u64::MAX;
        let mut next_ble = Instant::now();
        loop {
            if !drain(&rx, &mut names).is_empty() {
                if quiet.elapsed() > Duration::from_secs(1) {
                    println!("  (movimento detectado: a contagem recomeca)");
                }
                quiet = Instant::now();
            }
            if Instant::now() >= next_ble {
                next_ble = Instant::now() + Duration::from_millis(250);
                poll_ble(&mut ble_log, &mut last_conn, &mut last_info);
            }
            let q = quiet.elapsed().as_secs();
            if q % 10 == 0 && q != last_printed {
                last_printed = q;
                println!("  parado ha {q} s de {idle} s");
                flush();
            }
            if q >= idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        print!("\x07");
        println!("\n>>> PRONTO! Comece a mover o mouse para a DIREITA (movimento largo e firme). A sequencia comeca sozinha no primeiro movimento.");
        println!(">>> A cada 1,5 s eu tocarei um bipe e trocarei o sentido: DIREITA, ESQUERDA, DIREITA, ESQUERDA... Siga os avisos.");
        flush();

        let wait_start = Instant::now();
        let mut moves: Vec<btdiag::Move> = Vec::new();
        while moves.is_empty() && wait_start.elapsed() < Duration::from_secs(120) {
            moves = drain(&rx, &mut names);
            poll_ble(&mut ble_log, &mut last_conn, &mut last_info);
            std::thread::sleep(Duration::from_millis(2));
        }
        if moves.is_empty() {
            println!("Nenhum movimento em 120 s: tentativa ignorada.");
            unclear += 1;
            continue;
        }
        let first_us = moves[0].t_us;
        let i0 = Instant::now();
        let mut samples: Vec<(u64, i64, i64)> = vec![(0, cursor().0, cursor().1)];
        let mut cued = 0usize;
        let total = Duration::from_millis(1500 * 6 + 300);
        println!("  >> DIREITA  ->");
        while i0.elapsed() < total {
            moves.extend(drain(&rx, &mut names));
            let (x, y) = cursor();
            samples.push((i0.elapsed().as_micros() as u64, x, y));
            let want = (i0.elapsed().as_millis() / 1500) as usize;
            if want > cued && want < 6 {
                cued = want;
                print!("\x07");
                println!("  >> {}", if cued % 2 == 0 { "DIREITA  ->" } else { "<-  ESQUERDA" });
                flush();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        moves.extend(drain(&rx, &mut names));

        let segs = btdiag::direction_segments(&moves, first_us, 1_500_000, 6, 400_000, 100_000);
        let cur_at = |us: u64| samples.iter().min_by_key(|s| s.0.abs_diff(us)).map(|s| s.1).unwrap_or(0);
        let states = btdiag::classify_segments(&segs);
        let head = " trecho | pedido   | relatorios | dx bruto | cursor dx | resultado";
        println!("\n{head}");
        report.push_str(&format!("\n--- Tentativa {t} ---\n{head}\n"));
        let mut cursor_along = Vec::new();
        for (i, sg) in segs.iter().enumerate() {
            let cdx = cur_at((i as u64 + 1) * 1_500_000 - 100_000) - cur_at(i as u64 * 1_500_000 + 400_000);
            cursor_along.push(cdx * sg.expected);
            let st = match states.as_ref().map(|v| v[i]) {
                Some(btdiag::SegState::Ok) => "ok",
                Some(btdiag::SegState::Inverted) => "INVERTIDO",
                Some(btdiag::SegState::Weak) => "fraco",
                None => "-",
            };
            let line = format!(
                "   {}    | {} | {:>10} | {:>8} | {:>9} | {}",
                i + 1,
                if sg.expected > 0 { "direita " } else { "esquerda" },
                sg.reports,
                sg.dx,
                cdx,
                st
            );
            println!("{line}");
            report.push_str(&line);
            report.push('\n');
        }
        let verdict = match &states {
            None => {
                unclear += 1;
                "Sem conclusao: o movimento foi pequeno demais ou nao seguiu os bipes. Repita com movimentos largos e firmes.".to_string()
            }
            Some(st) => {
                let inv: Vec<usize> = st.iter().enumerate().filter(|(_, s)| **s == btdiag::SegState::Inverted).map(|(i, _)| i + 1).collect();
                let wk: Vec<usize> = st.iter().enumerate().filter(|(_, s)| **s == btdiag::SegState::Weak).map(|(i, _)| i + 1).collect();
                if !inv.is_empty() {
                    if inv.iter().any(|i| *i <= 2) {
                        inverted += 1;
                        format!(
                            "INVERTIDO logo apos acordar, nos trechos {inv:?}: o mouse mandou o sentido contrario ao pedido (com o cursor seguindo os relatorios). Isso e compativel com o bug."
                        )
                    } else {
                        weak += 1;
                        format!("Inversao isolada nos trechos {inv:?}, longe do despertar: provavelmente voce ainda estava trocando de direcao; nao e evidencia do bug.")
                    }
                } else if !wk.is_empty() {
                    weak += 1;
                    format!("FRACO nos trechos {wk:?} (pouco movimento), sem inversao.")
                } else {
                    good += 1;
                    "NORMAL: todos os trechos no sentido certo.".to_string()
                }
            }
        };
        println!("{verdict}");
        report.push_str(&format!("{verdict}\n"));
        let _ = std::fs::write(&report_path, &report); // salva a cada tentativa: nada se perde se voce interromper
        flush();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);

    report.push_str("\n== Eventos da conexao BLE durante o teste ==\n");
    if ble_log.is_empty() {
        report.push_str("nenhuma mudanca de conexao ou de parametros\n");
    }
    for l in &ble_log {
        report.push_str(l);
        report.push('\n');
    }
    let summary = format!("\n=== RESUMO: {trials} tentativa(s): {inverted} com inversao, {weak} fracas, {good} normais, {unclear} sem conclusao. Eventos BLE durante o teste: {} ===\n", ble_log.len());
    println!("{summary}");
    report.push_str(&summary);
    usage::event("teste guiado bluetooth", &format!("espera {idle} s: {inverted} inversoes, {weak} fracas, {good} normais, {unclear} sem conclusao, {} eventos BLE", ble_log.len()));
    std::fs::write(&report_path, &report)?;
    println!("Relatorio salvo em {}", report_path.display());
    Ok(())
}

#[cfg(not(windows))]
fn btguided_cmd(_: u32, _: u64, _: &str) -> Result<()> {
    bail!("o teste guiado so esta implementado para Windows")
}

#[cfg(windows)]
fn btdiag_cmd(secs: u64, name: &str) -> Result<()> {
    use m815_rs::{
        ble, btdiag,
        pollrate::capture::{self, Msg},
        usage,
    };
    use std::collections::HashMap;
    use std::io::Write;
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::{Duration, Instant};

    let devs = ble::find(name)?;
    let found = devs
        .iter()
        .find(|d| d.connected)
        .or(devs.first())
        .with_context(|| format!("nenhum mouse Bluetooth pareado com '{name}' no nome"))?;
    let dev = ble::open(found.address)?;
    println!(
        "Mouse Bluetooth: {} ({:012X}) | {}",
        found.name,
        found.address,
        if ble::is_connected(&dev) { "conectado" } else { "DESCONECTADO agora" }
    );
    println!("Gravando por {secs} s. Use o mouse normalmente, com pausas de uns 10 s sem mexer, e mexa de novo (repita varias vezes).");
    println!("Quando o mouse 'bugar', anote a hora: ela aparece nas linhas abaixo.\n");

    let stop = Arc::new(AtomicBool::new(false));
    let rx = capture::start(stop.clone());
    let t0 = Instant::now();
    let mut names: HashMap<isize, String> = HashMap::new();
    let mut moves: Vec<btdiag::Move> = Vec::new();
    let mut timeline: Vec<(f64, String)> = Vec::new();
    let mut last_conn = ble::is_connected(&dev);
    let mut last_info = ble::conn_info(&dev);
    let mut last_move_us: Option<u64> = None;
    let note = |t: f64, s: String, tl: &mut Vec<(f64, String)>| {
        println!("[{t:8.2}s] {s}");
        let _ = std::io::stdout().flush();
        tl.push((t, s));
    };
    match last_info {
        Some(i) => note(0.0, format!("parametros BLE: intervalo {:.2} ms, latencia {} eventos, timeout {} ms", i.interval_ms, i.latency, i.timeout_ms), &mut timeline),
        None => note(0.0, "parametros BLE indisponiveis (precisa do Windows 11 22H2+ e do mouse conectado)".into(), &mut timeline),
    }
    let mut next_poll = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        while let Ok(m) = rx.recv_timeout(Duration::from_millis(5)) {
            match m {
                Msg::Device { handle, name } => {
                    names.insert(handle, name);
                }
                Msg::Sample { handle, t_us, dx, dy, flags } => {
                    let n = names.get(&handle).map(|s| s.to_ascii_uppercase()).unwrap_or_default();
                    if !(n.contains("VID&0225A7") || n.contains("00001812")) {
                        continue; // outro mouse (cabo, touchpad...)
                    }
                    if last_move_us.map_or(true, |l| t_us.saturating_sub(l) >= 2_000_000) {
                        let idle = last_move_us.map(|l| (t_us - l) as f64 / 1e6);
                        let msg = match idle {
                            Some(i) => format!("movimento retomado depois de {i:.1} s parado (primeiro relatorio: dx={dx} dy={dy})"),
                            None => format!("primeiro movimento (dx={dx} dy={dy})"),
                        };
                        note(t_us as f64 / 1e6, msg, &mut timeline);
                    }
                    last_move_us = Some(t_us);
                    moves.push(btdiag::Move { t_us, dx, dy, flags });
                }
            }
        }
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + Duration::from_millis(200);
            let t = t0.elapsed().as_secs_f64();
            let c = ble::is_connected(&dev);
            if c != last_conn {
                last_conn = c;
                note(t, format!("BLE {}", if c { "CONECTADO" } else { "DESCONECTADO" }), &mut timeline);
            }
            let info = ble::conn_info(&dev);
            if info != last_info {
                if let Some(i) = info {
                    note(t, format!("parametros BLE mudaram: intervalo {:.2} ms, latencia {} eventos, timeout {} ms", i.interval_ms, i.latency, i.timeout_ms), &mut timeline);
                }
                last_info = info;
            }
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);

    let eps = btdiag::episodes(&moves, 2_000_000);
    let mut report = String::new();
    report.push_str(&format!(
        "Diagnostico Bluetooth M815 | {} | mouse: {} | {} relatorios de movimento\n\n",
        usage::fmt_local(usage::now()),
        found.name,
        moves.len()
    ));
    report.push_str("== Conclusoes automaticas ==\n");
    for v in btdiag::verdict(&eps) {
        report.push_str(&format!("- {v}\n"));
    }
    report.push_str("\n== Episodios (movimento retomado depois de pausa >= 2 s) ==\n");
    for (i, e) in eps.iter().enumerate() {
        report.push_str(&format!(
            "#{} t={:.1}s parado antes={} | {} relatorios | taxa por segundo (0-1,1-2,2-3 s): {:.0}/{:.0}/{:.0} | normal depois: {} | maior pausa nos 3 primeiros s: {:.0} ms | maior deslocamento: {} | colados: {} | trocas de sinal ini/depois: {}/{} | flags: {:?}\n   primeiros relatorios (ms, dx, dy): {}\n",
            i + 1,
            e.start_us as f64 / 1e6,
            e.idle_before_s.map(|s| format!("{s:.1}s")).unwrap_or("-".into()),
            e.count,
            e.rate_by_sec[0],
            e.rate_by_sec[1],
            e.rate_by_sec[2],
            e.steady_rate.map(|r| format!("{r:.0} Hz")).unwrap_or("-".into()),
            e.max_gap_ms,
            e.max_abs,
            e.bursts_first,
            e.flips_first,
            e.flips_later,
            e.flags_seen,
            e.first.iter().map(|(t, x, y)| format!("({t:.0},{x},{y})")).collect::<Vec<_>>().join(" ")
        ));
    }
    report.push_str("\n== Linha do tempo da conexao ==\n");
    for (t, s) in &timeline {
        report.push_str(&format!("[{t:8.2}s] {s}\n"));
    }
    let ts = usage::now();
    let dir = usage::data_dir();
    std::fs::create_dir_all(&dir)?;
    let txt = dir.join(format!("bt-diag-{ts}.txt"));
    let csv = dir.join(format!("bt-diag-{ts}-movimento.csv"));
    std::fs::write(&txt, &report)?;
    let mut c = String::from("t_ms,dx,dy,flags\n");
    for m in &moves {
        c.push_str(&format!("{:.3},{},{},{}\n", m.t_us as f64 / 1000.0, m.dx, m.dy, m.flags));
    }
    std::fs::write(&csv, c)?;
    usage::event("diagnostico bluetooth", &format!("{} relatorios, {} episodios", moves.len(), eps.len()));
    println!("\n{report}\nSalvo em:\n  {}\n  {}", txt.display(), csv.display());
    Ok(())
}

#[cfg(not(windows))]
fn btdiag_cmd(_: u64, _: &str) -> Result<()> {
    bail!("o diagnostico Bluetooth so esta implementado para Windows")
}

/// Executa a mesma thread de comunicacao da interface, mas so imprime o que acontece (e ela grava os registros).
fn log_cmd() -> Result<()> {
    use m815_rs::usage;
    use m815_rs::worker::{self, Event};
    println!("Registrando em {}
Ctrl+C para encerrar. Deixe o mouse conectado por Bluetooth, dongle ou cabo.", usage::data_dir().display());
    usage::event("registro iniciado", "m815 log");
    let (h, _usb) = worker::spawn(|| {}, None);
    loop {
        let ts = usage::fmt_local(usage::now());
        {
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
        match h.rx.recv() {
            Ok(Event::Connected { conn, battery, online, .. }) => {
                println!("{ts}  conectado {conn:?} online={online} bateria={:?}", battery.map(|b| b.level));
            }
            Ok(Event::Battery(b)) => println!("{ts}  bateria {}%{} {} mV", b.level, if b.charging { " (carregando)" } else { "" }, b.millivolts),
            Ok(Event::Ble(Some((n, l)))) => println!("{ts}  bluetooth {n}: {l}%"),
            Ok(Event::Ble(None)) => println!("{ts}  bluetooth: mouse nao conectado"),
            Ok(Event::Online { online, .. }) => println!("{ts}  mouse {}", if online { "online" } else { "offline" }),
            Ok(Event::Disconnected) => println!("{ts}  desconectado"),
            Ok(Event::DongleWaiting { .. }) => println!("{ts}  dongle encontrado, mouse nao responde (mova o mouse)"),
            Ok(_) => {}
            Err(_) => return Ok(()),
        }
    }
}

#[cfg(windows)]
fn pollrate_cmd(secs: u64) -> Result<()> {
    use m815_rs::pollrate::{self, capture::Msg};
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicBool, Arc};
    let stop = Arc::new(AtomicBool::new(false));
    let rx = pollrate::capture::start(stop.clone());
    println!("MOVA o mouse em circulos rapidos por {secs} s...");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut names: HashMap<isize, String> = HashMap::new();
    let mut samples: HashMap<isize, Vec<u64>> = HashMap::new();
    while std::time::Instant::now() < end {
        match rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(Msg::Device { handle, name }) => {
                names.insert(handle, name);
            }
            Ok(Msg::Sample { handle, t_us, .. }) => samples.entry(handle).or_default().push(t_us),
            Err(_) => {}
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    if samples.is_empty() {
        println!("nenhum movimento capturado.");
        return Ok(());
    }
    let mut list: Vec<_> = samples.into_iter().collect();
    list.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (h, ts) in list {
        println!("
{}  ({} relatorios)", names.get(&h).map(String::as_str).unwrap_or("?"), ts.len());
        match pollrate::analyze(&ts) {
            Some(s) => println!(
                "  taxa medida: {:.0} Hz (mais proxima: {} Hz)   pico em 1 s: {:.0} Hz   95% dos intervalos ate {:.2} ms   pior pausa: {:.1} ms",
                s.median_hz, pollrate::nearest_standard(s.median_hz), s.peak_hz, 1000.0 / s.slow_hz, s.worst_gap_ms
            ),
            None => println!("  poucos dados: mova o mouse mais e mais rapido"),
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn pollrate_cmd(_: u64) -> Result<()> {
    bail!("o teste de polling so esta implementado para Windows")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn dump_packets(c: &mut Client<HidTransport>, secs: u64) -> Result<()> {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut n = 0;
    while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
        if let Some(p) = c.t.recv(left.min(std::time::Duration::from_millis(250)))? {
            n += 1;
            println!("<- {}   cmd={:#04x} addr={:#06x} len={} dados={}", hex(&p.0), p.cmd(), p.addr(), p.len(), hex(p.data()));
        }
    }
    println!("{n} pacote(s)");
    Ok(())
}

fn backup_path() -> PathBuf {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    PathBuf::from(format!("m815-backup-{t}.bin"))
}

/// Abre o mouse, ativa o "modo driver" e garante que ele seja desativado ao final, mesmo com erro.
fn with_client<R>(f: impl FnOnce(&mut Client<HidTransport>) -> Result<R>) -> Result<R> {
    let mut c = Client::new(HidTransport::open_first()?);
    c.set_pc_driver_status(true).context("o mouse nao respondeu (esta ligado por cabo/dongle?)")?;
    let r = f(&mut c);
    let _ = c.set_pc_driver_status(false);
    r
}

/// Le `0..end`, aplica `edit`, grava so o que mudou, confere lendo de volta e salva um backup antes.
fn modify(end: usize, edit: impl FnOnce(&mut Flash) -> Result<()>) -> Result<()> {
    with_client(|c| {
        if c.t.pid == device::PID_DONGLE && !c.online()? {
            bail!("o mouse nao esta conectado ao dongle: ligue-o no modo 2.4G (ou use o cabo) para gravar");
        }
        let old = c.read_flash(end)?;
        let mut new = old.clone();
        edit(&mut new)?;
        let n = new.diff_chunks_upto(&old, end).len();
        if n == 0 {
            println!("nada a alterar");
            return Ok(());
        }
        let path = backup_path();
        std::fs::write(&path, &old.0[..end])?;
        c.write_flash(&new, &old, end)?;
        let back = c.read_flash(end)?;
        if back.0[..end] != new.0[..end] {
            bail!("a leitura de volta nao confere com o que foi gravado; backup anterior em {}", path.display());
        }
        println!("{n} pacote(s) gravado(s) e conferido(s). Backup: {}", path.display());
        Ok(())
    })
}

fn info<T: Transport>(c: &mut Client<T>) -> Result<()> {
    let online = c.online()?;
    println!("mouse online: {}", if online { "sim" } else { "NAO (dongle sem mouse conectado; os dados abaixo sao do cache do dongle)" });
    if online {
        println!("firmware: {}", c.version()?);
        let b = c.battery()?;
        println!("bateria:  {}%{} ({} mV)", b.level, if b.charging { " carregando" } else { "" }, b.millivolts);
        println!("perfil:   {}", c.current_config()?);
    }
    let f = match c.read_flash(SHORTCUT_END) {
        Ok(f) => f,
        Err(e) if !online => {
            println!("configuracao: indisponivel ({e}). Mova o mouse para acorda-lo, confira se esta no modo 2.4G ou use o cabo.");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let rate = f.get(Field::ReportRate);
    println!("polling:  {} Hz", report_rate_hz(rate).map(|h| h.to_string()).unwrap_or(format!("? ({rate})")));
    println!("debounce: {} ms   motion sync: {}   angle snapping: {}   ripple: {}", f.get(Field::KeyDebounce),
        f.get(Field::MotionSync), f.get(Field::LinearCorrection), f.get(Field::Ripple));
    print_dpi(&f);
    let l = f.dpi_led();
    println!("LED DPI:  modo {} brilho {} velocidade {} ativo {}", l.mode, l.brightness, l.breath_speed, l.enable);
    let b = f.led_bar();
    println!("LED barra: modo {} rgb {:?} velocidade {} brilho {} ativo {}", b.mode, b.rgb, b.speed, b.brightness, b.enable);
    print_keys(&f);
    Ok(())
}

fn print_dpi(f: &Flash) {
    let n = f.get(Field::MaxDpi) as usize;
    let cur = f.get(Field::CurrentDpi) as usize;
    println!("DPI: {n} estagio(s) ativo(s), atual = {}", cur + 1);
    for i in 0..DPI_MAX_STAGES as usize {
        let s = f.dpi_stage(i);
        let v = dpi::decode(s.x, s.ex).map(|d| d.to_string()).unwrap_or_else(|| format!("?(x={:#04x})", s.x));
        println!("  {}{} {:>6}  rgb({},{},{}){}", i + 1, if i == cur { "*" } else { " " }, v, s.rgb[0], s.rgb[1], s.rgb[2],
            if i >= n { "  (inativo)" } else { "" });
    }
}

fn dpi_cmd(d: DpiCmd) -> Result<()> {
    let stage_idx = |s: usize| -> Result<usize> {
        if (1..=DPI_MAX_STAGES as usize).contains(&s) { Ok(s - 1) } else { bail!("estagio deve ser de 1 a {DPI_MAX_STAGES}") }
    };
    match d {
        DpiCmd::List => with_client(|c| {
            print_dpi(&c.read_flash(CONFIG_END)?);
            Ok(())
        }),
        DpiCmd::Set { stage, dpi: v } => {
            let i = stage_idx(stage)?;
            let (code, ex) = dpi::encode(v).with_context(|| {
                format!("DPI invalido: {v} (50 a 10000 em passos de 50; 10100 a 12000 em passos de 100)")
            })?;
            modify(CONFIG_END, |f| {
                let mut s = f.dpi_stage(i);
                s = DpiStage { x: code, y: code, ex, rgb: s.rgb };
                f.set_dpi_stage(i, s);
                Ok(())
            })
        }
        DpiCmd::Count { n } => {
            if !(1..=DPI_MAX_STAGES).contains(&n) {
                bail!("a quantidade deve ser de 1 a {DPI_MAX_STAGES}");
            }
            modify(CONFIG_END, |f| {
                f.set(Field::MaxDpi, n);
                if f.get(Field::CurrentDpi) >= n {
                    f.set(Field::CurrentDpi, 0);
                }
                Ok(())
            })
        }
        DpiCmd::Select { stage } => {
            let i = stage_idx(stage)? as u8;
            modify(CONFIG_END, |f| {
                if i >= f.get(Field::MaxDpi) {
                    bail!("estagio {stage} esta inativo (ajuste com `dpi count`)");
                }
                f.set(Field::CurrentDpi, i);
                Ok(())
            })
        }
        DpiCmd::Color { stage, r, g, b } => {
            let i = stage_idx(stage)?;
            modify(CONFIG_END, |f| {
                let mut s = f.dpi_stage(i);
                s.rgb = [r, g, b];
                f.set_dpi_stage(i, s);
                Ok(())
            })
        }
    }
}

fn led_cmd(l: LedCmd) -> Result<()> {
    match l {
        LedCmd::Dpi { mode, brightness, speed, enable } => modify(CONFIG_END, |f| {
            let c = f.dpi_led();
            f.set_dpi_led(DpiLed {
                mode: mode.unwrap_or(c.mode),
                brightness: brightness.unwrap_or(c.brightness),
                breath_speed: speed.unwrap_or(c.breath_speed),
                enable: enable.unwrap_or(c.enable),
            });
            Ok(())
        }),
        LedCmd::Bar { mode, rgb, speed, brightness, enable } => modify(CONFIG_END, |f| {
            let c = f.led_bar();
            f.set_led_bar(LedBar {
                mode: mode.unwrap_or(c.mode),
                rgb: rgb.map(|v| [v[0], v[1], v[2]]).unwrap_or(c.rgb),
                speed: speed.unwrap_or(c.speed),
                brightness: brightness.unwrap_or(c.brightness),
                enable: enable.unwrap_or(c.enable),
            });
            Ok(())
        }),
    }
}

fn parse_key(s: &str) -> Result<KeyAction> {
    let parts: Vec<&str> = s.split(':').collect();
    let num = |i: usize| -> Result<u8> {
        parts.get(i).context("parametro faltando")?.parse::<u8>().context("numero invalido")
    };
    Ok(match parts[0] {
        "off" => KeyAction::Off,
        "mouse" => KeyAction::Mouse(
            macros::mouse_mask(parts.get(1).copied().unwrap_or("")).context("botao: left|right|middle|back|forward")? as u8,
        ),
        "dpi" => match parts.get(1).copied() {
            Some("loop") => KeyAction::Dpi(DpiKey::Loop),
            Some("add") => KeyAction::Dpi(DpiKey::Add),
            Some("dec") => KeyAction::Dpi(DpiKey::Dec),
            _ => bail!("dpi:loop|add|dec"),
        },
        "scroll" => match parts.get(1).copied() {
            Some("left") => KeyAction::ScrollLR { right: false },
            Some("right") => KeyAction::ScrollLR { right: true },
            Some("up") => KeyAction::ScrollUD { down: false },
            Some("down") => KeyAction::ScrollUD { down: true },
            _ => bail!("scroll:left|right|up|down"),
        },
        "fire" => {
            let (interval, times) = (num(1)?, num(2)?);
            if interval < 10 || times > 3 {
                bail!("fire:INTERVALO(10-255):VEZES(0-3)");
            }
            KeyAction::Fire { interval, times }
        }
        "combo" => KeyAction::Combo,
        "media" => {
            let name = parts.get(1).copied().unwrap_or("").to_lowercase();
            let hit = keyfn::MEDIA_KEYS.iter().find(|(n, c)| n.to_lowercase() == name || format!("{c:#x}") == name);
            KeyAction::Media(hit.map(|(_, c)| *c).with_context(|| {
                format!("midia desconhecida; opcoes: {}", keyfn::MEDIA_KEYS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))
            })?)
        }
        "macro" => {
            let id = num(1)?;
            if id > 15 {
                bail!("macro ID de 0 a 15");
            }
            let repeat = match parts.get(2).copied() {
                None => MacroRepeat::Times(1),
                Some("hold") => MacroRepeat::WhileHeld,
                Some("until-press") => MacroRepeat::UntilThisKey,
                Some("until-any") => MacroRepeat::UntilAnyKey,
                Some(n) => MacroRepeat::Times(n.parse().context("repeticoes: 1-250, hold, until-press ou until-any")?),
            };
            KeyAction::Macro { id, repeat }
        }
        "rate" => KeyAction::PollingRate,
        "profile" => KeyAction::Profile,
        "dpilock" => KeyAction::DpiLock(parts.get(1).context("parametro faltando")?.parse().context("dpi invalido")?),
        "light-toggle" => KeyAction::LightToggle,
        "light-effect" => KeyAction::LightEffect,
        other => bail!("acao desconhecida: {other}"),
    })
}

fn print_keys(f: &Flash) {
    println!("Botoes:");
    for (i, name, _) in keyfn::PHYSICAL_KEYS {
        println!("  {:>2}  {:<18} {}", i, name, KeyAction::from_key(f.key(*i)).label());
    }
}

fn key_cmd(k: KeyCmd) -> Result<()> {
    match k {
        KeyCmd::List => with_client(|c| {
            print_keys(&c.read_flash(CONFIG_END)?);
            Ok(())
        }),
        KeyCmd::Set { slot, action, combo } => {
            if !keyfn::PHYSICAL_KEYS.iter().any(|(i, ..)| *i == slot) {
                bail!(
                    "posicao {slot} nao e um botao do M815; use: {}",
                    keyfn::PHYSICAL_KEYS.iter().map(|(i, ..)| i.to_string()).collect::<Vec<_>>().join(", ")
                );
            }
            let act = parse_key(&action)?;
            // combo (ate 3 teclas) e midia dependem do atalho de mesmo indice
            let shortcut = match act {
                KeyAction::Combo => {
                    let spec = combo.as_deref().context("use --combo ctrl+c (ate 3 teclas)")?;
                    let keys = spec.split('+').map(macros::lookup_key).collect::<Result<Vec<_>, _>>()?;
                    Some(keyfn::combo_shortcut(&keys).context("a combinacao precisa de 1 a 3 teclas")?)
                }
                KeyAction::Media(code) => Some(keyfn::media_shortcut(code)),
                _ => None,
            };
            let sc_off = flash::OFF_SHORTCUTS + slot * macros::SHORTCUT_SIZE;
            let end = if shortcut.is_some() { sc_off + macros::SHORTCUT_SIZE } else { CONFIG_END };
            modify(end, |f| {
                f.set_key(slot, act.to_key());
                if let Some(sc) = &shortcut {
                    f.0[sc_off..sc_off + macros::SHORTCUT_SIZE].copy_from_slice(&sc.encode()?);
                }
                if !keyfn::has_left_button(f) {
                    bail!("e preciso manter ao menos um botao esquerdo (o software oficial tambem exige)");
                }
                Ok(())
            })
        }
    }
}

fn macro_cmd(m: MacroCmd) -> Result<()> {
    let check = |s: usize| if s < 16 { Ok(s) } else { bail!("posicao de 0 a 15") };
    let range = |s: usize| flash::OFF_MACROS + s * macros::MACRO_SIZE;
    match m {
        MacroCmd::List => with_client(|c| {
            let f = c.read_flash(FLASH_SIZE)?;
            for s in 0..16 {
                let o = range(s);
                match Macro::decode(&f.0[o..o + macros::MACRO_SIZE]) {
                    Some(m) => println!("{s:>2}  {}  ({} acoes)", m.name, m.actions.len()),
                    None => println!("{s:>2}  (vazia)"),
                }
            }
            Ok(())
        }),
        MacroCmd::Show { slot } => with_client(|c| {
            let o = range(check(slot)?);
            let f = c.read_flash(o + macros::MACRO_SIZE)?;
            let m = Macro::decode(&f.0[o..o + macros::MACRO_SIZE]).context("macro vazia")?;
            println!("{}", m.name);
            for a in m.actions {
                println!("  {:?} {:?} {:#06x}  +{} ms", a.state, a.kind, a.code, a.delay);
            }
            Ok(())
        }),
        MacroCmd::Set { slot, name, script } => {
            let o = range(check(slot)?);
            let text = std::fs::read_to_string(&script)?;
            let bytes = Macro::from_script(&name, &text)?.encode()?;
            modify(o + macros::MACRO_SIZE, move |f| {
                f.0[o..o + macros::MACRO_SIZE].copy_from_slice(&bytes);
                Ok(())
            })
        }
        MacroCmd::Delete { slot } => {
            let o = range(check(slot)?);
            modify(o + macros::MACRO_SIZE, move |f| {
                f.0[o..o + macros::MACRO_SIZE].fill(0xFF);
                Ok(())
            })
        }
    }
}

fn shortcut_cmd(s: ShortcutCmd) -> Result<()> {
    let check = |s: usize| if s < 16 { Ok(s) } else { bail!("posicao de 0 a 15") };
    let range = |s: usize| flash::OFF_SHORTCUTS + s * macros::SHORTCUT_SIZE;
    match s {
        ShortcutCmd::List => with_client(|c| {
            let f = c.read_flash(SHORTCUT_END)?;
            for s in 0..16 {
                let o = range(s);
                match Shortcut::decode(&f.0[o..o + macros::SHORTCUT_SIZE]) {
                    Some(sc) => println!("{s:>2}  {} acoes", sc.actions.len()),
                    None => println!("{s:>2}  (vazio)"),
                }
            }
            Ok(())
        }),
        ShortcutCmd::Set { slot, script } => {
            let o = range(check(slot)?);
            let actions = macros::parse_script(&script.replace(',', "\n"))?;
            let bytes = Shortcut { actions }.encode()?;
            modify(o + macros::SHORTCUT_SIZE, move |f| {
                f.0[o..o + macros::SHORTCUT_SIZE].copy_from_slice(&bytes);
                Ok(())
            })
        }
        ShortcutCmd::Delete { slot } => {
            let o = range(check(slot)?);
            modify(o + macros::SHORTCUT_SIZE, move |f| {
                f.0[o..o + macros::SHORTCUT_SIZE].fill(0xFF);
                Ok(())
            })
        }
    }
}

#[cfg(windows)]
fn ble_battery(name: &str, address: Option<&str>) -> Result<()> {
    use m815_rs::ble;
    let addr = match address {
        Some(a) => ble::parse_address(a)?,
        None => {
            let found = ble::find(name)?;
            let dev = found
                .iter()
                .find(|d| d.connected)
                .or(found.first())
                .with_context(|| format!("nenhum dispositivo BLE pareado com '{name}' no nome"))?;
            println!("{} ({:012X}){}", dev.name, dev.address, if dev.connected { "" } else { " [desconectado]" });
            dev.address
        }
    };
    println!("bateria: {}%", ble::read_battery(addr)?);
    Ok(())
}

#[cfg(not(windows))]
fn ble_battery(_: &str, _: Option<&str>) -> Result<()> {
    bail!("leitura de bateria por BLE so esta implementada para Windows")
}
