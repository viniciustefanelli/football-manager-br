//! Motor de partidas: simulação minuto a minuto, determinística pela semente.
//! Não conhece banco nem interface: recebe `TeamSetup`, devolve `MatchOutcome`.
pub mod lineup;
mod sim;

pub use sim::{simulate, MatchSim};

use crate::ids::{ClubId, PlayerId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    GK,
    CB,
    LB,
    RB,
    DM,
    CM,
    AM,
    LW,
    RW,
    ST,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "GK" => Role::GK, "CB" => Role::CB, "LB" => Role::LB, "RB" => Role::RB, "DM" => Role::DM,
            "CM" => Role::CM, "AM" => Role::AM, "LW" => Role::LW, "RW" => Role::RW, "ST" => Role::ST,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::GK => "GK", Role::CB => "CB", Role::LB => "LB", Role::RB => "RB", Role::DM => "DM",
            Role::CM => "CM", Role::AM => "AM", Role::LW => "LW", Role::RW => "RW", Role::ST => "ST",
        }
    }
}

/// Características do Brasfoot (códigos 0 a 13), confirmadas contra o editor do usuário.
pub mod tr {
    pub const COL: u8 = 0; // colocação (goleiro)
    pub const DPE: u8 = 1; // defesa de pênalti
    pub const REF: u8 = 2; // reflexo
    pub const SGO: u8 = 3; // saída de gol
    pub const ARM: u8 = 4; // armação
    pub const CAB: u8 = 5; // cabeceio
    pub const CRU: u8 = 6; // cruzamento
    pub const DES: u8 = 7; // desarme
    pub const DRI: u8 = 8; // drible
    pub const FIN: u8 = 9; // finalização
    pub const MAR: u8 = 10; // marcação
    pub const PAS: u8 = 11; // passe
    pub const RES: u8 = 12; // resistência
    pub const VEL: u8 = 13; // velocidade
    pub const NAMES: [&str; 14] = ["Col", "DPe", "Ref", "SGo", "Arm", "Cab", "Cru", "Des", "Dri", "Fin", "Mar", "Pas", "Res", "Vel"];
}

#[derive(Debug, Clone)]
pub struct PlayerCard {
    pub id: PlayerId,
    pub name: String,
    pub natural: Role,
    /// Habilidade na escala do jogo (força do Brasfoot, tipicamente 35 a 70).
    pub ability: f64,
    pub traits: [Option<u8>; 2],
    pub age: i32,
    /// Forma física 0..=100 no início da partida.
    pub fitness: f64,
}

impl PlayerCard {
    pub fn has(&self, t: u8) -> bool {
        self.traits.contains(&Some(t))
    }
}

#[derive(Debug)]
pub struct Formation {
    pub name: &'static str,
    /// Ordem dos 11 espaços; o primeiro é sempre o goleiro.
    pub slots: [Role; 11],
    /// Perfil tático da formação, relativo ao 4-4-2 (1,00): meio, ataque pelo centro, ataque pelos
    /// lados, defesa pelo centro, defesa pelos lados. Escolha de projeto (diferenças de até ~8%).
    pub profile: [f64; 5],
}

use Role::*;
pub const FORMATIONS: &[Formation] = &[
    Formation { name: "4-4-2", slots: [GK, LB, CB, CB, RB, LW, CM, CM, RW, ST, ST], profile: [1.00, 1.00, 1.00, 1.00, 1.00] },
    // meio e jogo pelos lados mais fortes; defesa um pouco exposta
    Formation { name: "4-3-3", slots: [GK, LB, CB, CB, RB, CM, DM, CM, LW, ST, RW], profile: [1.05, 0.98, 1.06, 0.97, 0.96] },
    // equilibrado, dois volantes protegem a defesa
    Formation { name: "4-2-3-1", slots: [GK, LB, CB, CB, RB, DM, DM, LW, AM, RW, ST], profile: [1.04, 0.97, 1.00, 1.03, 0.99] },
    // meio povoado e defesa sólida, ataque isolado
    Formation { name: "4-5-1", slots: [GK, LB, CB, CB, RB, LW, CM, DM, DM, RW, ST], profile: [1.06, 0.90, 0.95, 1.04, 1.02] },
    // três zagueiros e alas: forte no centro, vulnerável pelos lados
    Formation { name: "3-5-2", slots: [GK, CB, CB, CB, LW, CM, DM, CM, RW, ST, ST], profile: [1.05, 1.02, 1.04, 1.05, 0.90] },
    // retranca: fechada pelos lados e pelo centro
    Formation { name: "5-3-2", slots: [GK, LB, CB, CB, CB, RB, DM, CM, CM, ST, ST], profile: [1.02, 0.92, 0.90, 1.06, 1.06] },
    // ataque total, defesa de três com laterais ofensivos
    Formation { name: "3-4-3", slots: [GK, CB, CB, CB, LB, CM, CM, RB, LW, ST, RW], profile: [1.00, 1.04, 1.07, 0.95, 0.90] },
];

