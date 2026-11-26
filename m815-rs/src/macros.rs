//! Macros (16 x 0x180 bytes a partir de 0x300) e atalhos (16 x 0x20 bytes a partir de 0x100).
//!
//! Macro: `[0]` tamanho do nome (1..=30), `[1..]` nome (Windows-1252), `[0x1F]` numero de acoes (2..=70),
//! acoes de 5 bytes a partir de 0x20: `[estado|tipo, valor0, valor1, atraso_hi, atraso_lo]`, e depois um
//! checksum `0x55 - soma(bytes 0x1F .. fim)`.
//! Atalho: `[0]` numero de acoes (2..=6), acoes de 3 bytes `[estado|tipo, valor0, valor1]` e checksum
//! `0x55 - soma(bytes 0 .. fim)`.
//! Estado: `0x80` = tecla pressionada, `0x40` = solta, `0` = nenhum. Tipo nos 4 bits baixos.
use crate::keys::KEYS;
use crate::protocol::checksum;

pub const MACRO_SIZE: usize = 0x180;
pub const SHORTCUT_SIZE: usize = 0x20;
pub const MAX_MACRO_ACTIONS: usize = 70;
pub const MAX_SHORTCUT_ACTIONS: usize = 6;
pub const MAX_NAME: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Down,
    Up,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeType {
    Modify = 0,
    Normal = 1,
    Media = 2,
    Power = 3,
    Mouse = 4,
    MoveXY = 5,
}

