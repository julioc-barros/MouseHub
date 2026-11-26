//! Diferenca *semantica* entre duas flashes: o que mudou de verdade para o usuario.
//! Escrever o valor padrao por cima de um bloco invalido (ou gravar o mesmo valor com outros bytes) nao conta como mudanca.
use crate::dpi;
use crate::flash::*;
use crate::keyfn::KeyAction;
use crate::macros::{Macro, Shortcut, MACRO_SIZE, SHORTCUT_SIZE};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub label: String,
    pub from: String,
    pub to: String,
}

impl Change {
    pub fn text(&self) -> String {
        format!("{}: {} -> {}", self.label, self.from, self.to)
    }
}

fn push(v: &mut Vec<Change>, label: impl Into<String>, from: impl ToString, to: impl ToString) {
    let (from, to) = (from.to_string(), to.to_string());
    if from != to {
        v.push(Change { label: label.into(), from, to });
    }
}

fn onoff(b: u8) -> &'static str {
    if b != 0 {
        "ligado"
    } else {
        "desligado"
    }
}

fn dpi_text(s: &DpiStage) -> String {
    dpi::decode(s.x, s.ex).map(|d| format!("{d} DPI")).unwrap_or_else(|| format!("código {:#04x}", s.x))
}

/// Regioes interpretadas de `0..FLASH_SIZE`: `true` = coberta por algum campo comparado em `changes`.
fn modeled_mask() -> Vec<bool> {
    let mut m = vec![false; FLASH_SIZE];
    let mut mark = |a: usize, n: usize| m[a..a + n].fill(true);
    for f in [
        Field::ReportRate, Field::MaxDpi, Field::CurrentDpi, Field::XSpindown, Field::YSpindown, Field::SilenceHeight,
        Field::KeyDebounce, Field::MotionSync, Field::AllLedOffTime, Field::LinearCorrection, Field::Ripple,
        Field::MoveOffLed, Field::SensorCustomSleep, Field::SensorSleepTime, Field::SensorPowerSaving,
    ] {
        mark(f.offset(), 2);
    }
    for i in 0..8 {
        mark(0x0C + 4 * i, 4);
        mark(0x2C + 4 * i, 4);
    }
    mark(0x4C, 8);
    mark(0xA0, 9);
    for i in 0..16 {
        mark(0x60 + 4 * i, 4);
        mark(OFF_SHORTCUTS + SHORTCUT_SIZE * i, SHORTCUT_SIZE);
        mark(OFF_MACROS + MACRO_SIZE * i, MACRO_SIZE);
    }
    m
}

