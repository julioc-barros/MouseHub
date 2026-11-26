//! Diagnostico do "mouse Bluetooth bugado depois de ficar parado": analisa o movimento bruto (Raw Input)
//! em "episodios de despertar" (movimento retomado depois de uma pausa) e a linha do tempo da conexao BLE.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub t_us: u64,
    pub dx: i32,
    pub dy: i32,
    /// `RAWMOUSE.usFlags`: 0 = movimento relativo; bit 0x01 = absoluto, 0x02 = area virtual...
    pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Episode {
    pub start_us: u64,
    pub end_us: u64,
    pub count: usize,
    /// segundos parado antes deste episodio (None no primeiro)
    pub idle_before_s: Option<f64>,
    /// primeiros relatorios: (ms desde o inicio, dx, dy)
    pub first: Vec<(f64, i32, i32)>,
    /// relatorios por segundo nos 3 primeiros segundos (0-1 s, 1-2 s, 2-3 s)
    pub rate_by_sec: [f64; 3],
    /// taxa depois dos 3 primeiros segundos (None se o episodio for curto)
    pub steady_rate: Option<f64>,
    /// maior intervalo sem relatorios nos 3 primeiros segundos (ms)
    pub max_gap_ms: f64,
    /// maior |dx| ou |dy| visto no episodio
    pub max_abs: i32,
    /// relatorios com o mesmo instante (<= 200 us do anterior) nos primeiros 1,5 s: sinal de fila despejada de uma vez
    pub bursts_first: usize,
    /// quantas vezes o sinal de dx e de dy trocou a cada relatorio consecutivo nos 1,5 s iniciais e depois
    pub flips_first: u32,
    pub flips_later: u32,
    /// valores diferentes de `usFlags` vistos
    pub flags_seen: Vec<u16>,
}

fn sign(v: i32) -> i32 {
    v.signum()
}

fn flips(m: &[Move]) -> u32 {
    let mut n = 0;
    for w in m.windows(2) {
        for (a, b) in [(w[0].dx, w[1].dx), (w[0].dy, w[1].dy)] {
            if sign(a) != 0 && sign(b) != 0 && sign(a) != sign(b) {
                n += 1;
            }
        }
    }
    n
}

/// Divide `moves` (ordenados) em episodios separados por pausas de pelo menos `idle_gap_us`.
pub fn episodes(moves: &[Move], idle_gap_us: u64) -> Vec<Episode> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut last_end: Option<u64> = None;
    for i in 0..=moves.len() {
        let split = i == moves.len() || (i > start && moves[i].t_us.saturating_sub(moves[i - 1].t_us) >= idle_gap_us);
        if !split {
            continue;
        }
        if i > start {
            out.push(build(&moves[start..i], last_end));
            last_end = Some(moves[i - 1].t_us);
        }
        start = i;
    }
    out
}

fn build(m: &[Move], prev_end: Option<u64>) -> Episode {
    let t0 = m[0].t_us;
    let rel = |t: u64| (t - t0) as f64 / 1000.0; // ms
    let mut rate_by_sec = [0.0; 3];
    for x in m {
        let s = (x.t_us - t0) / 1_000_000;
        if s < 3 {
            rate_by_sec[s as usize] += 1.0;
        }
    }
    let dur_s = (m[m.len() - 1].t_us - t0) as f64 / 1e6;
    // so conta o segundo se o episodio o cobre inteiro (senao a taxa fica artificialmente baixa)
    for (s, r) in rate_by_sec.iter_mut().enumerate() {
        if dur_s < (s + 1) as f64 {
            *r = if dur_s > s as f64 + 0.3 { *r / (dur_s - s as f64) } else { 0.0 };
        }
    }
    let later: Vec<&Move> = m.iter().filter(|x| x.t_us - t0 >= 3_000_000).collect();
    let steady_rate = (later.len() >= 50).then(|| {
        let span = (later[later.len() - 1].t_us - later[0].t_us) as f64 / 1e6;
        later.len() as f64 / span.max(0.001)
    });
    let first3: Vec<&Move> = m.iter().filter(|x| x.t_us - t0 < 3_000_000).collect();
    let max_gap_ms = first3.windows(2).map(|w| (w[1].t_us - w[0].t_us) as f64 / 1000.0).fold(0.0, f64::max);
    let split = m.partition_point(|x| x.t_us - t0 < 1_500_000);
    let mut flags_seen: Vec<u16> = m.iter().map(|x| x.flags).collect();
    flags_seen.sort_unstable();
    flags_seen.dedup();
    Episode {
        start_us: t0,
        end_us: m[m.len() - 1].t_us,
        count: m.len(),
        idle_before_s: prev_end.map(|e| (t0 - e) as f64 / 1e6),
        first: m.iter().take(14).map(|x| (rel(x.t_us), x.dx, x.dy)).collect(),
        rate_by_sec,
        steady_rate,
        max_gap_ms,
        max_abs: m.iter().map(|x| x.dx.abs().max(x.dy.abs())).max().unwrap_or(0),
        bursts_first: m[..split].windows(2).filter(|w| w[1].t_us - w[0].t_us <= 200).count(),
        flips_first: flips(&m[..split]),
        flips_later: flips(&m[split..]),
        flags_seen,
    }
}

