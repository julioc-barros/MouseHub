//! Registro de uso e de bateria, em arquivos CSV em `%APPDATA%\m815`:
//! - `battery-log.csv`: `epoch,datetime,source,level,charging,millivolts` (uma linha a cada mudanca de nivel e a cada 5 min)
//! - `usage-log.csv`: `epoch,datetime,event,detail` (conexoes, mouse online/offline, gravacoes, testes)
//!
//! A analise de ciclos mede quanto tempo a bateria realmente dura (da carga ate o nivel atual).
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const HEARTBEAT_SECS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Usb,
    Dongle,
    Ble,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Usb => "cabo",
            Source::Dongle => "dongle",
            Source::Ble => "bluetooth",
        }
    }
    fn parse(s: &str) -> Option<Source> {
        Some(match s {
            "cabo" => Source::Usb,
            "dongle" => Source::Dongle,
            "bluetooth" => Source::Ble,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatterySample {
    pub ts: u64,
    pub source: Source,
    pub level: u8,
    pub charging: bool,
    pub millivolts: u16,
}

/// Pasta de dados. `M815_DATA_DIR` a substitui (usado pelos testes, para nunca tocar nos dados reais).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("M815_DATA_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("m815")
}

pub fn battery_log_path() -> PathBuf {
    data_dir().join("battery-log.csv")
}

pub fn usage_log_path() -> PathBuf {
    data_dir().join("usage-log.csv")
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Data/hora local legivel (`2026-10-15 16:25:03`).
pub fn fmt_local(epoch: u64) -> String {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        let ticks = (epoch + 11_644_473_600) * 10_000_000; // 1601 -> 1970
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        // SAFETY: ponteiros validos para structs locais.
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc).is_ok() && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok() {
                return format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                    local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
                );
            }
        }
    }
    fmt_utc(epoch)
}

pub fn fmt_utc(epoch: u64) -> String {
    let (days, rem) = ((epoch / 86400) as i64, epoch % 86400);
    // algoritmo de Howard Hinnant (dias desde 1970 -> data civil)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    match (d, h) {
        (0, 0) => format!("{m} min {}s", secs % 60),
        (0, _) => format!("{h} h {m:02} min"),
        _ => format!("{d} d {h} h {m:02} min"),
    }
}

fn append_line(path: &PathBuf, header: &str, line: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir())?;
    let new = !path.exists() || std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true);
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    if new {
        writeln!(f, "{header}")?;
    }
    writeln!(f, "{line}")
}

static LAST_LOGGED: Mutex<Option<BatterySample>> = Mutex::new(None);

/// Grava a amostra se o nivel/carga/fonte mudou ou se passaram 5 min desde a ultima. Retorna true se gravou.
pub fn log_battery(s: BatterySample) -> bool {
    let mut last = LAST_LOGGED.lock().unwrap();
    let due = match *last {
        None => true,
        Some(l) => l.level != s.level || l.charging != s.charging || l.source != s.source || s.ts.saturating_sub(l.ts) >= HEARTBEAT_SECS,
    };
    if !due {
        return false;
    }
    let line = format!("{},{},{},{},{},{}", s.ts, fmt_local(s.ts), s.source.as_str(), s.level, s.charging as u8, s.millivolts);
    if append_line(&battery_log_path(), "epoch,datetime,source,level,charging,millivolts", &line).is_ok() {
        *last = Some(s);
        true
    } else {
        false
    }
}

/// Registra um evento de uso (conexao, gravacao, teste...). Virgulas e quebras de linha do texto sao trocadas.
pub fn event(kind: &str, detail: &str) {
    let ts = now();
    let clean = detail.replace(['\n', '\r'], " | ").replace(',', ";");
    let _ = append_line(&usage_log_path(), "epoch,datetime,event,detail", &format!("{ts},{},{kind},{clean}", fmt_local(ts)));
}

pub fn read_battery_log() -> Vec<BatterySample> {
    let Ok(text) = std::fs::read_to_string(battery_log_path()) else { return vec![] };
    parse_battery_csv(&text)
}

pub fn parse_battery_csv(text: &str) -> Vec<BatterySample> {
    let mut v: Vec<BatterySample> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split(',').collect();
            Some(BatterySample {
                ts: c.first()?.parse().ok()?,
                source: Source::parse(c.get(2)?)?,
                level: c.get(3)?.parse().ok()?,
                charging: *c.get(4)? == "1",
                millivolts: c.get(5)?.parse().ok()?,
            })
        })
        .collect();
    v.sort_by_key(|s| s.ts);
    v
}

pub fn read_usage_log(max: usize) -> Vec<(u64, String, String)> {
    let Ok(text) = std::fs::read_to_string(usage_log_path()) else { return vec![] };
    let mut v: Vec<(u64, String, String)> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut it = l.splitn(4, ',');
            let ts = it.next()?.parse().ok()?;
            it.next()?;
            Some((ts, it.next()?.to_string(), it.next().unwrap_or("").to_string()))
        })
        .collect();
    let n = v.len();
    v.drain(..n.saturating_sub(max));
    v
}

/// Um ciclo de descarga: da ultima carga (ou do primeiro registro) ate a ultima amostra, sem recarga no meio.
#[derive(Clone, Debug, PartialEq)]
pub struct Cycle {
    pub start_ts: u64,
    pub end_ts: u64,
    pub start_level: u8,
    pub end_level: u8,
    pub samples: usize,
    /// tempo (segundos) em que o nivel passou a ser X, para cada nivel visto (maior para menor)
    pub steps: Vec<(u8, u64)>,
}