/// Mudancas semanticas de `old` para `new` em `0..end`. Bytes fora dos campos conhecidos que diferem
/// tambem contam (uma linha "dados avançados"), para nunca esconder uma alteracao real.
pub fn changes(old: &Flash, new: &Flash, end: usize) -> Vec<Change> {
    let mut v = Vec::new();
    let end = end.min(FLASH_SIZE);

    if end >= 0x100 {
        let rate = |f: &Flash| report_rate_hz(f.get(Field::ReportRate)).map(|h| format!("{h} Hz")).unwrap_or_else(|| format!("valor {}", f.get(Field::ReportRate)));
        push(&mut v, "Taxa de polling", rate(old), rate(new));
        push(&mut v, "Quantidade de estágios de DPI", old.get(Field::MaxDpi), new.get(Field::MaxDpi));
        push(&mut v, "Estágio de DPI atual", old.get(Field::CurrentDpi) + 1, new.get(Field::CurrentDpi) + 1);
        for (f, name) in [
            (Field::XSpindown, "Spindown X"), (Field::YSpindown, "Spindown Y"), (Field::SilenceHeight, "Altura de descolagem (LOD)"),
            (Field::KeyDebounce, "Debounce (ms)"), (Field::AllLedOffTime, "Apagar a luz após (×10 s)"),
            (Field::SensorSleepTime, "Tempo de desempenho máximo (×10 s)"), (Field::SensorPowerSaving, "Modo do sensor"),
        ] {
            push(&mut v, name, old.get(f), new.get(f));
        }
        for (f, name) in [
            (Field::MotionSync, "Motion sync"), (Field::LinearCorrection, "Angle snapping"), (Field::Ripple, "Ripple control"),
            (Field::MoveOffLed, "Apagar a luz ao mover"), (Field::SensorCustomSleep, "Desempenho máximo por tempo"),
        ] {
            push(&mut v, name, onoff(old.get(f)), onoff(new.get(f)));
        }
        for i in 0..8 {
            let (a, b) = (old.dpi_stage(i), new.dpi_stage(i));
            push(&mut v, format!("Estágio {} (DPI)", i + 1), dpi_text(&a), dpi_text(&b));
            push(&mut v, format!("Estágio {} (cor)", i + 1), format!("{:?}", a.rgb), format!("{:?}", b.rgb));
        }
        let (a, b) = (old.dpi_led(), new.dpi_led());
        push(&mut v, "LED de DPI: efeito", if a.enable == 0 { 0 } else { a.mode }, if b.enable == 0 { 0 } else { b.mode });
        push(&mut v, "LED de DPI: brilho", a.brightness, b.brightness);
        push(&mut v, "LED de DPI: velocidade", a.breath_speed, b.breath_speed);
        let (a, b) = (old.led_bar(), new.led_bar());
        push(&mut v, "Luz: modo", if a.enable == 0 { 0 } else { a.mode }, if b.enable == 0 { 0 } else { b.mode });
        push(&mut v, "Luz: cor", format!("{:?}", a.rgb), format!("{:?}", b.rgb));
        push(&mut v, "Luz: brilho", a.brightness, b.brightness);
        push(&mut v, "Luz: velocidade", a.speed, b.speed);
        for i in 0..16 {
            let name = crate::keyfn::PHYSICAL_KEYS.iter().find(|(k, ..)| *k == i).map(|(_, n, _)| n.to_string()).unwrap_or_else(|| format!("Botão {i}"));
            push(&mut v, name, KeyAction::from_key(old.key(i)).label(), KeyAction::from_key(new.key(i)).label());
        }
        for i in 0..16 {
            let o = OFF_SHORTCUTS + SHORTCUT_SIZE * i;
            let (a, b) = (Shortcut::decode(&old.0[o..o + SHORTCUT_SIZE]), Shortcut::decode(&new.0[o..o + SHORTCUT_SIZE]));
            push(&mut v, format!("Atalho {}", i + 1), format!("{a:?}"), format!("{b:?}"));
        }
    }
    if end >= FLASH_SIZE {
        for i in 0..16 {
            let o = OFF_MACROS + MACRO_SIZE * i;
            let (a, b) = (Macro::decode(&old.0[o..o + MACRO_SIZE]), Macro::decode(&new.0[o..o + MACRO_SIZE]));
            let name = |m: &Option<Macro>| m.as_ref().map(|m| format!("“{}” ({} ações)", m.name, m.actions.len())).unwrap_or_else(|| "(vazia)".into());
            if a != b {
                push(&mut v, format!("Macro {}", i + 1), name(&a), name(&b));
                if name(&a) == name(&b) {
                    v.push(Change { label: format!("Macro {}", i + 1), from: "ações".into(), to: "editadas".into() });
                }
            }
        }
    }

    let mask = modeled_mask();
    let stray = (0..end).filter(|i| !mask[*i] && old.0[*i] != new.0[*i]).count();
    if stray > 0 {
        v.push(Change { label: "Dados avançados".into(), from: "".into(), to: format!("{stray} byte(s)") });
    }
    v
}

