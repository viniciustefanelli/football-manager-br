//! Decodificação dos arquivos do Brasfoot (`.ban` de times e `.cfg` de ligas).
//!
//! Os nomes de campo do formato são ofuscados (`a`, `b`, `hash`...). O significado de cada um foi
//! DEDUZIDO por comparação com o editor de saves do usuário (ver docs/DATA_METHODOLOGY.md) e
//! está marcado abaixo como [confirmado] (conferido em amostra) ou [inferido].
use crate::javaser::{self, JObject, JValue};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BrasfootError {
    #[error("{0}")]
    Java(#[from] javaser::JavaSerError),
    #[error("arquivo inesperado: {0}")]
    Shape(String),
    #[error("campo '{0}' ausente ou com tipo inesperado")]
    Field(&'static str),
    #[error("erro de E/S: {0}")]
    Io(#[from] std::io::Error),
}
type Res<T> = Result<T, BrasfootError>;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BanPlayer {
    pub name: String,
    /// `c` [confirmado]: id numérico do país (ver `load_country_codes`).
    pub nationality_id: i32,
    /// `d` [confirmado].
    pub age: i32,
    /// `e` [confirmado]: 0 goleiro, 1 lateral, 2 zagueiro, 3 meia, 4 atacante.
    pub position: i32,
    /// `f` [padrão observado em 3 times]: marca jogadores de "destaque" do elenco (~+9 de força).
    pub tier_f: bool,
    /// `i` [confirmado 32/32]: coluna "Lado" do editor = lado do campo em que atua (0 direito, 1 esquerdo).
    /// NÃO é o pé dominante, que o Brasfoot não informa.
    pub left_sided: bool,
    /// `g`, `h` [confirmado]: características 1 e 2 (0 a 13).
    pub trait1: i32,
    pub trait2: i32,
    /// `hash` [confirmado, 75 de 76]: "Potencial" do editor, escala 0 a 10.
    pub potential: i32,
    /// `b` [confirmado]: estrela local.
    pub star_local: bool,
    /// `j` [inferido]: estrela mundial (só 4 casos em 110 mil jogadores, sem amostra conferida).
    pub star_world: bool,
    /// `tid`: ID externo de origem desconhecida (preenchido em ~31% dos jogadores).
    pub ext_id: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BanTeam {
    /// `d`: apelido único do time (ex.: `cruzeiro_bra`). Usado como ID externo.
    pub slug: String,
    pub name: String,
    pub stadium: String,
    pub coach: String,
    /// `a`: id numérico do país.
    pub country_id: i32,
    /// `b` [inferido]: estado (só brasileiros; 255 e 0 = sem estado).
    pub state_id: i32,
    /// `c` [confirmado 22/22]: "Nível".
    pub level: i32,
    /// `g` [confirmado]: capacidade do estádio.
    pub capacity: i32,
    /// `n` [confirmado 20/20]: Reputação (0 municipal, 1 estadual, 2 regional, 3 nacional, 4 continental, 5 mundial).
    pub reputation: i32,
    /// `o`: significado desconhecido (0 a 5). Preservado.
    pub o_raw: i32,
    pub color1: String,
    pub color2: String,
    pub valid: bool,
    pub format_version: i32,
    pub players: Vec<BanPlayer>,
}

fn int(o: &JObject, name: &'static str) -> Res<i32> {
    o.field(name).and_then(JValue::as_i64).and_then(|v| i32::try_from(v).ok()).ok_or(BrasfootError::Field(name))
}
fn boolean(o: &JObject, name: &'static str) -> Res<bool> {
    o.field(name).and_then(JValue::as_bool).ok_or(BrasfootError::Field(name))
}
/// Texto obrigatório (a ausência é erro; `null` vira vazio).
fn text(o: &JObject, name: &'static str) -> Res<String> {
    match o.field(name) {
        Some(JValue::Str(s)) => Ok(s.to_string()),
        Some(JValue::Null) => Ok(String::new()),
        _ => Err(BrasfootError::Field(name)),
    }
}
fn list<'a>(o: &'a JObject, name: &'static str) -> Res<Vec<&'a JValue>> {
    match o.field(name) {
        Some(JValue::Obj(l)) => Ok(l.list_items()),
        Some(JValue::Null) => Ok(vec![]),
        _ => Err(BrasfootError::Field(name)),
    }
}

const MAX_PLAYERS: usize = 200;

pub fn parse_ban(bytes: &[u8]) -> Res<BanTeam> {
    let root = javaser::parse(bytes)?;
    let t = root.as_obj().ok_or_else(|| BrasfootError::Shape("raiz não é objeto".into()))?;
    if t.class_name() != "e.t" {
        return Err(BrasfootError::Shape(format!("classe raiz '{}' (esperado e.t)", t.class_name())));
    }
    let raw = list(t, "l")?;
    if raw.len() > MAX_PLAYERS {
        return Err(BrasfootError::Shape(format!("{} jogadores (limite {MAX_PLAYERS})", raw.len())));
    }
    let mut players = Vec::with_capacity(raw.len());
    for p in raw {
        let p = p.as_obj().ok_or_else(|| BrasfootError::Shape("jogador não é objeto".into()))?;
        if p.class_name() != "e.g" {
            return Err(BrasfootError::Shape(format!("jogador de classe '{}'", p.class_name())));
        }
        players.push(BanPlayer {
            name: text(p, "a")?,
            nationality_id: int(p, "c")?,
            age: int(p, "d")?,
            position: int(p, "e")?,
            tier_f: int(p, "f")? != 0,
            left_sided: int(p, "i")? != 0,
            trait1: int(p, "g")?,
            trait2: int(p, "h")?,
            potential: int(p, "hash")?,
            star_local: boolean(p, "b")?,
            star_world: boolean(p, "j")?,
            ext_id: p.field("tid").and_then(JValue::as_i64).ok_or(BrasfootError::Field("tid"))?,
        });
    }
    Ok(BanTeam {
        slug: text(t, "d")?,
        name: text(t, "e")?,
        stadium: text(t, "f")?,
        coach: text(t, "h")?,
        country_id: int(t, "a")?,
        state_id: int(t, "b")?,
        level: int(t, "c")?,
        capacity: int(t, "g")?,
        reputation: int(t, "n")?,
        o_raw: int(t, "o")?,
        color1: text(t, "cor1")?,
        color2: text(t, "cor2")?,
        valid: boolean(t, "valid")?,
        format_version: int(t, "vid")?,
        players,
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DivisionConfig {
    pub country_id: i32,
    pub division: i32,
    pub league_name: String,
    pub division_name: String,
    pub n_teams: i32,
    pub n_relegated: i32,
    pub two_legs: bool,
    pub n_groups: i32,
}

pub fn parse_cfg(bytes: &[u8]) -> Res<Vec<DivisionConfig>> {
    let root = javaser::parse(bytes)?;
    let r = root.as_obj().ok_or_else(|| BrasfootError::Shape("raiz não é objeto".into()))?;
    if r.class_name() != "est.ArrayLigaType" {
        return Err(BrasfootError::Shape(format!("classe raiz '{}' (esperado est.ArrayLigaType)", r.class_name())));
    }
    let mut out = vec![];
    for d in list(r, "a")? {
        let d = d.as_obj().ok_or_else(|| BrasfootError::Shape("divisão não é objeto".into()))?;
        out.push(DivisionConfig {
            country_id: int(d, "pais")?,
            division: int(d, "divisao")?,
            league_name: text(d, "nome")?,
            division_name: text(d, "nomeDivisao")?,
            n_teams: int(d, "nTimes")?,
            n_relegated: int(d, "nRebaixados")?,
            two_legs: boolean(d, "doisTurnos")?,
            n_groups: int(d, "nGrupos")?,
        });
    }
    Ok(out)
}

fn is_junk(name: &str) -> bool {
    name.starts_with("._") || name == ".DS_Store" // lixo que o macOS coloca dentro de zips
}

const MAX_FILE: u64 = 2 * 1024 * 1024;

/// Lê todos os `.cfg` e devolve id numérico do país -> código do Brasfoot (nome do arquivo).
pub fn load_league_configs(dir: &Path) -> Res<(BTreeMap<i32, String>, BTreeMap<String, Vec<DivisionConfig>>)> {
    let mut codes = BTreeMap::new();
    let mut cfgs = BTreeMap::new();
    let mut files: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    files.sort_by_key(|e| e.file_name());
    for e in files {
        let name = e.file_name().to_string_lossy().to_string();
        if is_junk(&name) || !name.ends_with(".cfg") || e.metadata()?.len() > MAX_FILE {
            continue;
        }
        let code = name.trim_end_matches(".cfg").to_string();
        let divs = parse_cfg(&std::fs::read(e.path())?)?;
        if let Some(first) = divs.first() {
            codes.insert(first.country_id, code.clone());
        }
        cfgs.insert(code, divs);
    }
    Ok((codes, cfgs))
}

pub struct Dataset {
    pub teams: Vec<BanTeam>,
    /// (arquivo, motivo) dos que não puderam ser lidos.
    pub failures: Vec<(String, String)>,
}

pub fn load_teams_dir(dir: &Path) -> Res<Dataset> {
    let mut files: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    files.sort_by_key(|e| e.file_name());
    let (mut teams, mut failures) = (vec![], vec![]);
    for e in files {
        let name = e.file_name().to_string_lossy().to_string();
        if is_junk(&name) || !name.ends_with(".ban") {
            continue;
        }
        if e.metadata()?.len() > MAX_FILE {
            failures.push((name, "arquivo grande demais".into()));
            continue;
        }
        match std::fs::read(e.path()).map_err(BrasfootError::from).and_then(|b| parse_ban(&b)) {
            Ok(t) => teams.push(t),
            Err(err) => failures.push((name, err.to_string())),
        }
    }
    Ok(Dataset { teams, failures })
}
