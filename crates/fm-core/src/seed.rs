//! Mundo SINTÉTICO para testes e desenvolvimento.
//!
//! Tudo aqui é marcado `data_quality='synthetic'`. NÃO é dado real e nunca deve ser
//! apresentado como tal. Os dados reais entram na Fase 2 via DataImporter, com fonte e licença.
use crate::date::Date;
use crate::db::{meta_set, migrations};
use crate::error::Result;
use crate::ids::*;
use crate::rng::Rng;
use crate::season;
use rusqlite::{params, Connection, TransactionBehavior};

#[derive(Debug, Clone)]
pub struct SyntheticSpec {
    pub leagues: usize,
    pub clubs_per_league: usize,
    pub players_per_club: usize,
    pub start_year: i32,
    pub seed: u64,
}

impl Default for SyntheticSpec {
    fn default() -> Self {
        Self { leagues: 1, clubs_per_league: 20, players_per_club: 25, start_year: 2026, seed: 42 }
    }
}

const POSITIONS: [&str; 10] = ["GK", "CB", "LB", "RB", "DM", "CM", "AM", "LW", "RW", "ST"];
const SQUAD_SHAPE: [usize; 25] = [0, 0, 0, 1, 1, 1, 1, 2, 3, 4, 4, 5, 5, 5, 6, 6, 7, 8, 8, 9, 9, 9, 1, 5, 7];

/// Salário anual SINTÉTICO na mesma escala do Brasfoot (cópia simplificada do modelo calibrado de fm-import):
/// mensal em mil reais = -1,71 + 2,27 x habilidade, piso de 20 mil.
fn synthetic_annual_salary_cents(ca: i64) -> i64 {
    let monthly_k = (-1.71 + 2.27 * ca as f64).max(20.0);
    (monthly_k * 1_200_000.0).round() as i64
}

pub fn init_career_meta(conn: &Connection, career_id: &CareerId, name: &str) -> Result<()> {
    meta_set(conn, "career_id", career_id.as_str())?;
    meta_set(conn, "career_name", name)?;
    meta_set(conn, "game_version", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

pub fn build_synthetic_world(conn: &mut Connection, spec: &SyntheticSpec) -> Result<()> {
    debug_assert_eq!(migrations::current_version(conn)?, migrations::LATEST_VERSION);
    let mut rng = Rng::new(spec.seed);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let country = CountryId::new();
    tx.execute("INSERT INTO countries(id,code,name) VALUES(?1,'SYN','País Sintético')", [&country])?;
    let today = Date::new(spec.start_year, 1, 1);

    for l in 0..spec.leagues {
        let league = LeagueId::new();
        tx.execute(
            "INSERT INTO leagues(id,country_id,name,tier) VALUES(?1,?2,?3,?4)",
            params![league, country, format!("Liga Sintética {}", l + 1), l as i64 + 1],
        )?;
        for c in 0..spec.clubs_per_league {
            let club = ClubId::new();
            // forças diferentes de propósito: clubes NÃO são artificialmente equilibrados
            let strength = 38.0 + 17.0 * (1.0 - c as f64 / spec.clubs_per_league.max(1) as f64) - 4.0 * l as f64;
            tx.execute(
                "INSERT INTO clubs(id,name,short_name,country_id,league_id,city,stadium,capacity,reputation,
                   primary_color,secondary_color,initial_balance_cents,balance_cents,user_controlled,
                   data_source,data_quality,last_updated)
                 VALUES(?1,?2,?3,?4,?5,'Cidade Sintética','Estádio Sintético',?6,?7,'#222222','#DDDDDD',?8,?8,0,
                   'synthetic-generator','synthetic',?9)",
                params![club, format!("Clube Sintético L{}C{:02}", l + 1, c + 1), format!("S{}{:02}", l + 1, c + 1),
                        country, league, 20_000 + rng.range(0, 40_000), (50.0 + 30.0 * (1.0 - c as f64 / spec.clubs_per_league.max(1) as f64) - 8.0 * l as f64).clamp(1.0, 100.0) as i64,
                        50_000_000_00_i64, today.to_string()],
            )?;
            for p in 0..spec.players_per_club {
                let pos = POSITIONS[SQUAD_SHAPE[p % SQUAD_SHAPE.len()]];
                let age = rng.range(17, 37);
                let ca = (strength + rng.range(-12, 12) as f64).clamp(1.0, 95.0) as i64;
                let headroom = if age < 24 { rng.range(3, 20) } else if age < 30 { rng.range(0, 6) } else { 0 };
                let pot = (ca + headroom).min(100);
                let birth = Date::new(spec.start_year - age as i32, rng.range(1, 12) as u32, rng.range(1, 28) as u32);
                let pid = PlayerId::new();
                tx.execute(
                    "INSERT INTO players(id,name,birth_date,nationality_id,club_id,primary_position,
                       current_ability,potential,data_source,data_quality,last_updated,trait1,trait2)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'synthetic-generator','synthetic',?9,?10,?11)",
                    params![pid, format!("Jogador Sintético {}-{:02}-{:02}", l + 1, c + 1, p + 1),
                            birth.to_string(), country, club, pos, ca, pot, today.to_string(),
                            if pos == "GK" { rng.range(0, 3) } else { rng.range(4, 13) }, if pos == "GK" { rng.range(0, 3) } else { rng.range(4, 13) }],
                )?;
                let years = rng.range(1, 4) as i32;
                tx.execute(
                    "INSERT INTO contracts(id,player_id,club_id,parent_club_id,kind,status,salary_cents,start_date,end_date,data_quality)
                     VALUES(?1,?2,?3,NULL,'permanent','active',?4,?5,?6,'synthetic')",
                    params![ContractId::new(), pid, club, synthetic_annual_salary_cents(ca), today.to_string(),
                            Date::new(spec.start_year + years - 1, 12, 31).to_string()],
                )?;
            }
        }
    }
    season::start_season(&tx, spec.start_year)?;
    tx.commit()?;
    Ok(())
}