/// O que o usuario pediu (`old` -> `new`) e que o mouse NAO manteve (`after` = leitura feita depois de um tempo).
/// `from` = valor pedido, `to` = valor que o mouse realmente tem.
pub fn reverted(old: &Flash, new: &Flash, after: &Flash, end: usize) -> Vec<Change> {
    let asked: std::collections::HashSet<String> = changes(old, new, end).into_iter().map(|c| c.label).collect();
    changes(new, after, end).into_iter().filter(|c| asked.contains(&c.label)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_defaults_over_invalid_blocks_is_not_a_change() {
        let old = Flash::blank();
        let mut new = old.clone();
        new.set(Field::KeyDebounce, 8); // padrao, mas os bytes mudam (0xFF -> par valido)
        new.set(Field::AllLedOffTime, 6);
        new.set_dpi_led(old.dpi_led());
        new.set_led_bar(old.led_bar());
        assert_ne!(old.0, new.0, "os bytes realmente diferem");
        assert!(changes(&old, &new, FLASH_SIZE).is_empty(), "{:?}", changes(&old, &new, FLASH_SIZE));
    }

    #[test]
    fn real_edits_are_reported() {
        let old = Flash::blank();
        let mut new = old.clone();
        new.set(Field::ReportRate, 0x20);
        let (c, ex) = dpi::encode(1600).unwrap();
        new.set_dpi_stage(1, DpiStage { x: c, y: c, ex, rgb: [1, 2, 3] });
        new.set_key(3, KeyAction::Mouse(1).to_key());
        let t: Vec<String> = changes(&old, &new, FLASH_SIZE).iter().map(|c| c.text()).collect();
        assert!(t.iter().any(|s| s.contains("Taxa de polling") && s.contains("4000 Hz")), "{t:?}");
        assert!(t.iter().any(|s| s.contains("Estágio 2 (DPI)") && s.contains("1600 DPI")), "{t:?}");
        assert!(t.iter().any(|s| s.contains("Lateral: voltar")), "{t:?}");
    }

    #[test]
    fn detects_settings_the_mouse_reverted() {
        let old = Flash::blank();
        let mut new = old.clone();
        new.set(Field::ReportRate, 0x20); // pediu 4000 Hz
        new.set(Field::KeyDebounce, 5);
        let mut after = new.clone();
        after.set(Field::ReportRate, 1); // o mouse voltou para 1000 Hz
        after.set_dpi_stage(7, DpiStage { x: 1, y: 1, ex: 0, rgb: [9, 9, 9] }); // normalizacao alheia ao pedido: ignorada
        let r = reverted(&old, &new, &after, FLASH_SIZE);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].label.as_str(), r[0].from.as_str(), r[0].to.as_str()), ("Taxa de polling", "4000 Hz", "1000 Hz"));
        assert!(reverted(&old, &new, &new, FLASH_SIZE).is_empty());
    }

    #[test]
    fn macro_edit_and_stray_bytes() {
        let old = Flash::blank();
        let mut new = old.clone();
        let m = Macro::from_script("m1", "tap a").unwrap();
        new.0[OFF_MACROS..OFF_MACROS + MACRO_SIZE].copy_from_slice(&m.encode().unwrap());
        assert!(changes(&old, &new, FLASH_SIZE).iter().any(|c| c.label == "Macro 1"));
        // byte fora de qualquer campo conhecido tambem conta
        let mut new = old.clone();
        new.0[0xE0] = 0x12;
        assert!(changes(&old, &new, FLASH_SIZE).iter().any(|c| c.label == "Dados avançados"));
    }

    #[test]
    fn real_backups_show_the_users_dpi_edits() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures");
        let a = Flash::from_bytes(std::fs::read(dir.join("real-original.bin")).unwrap()).unwrap();
        let b = Flash::from_bytes(std::fs::read(dir.join("real-latest.bin")).unwrap()).unwrap();
        assert!(changes(&a, &a, FLASH_SIZE).is_empty());
        let t: Vec<String> = changes(&a, &b, FLASH_SIZE).iter().map(|c| c.text()).collect();
        assert!(t.iter().any(|s| s.contains("Estágio 3 (DPI)") && s.contains("1600 DPI") && s.contains("1700 DPI")), "{t:?}");
    }
}