impl Cycle {
    pub fn duration(&self) -> u64 {
        self.end_ts.saturating_sub(self.start_ts)
    }
    pub fn drop(&self) -> u8 {
        self.start_level.saturating_sub(self.end_level)
    }
    /// % por hora; precisa de ao menos 1 ponto percentual e 10 minutos para ser confiavel.
    pub fn rate_per_hour(&self) -> Option<f64> {
        (self.drop() >= 1 && self.duration() >= 600).then(|| self.drop() as f64 * 3600.0 / self.duration() as f64)
    }
    /// Duracao total estimada (100% -> 0%), em segundos, por extrapolacao linear.
    pub fn projected_total_secs(&self) -> Option<u64> {
        self.rate_per_hour().map(|r| (100.0 / r * 3600.0) as u64)
    }
    /// Tempo restante estimado desde `end_level` ate 0%.
    pub fn projected_remaining_secs(&self) -> Option<u64> {
        self.rate_per_hour().map(|r| (self.end_level as f64 / r * 3600.0) as u64)
    }
    /// Ciclo "completo" medido: comecou perto de 100% e chegou perto de 0%.
    pub fn is_full(&self) -> bool {
        self.start_level >= 95 && self.end_level <= 5
    }
}

/// Divide as amostras em ciclos de descarga. Uma recarga (flag de carregando ou subida de 3 pontos ou mais) abre um ciclo novo.
pub fn cycles(samples: &[BatterySample]) -> Vec<Cycle> {
    let mut out: Vec<Cycle> = Vec::new();
    let mut cur: Option<Cycle> = None;
    let mut prev: Option<BatterySample> = None;
    for s in samples {
        let boundary = match prev {
            None => true,
            Some(p) => s.charging || p.charging || s.level >= p.level.saturating_add(3),
        };
        if boundary {
            if let Some(c) = cur.take() {
                out.push(c);
            }
            if !s.charging {
                cur = Some(Cycle { start_ts: s.ts, end_ts: s.ts, start_level: s.level, end_level: s.level, samples: 1, steps: vec![(s.level, s.ts)] });
            }
        } else if let Some(c) = cur.as_mut() {
            c.end_ts = s.ts;
            c.end_level = s.level.min(c.end_level); // dentro do ciclo o nivel nunca sobe
            c.samples += 1;
            if c.steps.last().map(|(l, _)| s.level < *l).unwrap_or(true) {
                c.steps.push((s.level, s.ts));
            }
        }
        prev = Some(*s);
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out
}

/// Para testes: aponta a pasta de dados para uma pasta temporaria exclusiva do processo (chamar antes de qualquer gravacao).
pub fn isolate_for_tests() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("m815-test-{}", std::process::id()));
        std::env::set_var("M815_DATA_DIR", dir);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(ts: u64, level: u8, charging: bool) -> BatterySample {
        BatterySample { ts, source: Source::Ble, level, charging, millivolts: 3900 }
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(fmt_utc(0), "1970-01-01 00:00:00");
        assert_eq!(fmt_utc(1_792_092_157), "2026-10-15 19:22:37");
        assert_eq!(fmt_utc(951_782_400), "2000-02-29 00:00:00"); // ano bissexto
    }

    #[test]
    fn durations() {
        assert_eq!(fmt_duration(95), "1 min 35s");
        assert_eq!(fmt_duration(3 * 3600 + 5 * 60), "3 h 05 min");
        assert_eq!(fmt_duration(2 * 86400 + 3600), "2 d 1 h 00 min");
    }

    #[test]
    fn csv_roundtrip_and_bad_lines() {
        let text = "epoch,datetime,source,level,charging,millivolts\n100,x,bluetooth,80,0,3900\nlixo\n200,y,dongle,79,1,4000\n50,z,cabo,90,0,0\n";
        let v = parse_battery_csv(text);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].ts, 50); // ordenado
        assert_eq!(v[2], BatterySample { ts: 200, source: Source::Dongle, level: 79, charging: true, millivolts: 4000 });
    }

    #[test]
    fn measures_one_discharge_cycle() {
        // 100% -> 90% em 5 h
        let samples: Vec<_> = (0..=10).map(|i| s(1000 + i * 1800, 100 - i as u8, false)).collect();
        let c = cycles(&samples);
        assert_eq!(c.len(), 1);
        let c = &c[0];
        assert_eq!((c.start_level, c.end_level, c.duration()), (100, 90, 18000));
        assert_eq!(c.steps.len(), 11);
        let rate = c.rate_per_hour().unwrap();
        assert!((rate - 2.0).abs() < 1e-9, "{rate}");
        assert_eq!(c.projected_total_secs().unwrap(), 50 * 3600); // 100% a 2%/h = 50 h
        assert_eq!(c.projected_remaining_secs().unwrap(), 45 * 3600);
        assert!(!c.is_full());
    }

    #[test]
    fn recharge_starts_a_new_cycle() {
        let samples = vec![s(0, 100, false), s(3600, 95, false), s(7200, 90, false), s(7300, 91, true), s(9000, 100, true), s(9100, 100, false), s(12700, 97, false)];
        let c = cycles(&samples);
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!((c[0].start_level, c[0].end_level), (100, 90));
        assert_eq!((c[1].start_level, c[1].end_level), (100, 97));
    }

    #[test]
    fn small_noise_does_not_split_or_raise_the_cycle() {
        let samples = vec![s(0, 80, false), s(600, 79, false), s(1200, 80, false), s(1800, 78, false)];
        let c = cycles(&samples);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].end_level, 78);
        assert_eq!(c[0].steps.iter().map(|x| x.0).collect::<Vec<_>>(), vec![80, 79, 78]);
    }

    #[test]
    fn too_short_to_estimate() {
        let c = cycles(&[s(0, 80, false), s(120, 79, false)]);
        assert!(c[0].rate_per_hour().is_none());
    }
}