impl CodeType {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => CodeType::Modify,
            1 => CodeType::Normal,
            2 => CodeType::Media,
            3 => CodeType::Power,
            4 => CodeType::Mouse,
            5 => CodeType::MoveXY,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Action {
    pub state: KeyState,
    pub kind: CodeType,
    /// Codigo de 16 bits (little-endian nos bytes 1 e 2 da acao).
    pub code: u16,
    /// Atraso (ms) depois desta acao. So existe em macros.
    pub delay: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Macro {
    pub name: String,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub actions: Vec<Action>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MacroError {
    #[error("nome vazio ou com 30 caracteres ou mais")]
    Name,
    #[error("a macro precisa de 2 a 70 acoes (tem {0})")]
    MacroActions(usize),
    #[error("o atalho precisa de 2 a 6 acoes (tem {0})")]
    ShortcutActions(usize),
    #[error("tecla desconhecida: {0}")]
    UnknownKey(String),
    #[error("linha invalida: {0}")]
    Line(String),
}

fn state_bits(s: KeyState) -> u8 {
    match s {
        KeyState::Down => 0x80,
        KeyState::Up => 0x40,
        KeyState::None => 0,
    }
}

fn state_from(b: u8) -> KeyState {
    match b & 0xC0 {
        0x80 => KeyState::Down,
        0x40 => KeyState::Up,
        _ => KeyState::None,
    }
}

fn latin1(s: &str) -> Option<Vec<u8>> {
    s.chars().map(|c| u8::try_from(c as u32).ok()).collect()
}

impl Macro {
    pub fn encode(&self) -> Result<[u8; MACRO_SIZE], MacroError> {
        let name = latin1(&self.name).ok_or(MacroError::Name)?;
        // O firmware aceita ate 30, mas o software oficial so grava nomes com menos de 30 caracteres.
        if name.is_empty() || name.len() >= MAX_NAME {
            return Err(MacroError::Name);
        }
        let n = self.actions.len();
        if !(2..=MAX_MACRO_ACTIONS).contains(&n) {
            return Err(MacroError::MacroActions(n));
        }
        let mut b = [0u8; MACRO_SIZE];
        b[0] = name.len() as u8;
        b[1..1 + name.len()].copy_from_slice(&name);
        b[0x1F] = n as u8;
        for (i, a) in self.actions.iter().enumerate() {
            let o = 0x20 + 5 * i;
            b[o] = state_bits(a.state) | (a.kind as u8 & 0x0F);
            b[o + 1] = a.code as u8;
            b[o + 2] = (a.code >> 8) as u8;
            b[o + 3] = (a.delay >> 8) as u8;
            b[o + 4] = a.delay as u8;
        }
        let end = 0x20 + 5 * n;
        b[end] = checksum(&b[0x1F..end]);
        Ok(b)
    }

    /// `None` se o bloco esta vazio ou invalido (checksum, contagem ou nome fora do esperado).
    pub fn decode(b: &[u8]) -> Option<Macro> {
        if b.len() < MACRO_SIZE {
            return None;
        }
        let n = b[0x1F] as usize;
        if !(2..=MAX_MACRO_ACTIONS).contains(&n) {
            return None;
        }
        let end = 0x20 + 5 * n;
        if b[end] != checksum(&b[0x1F..end]) {
            return None;
        }
        let nl = b[0] as usize;
        if !(1..=MAX_NAME).contains(&nl) {
            return None;
        }
        let name: String = b[1..1 + nl].iter().map(|c| *c as char).collect();
        let actions = (0..n)
            .map(|i| {
                let o = 0x20 + 5 * i;
                Some(Action {
                    state: state_from(b[o]),
                    kind: CodeType::from_u8(b[o] & 0x0F)?,
                    code: u16::from_le_bytes([b[o + 1], b[o + 2]]),
                    delay: u16::from_be_bytes([b[o + 3], b[o + 4]]),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Macro { name, actions })
    }

    /// Le um roteiro simples, uma instrucao por linha (veja `parse_script`).
    pub fn from_script(name: &str, script: &str) -> Result<Macro, MacroError> {
        Ok(Macro { name: name.to_string(), actions: parse_script(script)? })
    }
}

impl Shortcut {
    pub fn encode(&self) -> Result<[u8; SHORTCUT_SIZE], MacroError> {
        let n = self.actions.len();
        if !(2..=MAX_SHORTCUT_ACTIONS).contains(&n) {
            return Err(MacroError::ShortcutActions(n));
        }
        let mut b = [0u8; SHORTCUT_SIZE];
        b[0] = n as u8;
        for (i, a) in self.actions.iter().enumerate() {
            let o = 1 + 3 * i;
            b[o] = state_bits(a.state) | (a.kind as u8 & 0x0F);
            b[o + 1] = a.code as u8;
            b[o + 2] = (a.code >> 8) as u8;
        }
        let end = 1 + 3 * n;
        b[end] = checksum(&b[..end]);
        Ok(b)
    }

    pub fn decode(b: &[u8]) -> Option<Shortcut> {
        if b.len() < SHORTCUT_SIZE {
            return None;
        }
        let n = b[0] as usize;
        if !(2..=MAX_SHORTCUT_ACTIONS).contains(&n) {
            return None;
        }
        let end = 1 + 3 * n;
        if b[end] != checksum(&b[..end]) {
            return None;
        }
        let actions = (0..n)
            .map(|i| {
                let o = 1 + 3 * i;
                Some(Action {
                    state: state_from(b[o]),
                    kind: CodeType::from_u8(b[o] & 0x0F)?,
                    code: u16::from_le_bytes([b[o + 1], b[o + 2]]),
                    delay: 0,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Shortcut { actions })
    }
}

pub fn lookup_key(name: &str) -> Result<(CodeType, u16), MacroError> {
    let n = name.to_ascii_lowercase();
    let n = match n.as_str() {
        "esc" => "escape",
        "ctrl" | "lctrl" => "lctrl",
        "shift" | "lshift" => "lshift",
        "alt" | "lalt" => "lalt",
        "win" | "lwin" => "lwin",
        "space" => "space",
        "del" => "delete",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        other => other,
    };
    let n = if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() { format!("d{n}") } else { n.to_string() };
    KEYS.iter()
        .find(|(k, _, _)| *k == n)
        .map(|(_, t, c)| (*t, *c))
        .ok_or_else(|| MacroError::UnknownKey(name.to_string()))
}

pub fn mouse_mask(name: &str) -> Option<u16> {
    Some(match name.to_ascii_lowercase().as_str() {
        "left" => 1,
        "right" => 2,
        "middle" => 4,
        "back" => 8,
        "forward" => 0x10,
        _ => return None,
    })
}

/// Roteiro de macro, uma instrucao por linha (`#` comenta):
/// `down <tecla>`, `up <tecla>`, `tap <tecla>`, `mdown <botao>`, `mup <botao>`, `click <botao>`, `delay <ms>`.
/// `delay` soma o tempo a acao anterior. Botoes: left, right, middle, back, forward.
pub fn parse_script(script: &str) -> Result<Vec<Action>, MacroError> {
    let mut v: Vec<Action> = Vec::new();
    let push = |v: &mut Vec<Action>, state, kind, code| v.push(Action { state, kind, code, delay: 0 });
    for raw in script.lines() {
        let line = raw.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        let (op, arg) = (it.next().unwrap(), it.next());
        let bad = || MacroError::Line(line.to_string());
        match (op, arg) {
            ("down" | "up" | "tap", Some(k)) => {
                let (t, c) = lookup_key(k)?;
                if op != "up" {
                    push(&mut v, KeyState::Down, t, c);
                }
                if op != "down" {
                    push(&mut v, KeyState::Up, t, c);
                }
            }
            ("mdown" | "mup" | "click", Some(b)) => {
                let m = mouse_mask(b).ok_or_else(bad)?;
                if op != "mup" {
                    push(&mut v, KeyState::Down, CodeType::Mouse, m);
                }
                if op != "mdown" {
                    push(&mut v, KeyState::Up, CodeType::Mouse, m);
                }
            }
            ("delay", Some(ms)) => {
                let ms: u32 = ms.parse().map_err(|_| bad())?;
                let last = v.last_mut().ok_or_else(bad)?;
                last.delay = (last.delay as u32 + ms).min(65535) as u16;
            }
            _ => return Err(bad()),
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Macro {
        Macro::from_script("teste", "down ctrl\ntap c\nup ctrl\ndelay 50\nclick left").unwrap()
    }

    #[test]
    fn macro_roundtrip_and_layout() {
        let m = sample();
        let b = m.encode().unwrap();
        assert_eq!(b[0], 5);
        assert_eq!(&b[1..6], b"teste");
        assert_eq!(b[0x1F], 6);
        // 1a acao: ctrl pressionada (Modify=0, mascara 1)
        assert_eq!(&b[0x20..0x25], &[0x80, 1, 0, 0, 0]);
        // 2a e 3a acoes: c pressionada e solta (Normal=1, usage 6)
        assert_eq!(&b[0x25..0x2A], &[0x81, 6, 0, 0, 0]);
        assert_eq!(&b[0x2A..0x2F], &[0x41, 6, 0, 0, 0]);
        // 4a acao (soltar ctrl) recebeu o atraso de 50 ms
        assert_eq!(&b[0x2F..0x34], &[0x40, 1, 0, 0, 50]);
        let end = 0x20 + 5 * 6;
        assert_eq!(b[end], checksum(&b[0x1F..end]));
        assert_eq!(Macro::decode(&b), Some(m));
    }

    #[test]
    fn macro_rejects_corruption_and_bad_sizes() {
        let mut b = sample().encode().unwrap();
        b[0x22] ^= 1;
        assert_eq!(Macro::decode(&b), None);
        assert_eq!(Macro::decode(&[0xFF; MACRO_SIZE]), None);
        let short = Macro { name: "x".into(), actions: sample().actions[..1].to_vec() };
        assert_eq!(short.encode(), Err(MacroError::MacroActions(1)));
        let long = Macro { name: "x".into(), actions: vec![sample().actions[0]; 71] };
        assert_eq!(long.encode(), Err(MacroError::MacroActions(71)));
        let nameless = Macro { name: String::new(), actions: sample().actions };
        assert_eq!(nameless.encode(), Err(MacroError::Name));
    }

    #[test]
    fn shortcut_roundtrip() {
        let (t, c) = lookup_key("lctrl").unwrap();
        let (t2, c2) = lookup_key("c").unwrap();
        let s = Shortcut {
            actions: vec![
                Action { state: KeyState::Down, kind: t, code: c, delay: 0 },
                Action { state: KeyState::Down, kind: t2, code: c2, delay: 0 },
                Action { state: KeyState::Up, kind: t2, code: c2, delay: 0 },
                Action { state: KeyState::Up, kind: t, code: c, delay: 0 },
            ],
        };
        let b = s.encode().unwrap();
        assert_eq!(b[0], 4);
        assert_eq!(b[1 + 3 * 4], checksum(&b[..1 + 3 * 4]));
        assert_eq!(Shortcut::decode(&b), Some(s));
        assert_eq!(Shortcut::decode(&[0u8; SHORTCUT_SIZE]), None);
    }

    #[test]
    fn key_lookup() {
        assert_eq!(lookup_key("A").unwrap(), (CodeType::Normal, 4));
        assert_eq!(lookup_key("shift").unwrap(), (CodeType::Modify, 2));
        assert_eq!(lookup_key("1").unwrap(), (CodeType::Normal, 30));
        assert_eq!(lookup_key("f12").unwrap(), (CodeType::Normal, 69));
        assert!(matches!(lookup_key("xyz"), Err(MacroError::UnknownKey(_))));
    }

    #[test]
    fn script_errors() {
        assert!(parse_script("delay 10").is_err());
        assert!(parse_script("click banana").is_err());
        assert!(parse_script("jump a").is_err());
        assert_eq!(parse_script("# so comentario\n").unwrap(), vec![]);
    }
}
