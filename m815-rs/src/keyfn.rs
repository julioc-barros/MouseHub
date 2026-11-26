//! Funcao de cada botao (`KeyFn` na flash) em forma de enum, com a semantica do software oficial.
//!
//! Tipos (`kind`): 0 desligado, 1 botao do mouse (mascara), 2 DPI (1 ciclo, 2 +, 3 -), 3 rolagem lateral (1 esq, 2 dir),
//! 4 fire (p1 = intervalo 10..255, p2 = vezes 0..3), 5 combo/midia (combo: p1=p2=0 e o atalho do mesmo indice;
//! midia: p1/p2 = usage de consumer control em little-endian), 6 macro (p1 = id, p2 = repeticao), 7 taxa de polling,
//! 8 luz (3 liga/desliga a faixa, 4 troca o efeito), 9 perfil, 10 trava de DPI (p1 = dpi/50 - 1), 11 rolagem vertical (1 cima, 2 baixo).
use crate::flash::{Flash, KeyFn};
use crate::macros::{Action, CodeType, KeyState, Shortcut};

pub const MOUSE_LEFT: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiKey {
    Loop,
    Add,
    Dec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroRepeat {
    /// repete N vezes (1..=250)
    Times(u8),
    /// repete ate qualquer tecla ser pressionada (valor inferido: 252)
    UntilAnyKey,
    /// repete ate esta tecla ser pressionada de novo
    UntilThisKey,
    /// repete enquanto a tecla estiver pressionada
    WhileHeld,
}

impl MacroRepeat {
    pub fn to_byte(self) -> u8 {
        match self {
            MacroRepeat::Times(n) => n.clamp(1, 250),
            MacroRepeat::UntilAnyKey => 252,
            MacroRepeat::UntilThisKey => 253,
            MacroRepeat::WhileHeld => 254,
        }
    }

    pub fn from_byte(b: u8) -> Self {
        match b {
            0 => MacroRepeat::Times(1),
            1..=250 => MacroRepeat::Times(b),
            253 => MacroRepeat::UntilThisKey,
            254 => MacroRepeat::WhileHeld,
            _ => MacroRepeat::UntilAnyKey,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Off,
    /// mascara: 1 esquerdo, 2 direito, 4 meio, 8 voltar, 0x10 avancar
    Mouse(u8),
    Dpi(DpiKey),
    ScrollLR { right: bool },
    ScrollUD { down: bool },
    Fire { interval: u8, times: u8 },
    Combo,
    Media(u16),
    Macro { id: u8, repeat: MacroRepeat },
    PollingRate,
    Profile,
    DpiLock(u32),
    LightToggle,
    LightEffect,
    Unknown(KeyFn),
}

impl KeyAction {
    pub fn from_key(k: KeyFn) -> KeyAction {
        match (k.kind, k.p1, k.p2) {
            (0, ..) => KeyAction::Off,
            (1, m, _) => KeyAction::Mouse(m),
            (2, 1, _) => KeyAction::Dpi(DpiKey::Loop),
            (2, 2, _) => KeyAction::Dpi(DpiKey::Add),
            (2, 3, _) => KeyAction::Dpi(DpiKey::Dec),
            (3, 1, _) => KeyAction::ScrollLR { right: false },
            (3, 2, _) => KeyAction::ScrollLR { right: true },
            (11, 1, _) => KeyAction::ScrollUD { down: false },
            (11, 2, _) => KeyAction::ScrollUD { down: true },
            (4, i, t) => KeyAction::Fire { interval: i, times: t },
            (5, 0, 0) => KeyAction::Combo,
            (5, lo, hi) => KeyAction::Media(u16::from_le_bytes([lo, hi])),
            (6, id, r) => KeyAction::Macro { id, repeat: MacroRepeat::from_byte(r) },
            (7, ..) => KeyAction::PollingRate,
            (8, 3, _) => KeyAction::LightToggle,
            (8, 4, _) => KeyAction::LightEffect,
            (9, ..) => KeyAction::Profile,
            (10, p, _) => KeyAction::DpiLock((p as u32 + 1) * 50),
            _ => KeyAction::Unknown(k),
        }
    }

    pub fn to_key(self) -> KeyFn {
        let k = |kind, p1, p2| KeyFn { kind, p1, p2 };
        match self {
            KeyAction::Off => k(0, 0, 0),
            KeyAction::Mouse(m) => k(1, m, 0),
            KeyAction::Dpi(DpiKey::Loop) => k(2, 1, 0),
            KeyAction::Dpi(DpiKey::Add) => k(2, 2, 0),
            KeyAction::Dpi(DpiKey::Dec) => k(2, 3, 0),
            KeyAction::ScrollLR { right } => k(3, if right { 2 } else { 1 }, 0),
            KeyAction::ScrollUD { down } => k(11, if down { 2 } else { 1 }, 0),
            KeyAction::Fire { interval, times } => k(4, interval.clamp(10, 255), times.min(3)),
            KeyAction::Combo => k(5, 0, 0),
            KeyAction::Media(code) => k(5, code as u8, (code >> 8) as u8),
            KeyAction::Macro { id, repeat } => k(6, id, repeat.to_byte()),
            KeyAction::PollingRate => k(7, 0, 0),
            KeyAction::Profile => k(9, 0, 0),
            KeyAction::DpiLock(dpi) => k(10, ((dpi / 50).max(1) - 1).min(255) as u8, 0),
            KeyAction::LightToggle => k(8, 3, 0),
            KeyAction::LightEffect => k(8, 4, 0),
            KeyAction::Unknown(kf) => kf,
        }
    }

    pub fn label(self) -> String {
        let mouse = |m: u8| match m {
            1 => "Botão esquerdo",
            2 => "Botão direito",
            4 => "Botão do meio",
            8 => "Voltar",
            0x10 => "Avançar",
            _ => "Botão do mouse (?)",
        };
        match self {
            KeyAction::Off => "Desativado".into(),
            KeyAction::Mouse(m) => mouse(m).into(),
            KeyAction::Dpi(DpiKey::Loop) => "DPI: alternar estágios".into(),
            KeyAction::Dpi(DpiKey::Add) => "DPI +".into(),
            KeyAction::Dpi(DpiKey::Dec) => "DPI -".into(),
            KeyAction::ScrollLR { right } => format!("Rolar para {}", if right { "a direita" } else { "a esquerda" }),
            KeyAction::ScrollUD { down } => format!("Rolar para {}", if down { "baixo" } else { "cima" }),
            KeyAction::Fire { interval, times } => format!("Fire (intervalo {interval} ms, {times} vezes)"),
            KeyAction::Combo => "Combinação de teclas".into(),
            KeyAction::Media(c) => format!("Mídia ({})", media_name(c).unwrap_or("outro")),
            KeyAction::Macro { id, .. } => format!("Macro {}", id + 1),
            KeyAction::PollingRate => "Alternar taxa de polling".into(),
            KeyAction::Profile => "Alternar perfil".into(),
            KeyAction::DpiLock(d) => format!("Trava de DPI ({d})"),
            KeyAction::LightToggle => "Ligar/desligar a luz".into(),
            KeyAction::LightEffect => "Trocar efeito de luz".into(),
            KeyAction::Unknown(k) => format!("Função {} ({}, {})", k.kind, k.p1, k.p2),
        }
    }
}

/// Teclas de midia do software oficial: (nome, usage de consumer control).
pub const MEDIA_KEYS: &[(&str, u16)] = &[
    ("Reproduzir/Pausar", 0xCD),
    ("Próxima faixa", 0xB5),
    ("Faixa anterior", 0xB6),
    ("Parar", 0xB7),
    ("Mudo", 0xE2),
    ("Volume +", 0xE9),
    ("Volume -", 0xEA),
    ("Player de mídia", 0x183),
    ("E-mail", 0x18A),
    ("Calculadora", 0x192),
    ("Meu computador", 0x194),
    ("Página inicial", 0x223),
    ("Pesquisar", 0x221),
    ("Navegador: avançar", 0x225),
    ("Navegador: voltar", 0x224),
    ("Navegador: parar", 0x226),
    ("Navegador: atualizar", 0x227),
    ("Favoritos", 0x22A),
];

pub fn media_name(code: u16) -> Option<&'static str> {
    MEDIA_KEYS.iter().find(|(_, c)| *c == code).map(|(n, _)| *n)
}

/// Atalho de uma tecla de midia: pressiona e solta o usage de consumer control.
pub fn media_shortcut(code: u16) -> Shortcut {
    let a = |state| Action { state, kind: CodeType::Media, code, delay: 0 };
    Shortcut { actions: vec![a(KeyState::Down), a(KeyState::Up)] }
}

/// Atalho de combinacao: pressiona as teclas na ordem e solta em ordem inversa (ate 3 teclas, como o app oficial).
pub fn combo_shortcut(keys: &[(CodeType, u16)]) -> Option<Shortcut> {
    if keys.is_empty() || keys.len() > 3 {
        return None;
    }
    let mut actions = Vec::new();
    for (kind, code) in keys {
        actions.push(Action { state: KeyState::Down, kind: *kind, code: *code, delay: 0 });
    }
    for (kind, code) in keys.iter().rev() {
        actions.push(Action { state: KeyState::Up, kind: *kind, code: *code, delay: 0 });
    }
    Some(Shortcut { actions })
}

/// Teclas fisicas do M815 e a funcao de fabrica (de `Config.ini` do software oficial).
/// Os demais indices (6, 7, 11..15) existem na flash, mas nao correspondem a botoes do mouse.
pub const PHYSICAL_KEYS: &[(usize, &str, KeyFn)] = &[
    (0, "Botão esquerdo", KeyFn { kind: 1, p1: 1, p2: 0 }),
    (1, "Botão direito", KeyFn { kind: 1, p1: 2, p2: 0 }),
    (2, "Roda (clique)", KeyFn { kind: 1, p1: 4, p2: 0 }),
    (3, "Lateral: voltar", KeyFn { kind: 1, p1: 8, p2: 0 }),
    (4, "Lateral: avançar", KeyFn { kind: 1, p1: 0x10, p2: 0 }),
    (5, "Botão DPI", KeyFn { kind: 2, p1: 1, p2: 0 }),
    (8, "Botão de luz", KeyFn { kind: 8, p1: 4, p2: 0 }),
    (9, "DPI +", KeyFn { kind: 2, p1: 2, p2: 0 }),
    (10, "DPI -", KeyFn { kind: 2, p1: 3, p2: 0 }),
];

/// O software oficial exige manter ao menos um botao esquerdo ("Must keep Left key").
pub fn has_left_button(f: &Flash) -> bool {
    PHYSICAL_KEYS.iter().any(|(i, ..)| KeyAction::from_key(f.key(*i)) == KeyAction::Mouse(MOUSE_LEFT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_every_variant() {
        let all = [
            KeyAction::Off,
            KeyAction::Mouse(1),
            KeyAction::Mouse(0x10),
            KeyAction::Dpi(DpiKey::Loop),
            KeyAction::Dpi(DpiKey::Add),
            KeyAction::Dpi(DpiKey::Dec),
            KeyAction::ScrollLR { right: true },
            KeyAction::ScrollLR { right: false },
            KeyAction::ScrollUD { down: true },
            KeyAction::ScrollUD { down: false },
            KeyAction::Fire { interval: 50, times: 2 },
            KeyAction::Combo,
            KeyAction::Media(0x183),
            KeyAction::Media(0xCD),
            KeyAction::Macro { id: 3, repeat: MacroRepeat::Times(5) },
            KeyAction::Macro { id: 0, repeat: MacroRepeat::UntilThisKey },
            KeyAction::Macro { id: 1, repeat: MacroRepeat::WhileHeld },
            KeyAction::PollingRate,
            KeyAction::Profile,
            KeyAction::DpiLock(800),
            KeyAction::LightToggle,
            KeyAction::LightEffect,
        ];
        for a in all {
            assert_eq!(KeyAction::from_key(a.to_key()), a, "{a:?}");
        }
    }

    #[test]
    fn matches_official_encodings() {
        // valores de driver (Language/0-English.xml)
        assert_eq!(KeyAction::Media(0x183).to_key(), KeyFn { kind: 5, p1: 0x83, p2: 0x01 });
        assert_eq!(KeyAction::DpiLock(100).to_key().p1, 0x01);
        assert_eq!(KeyAction::DpiLock(1200).to_key().p1, 0x17);
        assert_eq!(KeyAction::LightToggle.to_key(), KeyFn { kind: 8, p1: 3, p2: 0 });
        assert_eq!(KeyAction::ScrollUD { down: true }.to_key(), KeyFn { kind: 11, p1: 2, p2: 0 });
        assert_eq!(MacroRepeat::from_byte(253), MacroRepeat::UntilThisKey);
    }

    #[test]
    fn fire_limits() {
        assert_eq!(KeyAction::Fire { interval: 1, times: 9 }.to_key(), KeyFn { kind: 4, p1: 10, p2: 3 });
    }

    #[test]
    fn combo_press_then_release_in_reverse() {
        let s = combo_shortcut(&[(CodeType::Modify, 1), (CodeType::Normal, 6)]).unwrap();
        let st: Vec<_> = s.actions.iter().map(|a| (a.state, a.code)).collect();
        assert_eq!(st, vec![(KeyState::Down, 1), (KeyState::Down, 6), (KeyState::Up, 6), (KeyState::Up, 1)]);
        assert!(combo_shortcut(&[]).is_none());
        assert!(combo_shortcut(&[(CodeType::Normal, 4); 4]).is_none());
    }

    #[test]
    fn factory_defaults_keep_left() {
        let mut f = Flash::blank();
        for (i, _, k) in PHYSICAL_KEYS {
            f.set_key(*i, *k);
        }
        assert!(has_left_button(&f));
        f.set_key(0, KeyAction::Off.to_key());
        assert!(!has_left_button(&f));
    }
}
