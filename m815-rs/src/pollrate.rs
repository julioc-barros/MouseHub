//! Teste de taxa de polling: mede quantos relatorios de movimento por segundo cada mouse realmente envia.
//! No Windows usa Raw Input (um `WM_INPUT` por relatorio do mouse); a analise e pura e testada.

/// Taxas "redondas" para comparar com a medida.
pub const STANDARD_RATES: [u32; 8] = [125, 250, 500, 1000, 2000, 4000, 8000, 133];

#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    pub samples: usize,
    /// maior numero de relatorios dentro de uma janela de 1 s (so iguala a taxa real com movimento continuo por 1 s)
    pub peak_hz: f64,
    /// taxa pela mediana do intervalo entre relatorios: a medida principal (robusta a pausas)
    pub median_hz: f64,
    /// 5% mais lentos / 5% mais rapidos (em Hz), mostra a regularidade
    pub slow_hz: f64,
    pub fast_hz: f64,
    /// maior pausa entre relatorios durante o movimento (ms)
    pub worst_gap_ms: f64,
    /// histograma dos intervalos (bins de 0,25 ms ate 10 ms; o ultimo agrupa o resto)
    pub histogram: Vec<u32>,
}

/// Pausas maiores que isto separam "movimentos" (o mouse parou ou o usuario tirou a mao).
const PAUSE_US: u64 = 50_000;

/// `timestamps_us` em ordem crescente (microssegundos). Precisa de pelo menos 20 relatorios.
pub fn analyze(timestamps_us: &[u64]) -> Option<Stats> {
    if timestamps_us.len() < 20 {
        return None;
    }
    let mut intervals: Vec<u64> = timestamps_us.windows(2).map(|w| w[1].saturating_sub(w[0])).filter(|d| *d > 0 && *d <= PAUSE_US).collect();
    if intervals.len() < 10 {
        return None;
    }
    let worst = intervals.iter().copied().max().unwrap_or(0);
    let mut histogram = vec![0u32; 41];
    for d in &intervals {
        histogram[((*d / 250) as usize).min(40)] += 1;
    }
    intervals.sort_unstable();
    let pct = |p: f64| intervals[((intervals.len() - 1) as f64 * p) as usize] as f64;
    let hz = |us: f64| 1_000_000.0 / us.max(1.0);

    // pico: janela deslizante de 1 s sobre os timestamps
    let mut peak = 0usize;
    let mut j = 0;
    for i in 0..timestamps_us.len() {
        while timestamps_us[i] - timestamps_us[j] > 1_000_000 {
            j += 1;
        }
        peak = peak.max(i - j + 1);
    }
    Some(Stats {
        samples: timestamps_us.len(),
        peak_hz: peak as f64,
        median_hz: hz(pct(0.5)),
        slow_hz: hz(pct(0.95)),
        fast_hz: hz(pct(0.05)),
        worst_gap_ms: worst as f64 / 1000.0,
        histogram,
    })
}

/// Taxa padrao mais proxima da medida (em escala logaritmica).
pub fn nearest_standard(hz: f64) -> u32 {
    *STANDARD_RATES.iter().min_by(|a, b| ((hz / **a as f64).ln().abs()).partial_cmp(&((hz / **b as f64).ln().abs())).unwrap()).unwrap()
}