/// PLACEHOLDER de partidas, usado só para exercitar saves/temporadas nos testes.
/// O motor de partidas real (MatchEngine) é a Fase 3.
pub fn play_all_scheduled_placeholder(conn: &mut Connection, rng: &mut Rng) -> Result<usize> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let strength: std::collections::HashMap<ClubId, f64> = tx
        .prepare("SELECT club_id, AVG(current_ability) FROM players WHERE club_id IS NOT NULL GROUP BY club_id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let todo: Vec<(MatchId, ClubId, ClubId)> = tx
        .prepare("SELECT id,home_club_id,away_club_id FROM matches WHERE status='scheduled' ORDER BY match_date,id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, h, a) in &todo {
        let diff = strength.get(h).copied().unwrap_or(50.0) - strength.get(a).copied().unwrap_or(50.0);
        let hg = rng.poisson(1.4 * (diff / 30.0).exp() * 1.1) as u32;
        let ag = rng.poisson(1.1 * (-diff / 30.0).exp()) as u32;
        crate::competition::record_result(&tx, id, hg, ag)?;
    }
    if let Some(last) = tx.query_row("SELECT MAX(match_date) FROM matches", [], |r| r.get::<_, Option<String>>(0))? {
        tx.execute("UPDATE game_state SET game_date=?1 WHERE id=1", [last])?;
    }
    tx.commit()?;
    Ok(todo.len())
}

/// Gera uma transferência válida (determinística pela semente) para testes e ferramentas internas.
pub fn random_transfer(conn: &Connection, rng: &mut Rng) -> Result<crate::transfer::TransferRequest> {
    let players: Vec<PlayerId> = conn
        .prepare("SELECT id FROM players WHERE club_id IS NOT NULL ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let pid = players[rng.range(0, players.len() as i64 - 1) as usize].clone();
    let current: ClubId = conn.query_row("SELECT club_id FROM players WHERE id=?1", [&pid], |r| r.get(0))?;
    let clubs: Vec<ClubId> = conn
        .prepare("SELECT id FROM clubs WHERE id != ?1 ORDER BY id")?
        .query_map([&current], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let to = clubs[rng.range(0, clubs.len() as i64 - 1) as usize].clone();
    Ok(crate::transfer::TransferRequest {
        player_id: pid,
        to_club_id: to,
        fee_cents: rng.range(0, 2_000_000_00),
        salary_cents: rng.range(100_000_00, 900_000_00),
        contract_years: rng.range(1, 4) as i32,
    })
}