pub fn formation_by_name(name: &str) -> Option<&'static Formation> {
    FORMATIONS.iter().find(|f| f.name == name)
}

/// Seis eixos táticos, todos de -2 a +2. Zero é o neutro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tactics {
    /// -2 muito defensivo ... +2 muito ofensivo.
    pub mentality: i8,
    /// Intensidade da marcação pressão: 0 neutro, +2 pressão alta (cansa e faz mais faltas).
    pub pressing: i8,
    /// -2 linha recuada ... +2 linha alta.
    pub def_line: i8,
    /// -2 lento ... +2 acelerado (mais lances para os dois lados, mais desgaste).
    pub tempo: i8,
    /// -2 pelo meio ... +2 pelos lados.
    pub width: i8,
    /// -2 contra-ataque ... +2 posse de bola.
    pub style: i8,
}

impl Tactics {
    pub const NEUTRAL: Tactics = Tactics { mentality: 0, pressing: 0, def_line: 0, tempo: 0, width: 0, style: 0 };
    pub fn is_valid(&self) -> bool {
        [self.mentality, self.pressing, self.def_line, self.tempo, self.width, self.style].iter().all(|v| (-2..=2).contains(v))
    }
}

impl Default for Tactics {
    fn default() -> Self {
        Tactics::NEUTRAL
    }
}

#[derive(Debug, Clone)]
pub struct TeamSetup {
    pub club_id: ClubId,
    pub name: String,
    pub formation: &'static Formation,
    /// 11 titulares, na ordem dos espaços da formação.
    pub lineup: Vec<PlayerCard>,
    pub bench: Vec<PlayerCard>,
    pub tactics: Tactics,
    /// `true`: o motor decide substituições por cansaço e ajusta a mentalidade pelo placar.
    pub ai: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Goal,
    Yellow,
    Red,
    Injury,
    Sub,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Goal => "goal", EventKind::Yellow => "yellow", EventKind::Red => "red",
            EventKind::Injury => "injury", EventKind::Sub => "sub",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Event {
    pub minute: u32,
    pub kind: EventKind,
    /// 0 mandante, 1 visitante.
    pub side: usize,
    /// Gol: autor. Cartão/lesão: o jogador. Substituição: quem sai.
    pub player: PlayerId,
    /// Gol: assistente. Substituição: quem entra.
    pub other: Option<PlayerId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamStats {
    pub possession_pct: u32,
    pub shots: u32,
    pub shots_on_target: u32,
    pub corners: u32,
    pub fouls: u32,
    pub yellow: u32,
    pub red: u32,
    pub injuries: u32,
    pub subs: u32,
}

#[derive(Debug, Clone)]
pub struct PlayerLine {
    pub id: PlayerId,
    pub side: usize,
    pub started: bool,
    pub minutes: u32,
    pub goals: u32,
    pub assists: u32,
    pub shots: u32,
    pub shots_on_target: u32,
    pub yellow: u32,
    pub red: u32,
    /// Nota x 10 (65 = 6,5).
    pub rating_x10: i32,
    /// Jogos de ausência por lesão sofrida nesta partida (0 = sem lesão).
    pub injured_matches: u32,
    pub fatigue_end: f64,
}

#[derive(Debug, Clone)]
pub struct MatchOutcome {
    pub goals: [u32; 2],
    pub events: Vec<Event>,
    pub stats: [TeamStats; 2],
    pub players: Vec<PlayerLine>,
    pub minutes: u32,
}