/// Resume o que os episodios mostram (texto para o usuario).
pub fn verdict(eps: &[Episode]) -> Vec<String> {
    let mut v = Vec::new();
    let wakes: Vec<&Episode> = eps.iter().filter(|e| e.idle_before_s.is_some_and(|s| s >= 2.0) && e.count >= 20).collect();
    if wakes.is_empty() {
        v.push("Nenhum despertar medido: fique uns 10 s sem mexer e depois mexa o mouse (repita algumas vezes).".into());
        return v;
    }
    let slow: Vec<_> = wakes.iter().filter(|e| e.steady_rate.is_some_and(|s| e.rate_by_sec[0] < s * 0.6)).collect();
    if !slow.is_empty() {
        v.push(format!("{} de {} despertares começaram com taxa de relatórios bem menor que o normal (o mouse/Bluetooth demora a 'acordar').", slow.len(), wakes.len()));
    }
    let gaps: Vec<_> = wakes.iter().filter(|e| e.max_gap_ms > 60.0).collect();
    if !gaps.is_empty() {
        v.push(format!("{} despertares tiveram pausas de mais de 60 ms nos primeiros 3 s (maior: {:.0} ms): travadas na conexão.", gaps.len(), gaps.iter().map(|e| e.max_gap_ms).fold(0.0, f64::max)));
    }
    let bursts: usize = wakes.iter().map(|e| e.bursts_first).sum();
    if bursts > 10 {
        v.push(format!("Houve {bursts} relatórios 'colados' (fila despejada de uma vez) logo depois de acordar."));
    }
    let big: Vec<_> = wakes.iter().filter(|e| e.max_abs > 3000).collect();
    if !big.is_empty() {
        v.push(format!("{} despertares tiveram deslocamentos enormes (até {}): valores fora do normal.", big.len(), big.iter().map(|e| e.max_abs).max().unwrap_or(0)));
    }
    let flippy: Vec<_> = wakes
        .iter()
        .filter(|e| e.flips_first > e.flips_later.max(5) * 2)
        .collect();
    if !flippy.is_empty() {
        v.push(format!("{} despertares tiveram o sinal dos deslocamentos trocando muito mais no início do que depois (possível inversão/oscilação).", flippy.len()));
    }
    let abs_flags: Vec<_> = wakes.iter().filter(|e| e.flags_seen.iter().any(|f| *f != 0)).collect();
    if !abs_flags.is_empty() {
        v.push(format!("{} despertares trouxeram relatórios com flags diferentes de movimento relativo (usFlags).", abs_flags.len()));
    }
    if v.is_empty() {
        v.push("Os relatórios de movimento depois de acordar parecem normais. Veja a linha do tempo de conexão (pode ser reconexão do Bluetooth).".into());
    }
    v
}