#[cfg(windows)]
pub mod capture {
    //! Captura de Raw Input numa thread propria com uma janela invisivel.
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use windows::core::w;
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    use windows::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
        RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, RegisterClassW,
        TranslateMessage, HWND_MESSAGE, MSG, PM_REMOVE, QS_RAWINPUT, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WNDCLASSW,
    };

    pub enum Msg {
        /// Mouse visto pela primeira vez: identificador e nome do dispositivo (`\\?\HID#VID_3554&PID_F55E...`).
        Device { handle: isize, name: String },
        /// Um relatorio de movimento, em microssegundos desde o inicio da captura.
        Sample { handle: isize, t_us: u64, dx: i32, dy: i32, flags: u16 },
    }

    static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
    static FREQ: AtomicI64 = AtomicI64::new(1);
    static START: AtomicI64 = AtomicI64::new(0);
    static SEEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_INPUT {
            let mut now = 0i64;
            let _ = QueryPerformanceCounter(&mut now);
            on_input(HRAWINPUT(lp.0 as _), now);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    unsafe fn on_input(h: HRAWINPUT, now: i64) {
        let hdr = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        let mut size = 0u32;
        GetRawInputData(h, RID_INPUT, None, &mut size, hdr);
        if size == 0 {
            return;
        }
        let mut buf = vec![0u8; size as usize];
        if GetRawInputData(h, RID_INPUT, Some(buf.as_mut_ptr() as *mut _), &mut size, hdr) == u32::MAX {
            return;
        }
        let raw = &*(buf.as_ptr() as *const RAWINPUT);
        if raw.header.dwType != RIM_TYPEMOUSE.0 {
            return;
        }
        let m = raw.data.mouse;
        if m.lLastX == 0 && m.lLastY == 0 {
            return; // botao/roda: nao e um relatorio de movimento
        }
        let handle = raw.header.hDevice.0 as isize;
        let t_us = ((now - START.load(Ordering::Relaxed)) as i128 * 1_000_000 / FREQ.load(Ordering::Relaxed) as i128) as u64;
        let tx = TX.lock().unwrap();
        let Some(tx) = tx.as_ref() else { return };
        {
            let mut seen = SEEN.lock().unwrap();
            if !seen.contains(&handle) {
                seen.push(handle);
                let _ = tx.send(Msg::Device { handle, name: device_name(raw.header.hDevice) });
            }
        }
        let _ = tx.send(Msg::Sample { handle, t_us, dx: m.lLastX, dy: m.lLastY, flags: m.usFlags.0 as u16 });
    }

    unsafe fn device_name(h: HANDLE) -> String {
        let mut len = 0u32;
        GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, None, &mut len);
        if len == 0 {
            return String::from("(mouse virtual / sem nome)");
        }
        let mut buf = vec![0u16; len as usize];
        GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, Some(buf.as_mut_ptr() as *mut _), &mut len);
        String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string()
    }

    /// Comeca a capturar ate `stop` ficar verdadeiro. Os eventos chegam no `Receiver`.
    pub fn start(stop: Arc<AtomicBool>) -> Receiver<Msg> {
        let (tx, rx) = channel();
        *TX.lock().unwrap() = Some(tx);
        SEEN.lock().unwrap().clear();
        std::thread::Builder::new()
            .name("m815-rawinput".into())
            .spawn(move || unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let mut f = 0i64;
                let mut s = 0i64;
                let _ = QueryPerformanceFrequency(&mut f);
                let _ = QueryPerformanceCounter(&mut s);
                FREQ.store(f.max(1), Ordering::Relaxed);
                START.store(s, Ordering::Relaxed);

                let hinst = GetModuleHandleW(None).unwrap_or_default();
                let class = w!("M815PollRateTest");
                let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
                RegisterClassW(&wc);
                let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, hinst, None)
                    .unwrap_or_default();
                let dev = [RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd }];
                if RegisterRawInputDevices(&dev, std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_err() {
                    *TX.lock().unwrap() = None;
                    return;
                }
                let mut msg = MSG::default();
                while !stop.load(Ordering::Relaxed) {
                    MsgWaitForMultipleObjects(None, false, 25, QS_RAWINPUT);
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                let off = [RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() }];
                let _ = RegisterRawInputDevices(&off, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
                let _ = DestroyWindow(hwnd);
                *TX.lock().unwrap() = None;
            })
            .expect("thread de raw input");
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regular(rate_hz: u64, n: usize) -> Vec<u64> {
        (0..n as u64).map(|i| i * 1_000_000 / rate_hz).collect()
    }

    #[test]
    fn measures_a_perfect_1000hz_stream() {
        let s = analyze(&regular(1000, 3000)).unwrap();
        assert!((s.peak_hz - 1000.0).abs() <= 2.0, "{s:?}");
        assert!((s.median_hz - 1000.0).abs() < 1.0, "{s:?}");
        assert_eq!(nearest_standard(s.peak_hz), 1000);
        assert!(s.worst_gap_ms <= 1.01);
    }

    #[test]
    fn measures_other_rates() {
        for (rate, expect) in [(125, 125), (250, 250), (500, 500), (2000, 2000), (4000, 4000)] {
            let s = analyze(&regular(rate, rate as usize * 2)).unwrap();
            assert_eq!(nearest_standard(s.peak_hz), expect, "{rate}: {s:?}");
        }
    }

    #[test]
    fn bluetooth_like_7_5ms_interval_is_about_133hz() {
        let ts: Vec<u64> = (0..800u64).map(|i| i * 7_500).collect();
        let s = analyze(&ts).unwrap();
        assert!((s.median_hz - 133.3).abs() < 1.0, "{s:?}");
        assert_eq!(nearest_standard(s.median_hz), 133);
    }

    #[test]
    fn jitter_and_pauses_are_handled() {
        // 1000 Hz com jitter de +-0,2 ms e pausas de 300 ms (mao fora do mouse) a cada 500 relatorios
        let mut t = 0u64;
        let mut ts = vec![];
        for i in 0..4000u64 {
            t += 1000 + (i * 7919 % 400) - 200;
            if i % 500 == 499 {
                t += 300_000;
            }
            ts.push(t);
        }
        let s = analyze(&ts).unwrap();
        assert!((s.median_hz - 1000.0).abs() < 60.0, "{s:?}");
        // com pausas a cada 0,5 s o pico em 1 s e menor que a taxa real; a mediana do intervalo continua certa
        assert!(s.peak_hz > 600.0 && s.peak_hz < 1300.0, "{s:?}");
        assert_eq!(nearest_standard(s.median_hz), 1000);
        assert!(s.worst_gap_ms < 2.0, "pausas longas nao entram no pior intervalo: {s:?}");
    }

    #[test]
    fn too_few_samples() {
        assert!(analyze(&regular(1000, 10)).is_none());
        assert!(analyze(&[]).is_none());
    }

    #[test]
    fn histogram_counts_every_interval() {
        let s = analyze(&regular(1000, 500)).unwrap();
        assert_eq!(s.histogram.iter().sum::<u32>() as usize, 499);
        assert_eq!(s.histogram[4], 499); // 1,0 ms cai no bin de 1,00 a 1,25 ms
    }
}