/// Janelas de `bin_us` a partir de `start_us`: (soma dx, soma dy, relatorios) de cada uma.
pub fn bins(moves: &[Move], start_us: u64, bin_us: u64, n: usize) -> Vec<(i64, i64, usize)> {
    let mut out = vec![(0i64, 0i64, 0usize); n];
    for m in moves.iter().filter(|m| m.t_us >= start_us) {
        let i = ((m.t_us - start_us) / bin_us) as usize;
        if i < n {
            out[i].0 += m.dx as i64;
            out[i].1 += m.dy as i64;
            out[i].2 += 1;
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuidedVerdict {
    /// janelas (indices) em que o deslocamento X foi para o lado OPOSTO ao pedido
    pub inverted_bins: Vec<usize>,
    /// janelas com deslocamento bem menor que o normal
    pub weak_bins: Vec<usize>,
    /// deslocamento X "normal" (mediana das ultimas janelas), no sentido pedido
    pub steady: i64,
}

/// `expected` = +1 se o usuario moveu para a direita, -1 para a esquerda. Considera so janelas com algum movimento.
pub fn guided_verdict(b: &[(i64, i64, usize)], expected: i64) -> Option<GuidedVerdict> {
    if b.len() < 6 {
        return None;
    }
    let mut tail: Vec<i64> = b[b.len() / 2..].iter().map(|x| x.0 * expected).collect();
    tail.sort_unstable();
    let steady = tail[tail.len() / 2];
    if steady < 100 {
        return None; // usuario nao se moveu com consistencia: nao da para concluir
    }
    let head = &b[..b.len() / 2];
    let inverted_bins = head.iter().enumerate().filter(|(_, x)| x.0 * expected < -(steady / 5)).map(|(i, _)| i).collect();
    let weak_bins = head.iter().enumerate().filter(|(_, x)| x.0 * expected >= -(steady / 5) && x.0 * expected < steady / 3).map(|(i, _)| i).collect();
    Some(GuidedVerdict { inverted_bins, weak_bins, steady })
}

/// Um trecho da sequencia de direcoes pedida ao usuario.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub index: usize,
    /// +1 = direita, -1 = esquerda
    pub expected: i64,
    /// soma de dx no meio do trecho (sem o tempo de reacao do usuario)
    pub dx: i64,
    pub reports: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegState {
    Ok,
    Inverted,
    Weak,
}

/// Divide a sequencia em `n` trechos de `seg_us` a partir de `start_us`; o primeiro e para a direita e o sentido alterna.
/// So conta o intervalo `[skip_us, seg_us - tail_us]` de cada trecho (descarta o tempo de reacao ao sinal).
pub fn direction_segments(moves: &[Move], start_us: u64, seg_us: u64, n: usize, skip_us: u64, tail_us: u64) -> Vec<Segment> {
    (0..n)
        .map(|i| {
            let a = start_us + i as u64 * seg_us + skip_us;
            let b = start_us + (i as u64 + 1) * seg_us - tail_us;
            let inside: Vec<&Move> = moves.iter().filter(|m| m.t_us >= a && m.t_us < b).collect();
            Segment { index: i, expected: if i % 2 == 0 { 1 } else { -1 }, dx: inside.iter().map(|m| m.dx as i64).sum(), reports: inside.len() }
        })
        .collect()
}

/// Classifica cada trecho. O "normal" e a mediana de |dx| dos trechos (so conta se o usuario realmente se moveu).
pub fn classify_segments(seg: &[Segment]) -> Option<Vec<SegState>> {
    let mut mags: Vec<i64> = seg.iter().map(|s| s.dx.abs()).collect();
    mags.sort_unstable();
    let typical = *mags.get(mags.len() * 3 / 4)?; // 75% para nao ser puxado pelos trechos fracos
    if typical < 80 {
        return None;
    }
    Some(
        seg.iter()
            .map(|s| {
                let along = s.dx * s.expected;
                if along < -(typical / 2) {
                    SegState::Inverted
                } else if along < typical / 4 {
                    SegState::Weak
                } else {
                    SegState::Ok
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(start_ms: u64, n: u64, period_us: u64, dx: i32) -> Vec<Move> {
        (0..n).map(|i| Move { t_us: start_ms * 1000 + i * period_us, dx, dy: 1, flags: 0 }).collect()
    }

    #[test]
    fn splits_episodes_on_idle_gaps() {
        let mut m = stream(0, 500, 8000, 3); // 4 s a 125 Hz
        m.extend(stream(10_000, 500, 8000, 3)); // parado ~6 s, de novo
        let e = episodes(&m, 2_000_000);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].idle_before_s, None);
        assert!((e[1].idle_before_s.unwrap() - 6.0).abs() < 0.1, "{:?}", e[1].idle_before_s);
        assert_eq!(e[1].count, 500);
        assert!((e[1].rate_by_sec[0] - 125.0).abs() < 2.0, "{:?}", e[1].rate_by_sec);
        assert!((e[1].steady_rate.unwrap() - 125.0).abs() < 3.0);
    }

    #[test]
    fn detects_a_slow_noisy_wake() {
        let mut m = stream(0, 500, 8000, 3);
        // despertar: 1,5 s a ~15 Hz com sinal oscilando e uma pausa de 400 ms, depois normal
        let mut t = 10_000_000u64;
        for i in 0..16 {
            m.push(Move { t_us: t, dx: if i % 2 == 0 { 5 } else { -5 }, dy: if i % 2 == 0 { -4 } else { 4 }, flags: 0 });
            t += if i == 10 { 400_000 } else { 66_000 };
        }
        for i in 0..400 {
            m.push(Move { t_us: t + i * 8000, dx: 4, dy: 2, flags: 0 });
        }
        let e = episodes(&m, 2_000_000);
        assert_eq!(e.len(), 2);
        let w = &e[1];
        assert!(w.max_gap_ms >= 399.0, "{w:?}");
        assert!(w.rate_by_sec[0] < 40.0, "{:?}", w.rate_by_sec);
        assert!(w.flips_first > 10 && w.flips_later == 0, "{} {}", w.flips_first, w.flips_later);
        let v = verdict(&e).join("\n");
        assert!(v.contains("pausas de mais de 60 ms"), "{v}");
        assert!(v.contains("inversão"), "{v}");
    }

    #[test]
    fn healthy_wake_has_no_complaints() {
        let mut m = stream(0, 600, 8000, 3);
        m.extend(stream(12_000, 600, 8000, 3));
        let v = verdict(&episodes(&m, 2_000_000)).join("\n");
        assert!(v.contains("parecem normais"), "{v}");
    }

    #[test]
    fn guided_detects_inverted_start() {
        // 6 s movendo para a direita (dx=+10 a cada 8 ms): nos primeiros 1,5 s o sinal vem invertido
        let mut m = Vec::new();
        for i in 0..750u64 {
            let t = i * 8000;
            m.push(Move { t_us: t, dx: if t < 1_500_000 { -10 } else { 10 }, dy: 0, flags: 0 });
        }
        let b = bins(&m, 0, 500_000, 12);
        assert_eq!(b.len(), 12);
        let v = guided_verdict(&b, 1).unwrap();
        assert_eq!(v.inverted_bins, vec![0, 1, 2]);
        assert!(v.steady > 500);
    }

    #[test]
    fn guided_healthy_and_inconclusive() {
        let m: Vec<Move> = (0..750u64).map(|i| Move { t_us: i * 8000, dx: 10, dy: 0, flags: 0 }).collect();
        let v = guided_verdict(&bins(&m, 0, 500_000, 12), 1).unwrap();
        assert!(v.inverted_bins.is_empty() && v.weak_bins.is_empty());
        // usuario nao se moveu: sem conclusao
        assert!(guided_verdict(&bins(&[], 0, 500_000, 12), 1).is_none());
        // movendo para a esquerda (-1) tambem funciona
        let m: Vec<Move> = (0..750u64).map(|i| Move { t_us: i * 8000, dx: -10, dy: 0, flags: 0 }).collect();
        assert!(guided_verdict(&bins(&m, 0, 500_000, 12), -1).unwrap().inverted_bins.is_empty());
    }

    #[test]
    fn guided_weak_start() {
        let m: Vec<Move> = (0..750u64).map(|i| Move { t_us: i * 8000, dx: if i < 100 { 1 } else { 10 }, dy: 0, flags: 0 }).collect();
        let v = guided_verdict(&bins(&m, 0, 500_000, 12), 1).unwrap();
        assert!(v.weak_bins.contains(&0) && v.inverted_bins.is_empty(), "{v:?}");
    }

    fn zigzag(invert_first_secs: f64) -> Vec<Move> {
        // 6 trechos de 1,5 s: direita, esquerda, direita...; nos primeiros `invert_first_secs` o sinal vem trocado
        let mut v = Vec::new();
        for i in 0..1125u64 {
            let t = i * 8000;
            let seg = (t / 1_500_000) as usize;
            let want = if seg % 2 == 0 { 10 } else { -10 };
            let dx = if (t as f64 / 1e6) < invert_first_secs { -want } else { want };
            v.push(Move { t_us: t, dx, dy: 0, flags: 0 });
        }
        v
    }

    #[test]
    fn direction_sequence_detects_inversion_window() {
        let seg = direction_segments(&zigzag(3.0), 0, 1_500_000, 6, 400_000, 100_000);
        let st = classify_segments(&seg).unwrap();
        assert_eq!(st[0], SegState::Inverted);
        assert_eq!(st[1], SegState::Inverted);
        assert!(st[2..].iter().all(|s| *s == SegState::Ok), "{st:?}");
    }

    #[test]
    fn direction_sequence_healthy_and_still() {
        let seg = direction_segments(&zigzag(0.0), 0, 1_500_000, 6, 400_000, 100_000);
        assert!(classify_segments(&seg).unwrap().iter().all(|s| *s == SegState::Ok));
        let still = direction_segments(&[], 0, 1_500_000, 6, 400_000, 100_000);
        assert!(classify_segments(&still).is_none());
    }

    #[test]
    fn no_wake_message_when_data_is_too_short() {
        let v = verdict(&episodes(&stream(0, 100, 8000, 1), 2_000_000));
        assert!(v[0].contains("Nenhum despertar"));
        assert!(episodes(&[], 1000).is_empty());
    }

    #[test]
    fn counts_bursts_and_huge_values() {
        let mut m = stream(0, 400, 8000, 3);
        let t = 9_000_000;
        for i in 0..30 {
            m.push(Move { t_us: t + i * 50, dx: 6000, dy: -6000, flags: 1 }); // 30 relatorios colados, valores enormes, flag diferente
        }
        m.extend(stream(9_100, 400, 8000, 3));
        let e = episodes(&m, 2_000_000);
        assert!(e[1].bursts_first >= 29, "{:?}", e[1]);
        assert_eq!(e[1].max_abs, 6000);
        assert_eq!(e[1].flags_seen, vec![0, 1]);
        let v = verdict(&e).join("\n");
        assert!(v.contains("colados") && v.contains("enormes") && v.contains("usFlags"), "{v}");
    }
}
