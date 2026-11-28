//! Migrations versionadas via PRAGMA user_version.
//!
//! REGRAS: (1) nunca editar uma migration já publicada; crie a próxima.
//! (2) cada migration roda em transação junto com a atualização da versão.
//! (3) o SaveSystem faz cópia de segurança do save antes de migrar.
use crate::error::{FmError, Result};
use rusqlite::Connection;

const V1: &str = r#"
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE countries(
  id TEXT PRIMARY KEY, code TEXT NOT NULL UNIQUE, name TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE leagues(
  id TEXT PRIMARY KEY,
  country_id TEXT NOT NULL REFERENCES countries(id),
  name TEXT NOT NULL,
  tier INTEGER NOT NULL CHECK(tier >= 1),
  UNIQUE(country_id, name)) WITHOUT ROWID;

CREATE TABLE clubs(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  short_name TEXT NOT NULL,
  country_id TEXT NOT NULL REFERENCES countries(id),
  league_id TEXT NOT NULL REFERENCES leagues(id),
  city TEXT NOT NULL,
  stadium TEXT NOT NULL,
  capacity INTEGER NOT NULL CHECK(capacity >= 0),
  reputation INTEGER NOT NULL CHECK(reputation BETWEEN 0 AND 100),
  primary_color TEXT NOT NULL,
  secondary_color TEXT NOT NULL,
  initial_balance_cents INTEGER NOT NULL,
  balance_cents INTEGER NOT NULL,
  user_controlled INTEGER NOT NULL DEFAULT 0 CHECK(user_controlled IN (0,1))) WITHOUT ROWID;

CREATE TABLE players(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  birth_date TEXT NOT NULL,
  nationality_id TEXT NOT NULL REFERENCES countries(id),
  club_id TEXT REFERENCES clubs(id),
  primary_position TEXT NOT NULL CHECK(primary_position IN
    ('GK','CB','LB','RB','DM','CM','AM','LW','RW','ST')),
  current_ability INTEGER NOT NULL CHECK(current_ability BETWEEN 1 AND 100),
  potential INTEGER NOT NULL CHECK(potential BETWEEN 1 AND 100),
  CHECK(potential >= current_ability)) WITHOUT ROWID;
CREATE INDEX ix_players_club ON players(club_id);

CREATE TABLE contracts(
  id TEXT PRIMARY KEY,
  player_id TEXT NOT NULL REFERENCES players(id),
  club_id TEXT NOT NULL REFERENCES clubs(id),
  parent_club_id TEXT REFERENCES clubs(id),
  kind TEXT NOT NULL CHECK(kind IN ('permanent','loan')),
  status TEXT NOT NULL CHECK(status IN ('active','ended')),
  salary_cents INTEGER NOT NULL CHECK(salary_cents > 0),
  start_date TEXT NOT NULL,
  end_date TEXT NOT NULL) WITHOUT ROWID;
-- Um jogador jamais possui dois contratos ativos (garantido pelo próprio banco).
CREATE UNIQUE INDEX ux_one_active_contract ON contracts(player_id) WHERE status='active';
CREATE INDEX ix_contracts_club ON contracts(club_id);

CREATE TABLE seasons(
  id TEXT PRIMARY KEY,
  year INTEGER NOT NULL UNIQUE,
  status TEXT NOT NULL CHECK(status IN ('active','finished'))) WITHOUT ROWID;

CREATE TABLE competitions(
  id TEXT PRIMARY KEY,
  season_id TEXT NOT NULL REFERENCES seasons(id),
  league_id TEXT NOT NULL REFERENCES leagues(id),
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('league')),
  UNIQUE(season_id, league_id)) WITHOUT ROWID;

CREATE TABLE competition_entries(
  competition_id TEXT NOT NULL REFERENCES competitions(id),
  club_id TEXT NOT NULL REFERENCES clubs(id),
  PRIMARY KEY(competition_id, club_id)) WITHOUT ROWID;

CREATE TABLE matches(
  id TEXT PRIMARY KEY,
  competition_id TEXT NOT NULL REFERENCES competitions(id),
  round INTEGER NOT NULL CHECK(round >= 1),
  match_date TEXT NOT NULL,
  home_club_id TEXT NOT NULL REFERENCES clubs(id),
  away_club_id TEXT NOT NULL REFERENCES clubs(id),
  home_goals INTEGER CHECK(home_goals IS NULL OR home_goals >= 0),
  away_goals INTEGER CHECK(away_goals IS NULL OR away_goals >= 0),
  status TEXT NOT NULL CHECK(status IN ('scheduled','played')),
  CHECK(home_club_id != away_club_id),
  CHECK((status='played') = (home_goals IS NOT NULL AND away_goals IS NOT NULL)),
  UNIQUE(competition_id, home_club_id, away_club_id)) WITHOUT ROWID;
CREATE INDEX ix_matches_comp_round ON matches(competition_id, round);

CREATE TABLE transfers(
  id TEXT PRIMARY KEY,
  player_id TEXT NOT NULL REFERENCES players(id),
  from_club_id TEXT REFERENCES clubs(id),
  to_club_id TEXT REFERENCES clubs(id),
  fee_cents INTEGER NOT NULL CHECK(fee_cents >= 0),
  salary_cents INTEGER NOT NULL CHECK(salary_cents >= 0),
  transfer_date TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('permanent','free','release'))) WITHOUT ROWID;

CREATE TABLE ledger(
  id TEXT PRIMARY KEY,
  club_id TEXT NOT NULL REFERENCES clubs(id),
  entry_date TEXT NOT NULL,
  category TEXT NOT NULL,
  amount_cents INTEGER NOT NULL,
  ref_id TEXT,
  description TEXT NOT NULL) WITHOUT ROWID;
CREATE INDEX ix_ledger_club ON ledger(club_id);
CREATE INDEX ix_ledger_ref ON ledger(ref_id);

CREATE TABLE game_state(
  id INTEGER PRIMARY KEY CHECK(id = 1),
  game_date TEXT NOT NULL);
"#;

/// V2: procedência dos dados (exigência do projeto: nada de dado sem origem identificada).
const V2: &str = r#"
ALTER TABLE players ADD COLUMN data_source TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE players ADD COLUMN data_quality TEXT NOT NULL DEFAULT 'unknown'
  CHECK(data_quality IN ('official','estimated','synthetic','unknown'));
ALTER TABLE players ADD COLUMN last_updated TEXT;
ALTER TABLE clubs ADD COLUMN data_source TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE clubs ADD COLUMN data_quality TEXT NOT NULL DEFAULT 'unknown'
  CHECK(data_quality IN ('official','estimated','synthetic','unknown'));
ALTER TABLE clubs ADD COLUMN last_updated TEXT;
"#;

/// V3: referências externas (origem de cada dado importado, com o registro original),
/// pé e lado em campo do jogador, método de estimativa de habilidade e procedência dos contratos.
const V3: &str = r#"
CREATE TABLE external_refs(
  entity_type TEXT NOT NULL CHECK(entity_type IN ('country','league','club','player')),
  entity_id TEXT NOT NULL,
  source TEXT NOT NULL,
  external_id TEXT NOT NULL,
  imported_for TEXT NOT NULL,
  raw_json TEXT,
  PRIMARY KEY(entity_type, source, external_id)) WITHOUT ROWID;
CREATE INDEX ix_external_refs_entity ON external_refs(entity_type, entity_id);

-- pé dominante: NULL = desconhecido (nem toda fonte informa; o Brasfoot não informa)
ALTER TABLE players ADD COLUMN foot TEXT CHECK(foot IS NULL OR foot IN ('R','L'));
-- lado do campo em que o jogador atua (R = direito, L = esquerdo). NÃO é o pé dominante.
ALTER TABLE players ADD COLUMN field_side TEXT CHECK(field_side IS NULL OR field_side IN ('R','L'));
ALTER TABLE players ADD COLUMN ability_method TEXT;
ALTER TABLE contracts ADD COLUMN data_quality TEXT NOT NULL DEFAULT 'unknown'
  CHECK(data_quality IN ('official','estimated','synthetic','game','unknown'));
"#;

/// V4 (Fase 3): características dos jogadores, estado físico, escalação e tática por clube,
/// eventos e estatísticas das partidas simuladas pelo motor.
const V4: &str = r#"
-- características do Brasfoot (códigos 0 a 13); NULL = desconhecida
ALTER TABLE players ADD COLUMN trait1 INTEGER CHECK(trait1 IS NULL OR trait1 BETWEEN 0 AND 13);
ALTER TABLE players ADD COLUMN trait2 INTEGER CHECK(trait2 IS NULL OR trait2 BETWEEN 0 AND 13);

-- sem linha = padrão (forma 100, sem lesão nem suspensão)
CREATE TABLE player_status(
  player_id TEXT PRIMARY KEY REFERENCES players(id),
  fitness INTEGER NOT NULL DEFAULT 100 CHECK(fitness BETWEEN 0 AND 100),
  injured_matches INTEGER NOT NULL DEFAULT 0 CHECK(injured_matches >= 0),
  suspended_matches INTEGER NOT NULL DEFAULT 0 CHECK(suspended_matches >= 0),
  yellow_cards INTEGER NOT NULL DEFAULT 0 CHECK(yellow_cards >= 0)) WITHOUT ROWID;

-- tática e escalação escolhidas pelo usuário (clubes sem linha usam a escolha automática)
CREATE TABLE club_setup(
  club_id TEXT PRIMARY KEY REFERENCES clubs(id),
  formation TEXT NOT NULL,
  mentality INTEGER NOT NULL DEFAULT 0 CHECK(mentality BETWEEN -2 AND 2),
  pressing INTEGER NOT NULL DEFAULT 0 CHECK(pressing BETWEEN -2 AND 2),
  def_line INTEGER NOT NULL DEFAULT 0 CHECK(def_line BETWEEN -2 AND 2),
  tempo INTEGER NOT NULL DEFAULT 0 CHECK(tempo BETWEEN -2 AND 2),
  width INTEGER NOT NULL DEFAULT 0 CHECK(width BETWEEN -2 AND 2),
  style INTEGER NOT NULL DEFAULT 0 CHECK(style BETWEEN -2 AND 2)) WITHOUT ROWID;

-- espaços 0..10 = titulares na ordem da formação; 11..17 = banco
CREATE TABLE lineup_slots(
  club_id TEXT NOT NULL REFERENCES clubs(id),
  slot INTEGER NOT NULL CHECK(slot BETWEEN 0 AND 17),
  player_id TEXT NOT NULL REFERENCES players(id),
  PRIMARY KEY(club_id, slot),
  UNIQUE(club_id, player_id)) WITHOUT ROWID;

CREATE TABLE match_team_stats(
  match_id TEXT NOT NULL REFERENCES matches(id),
  club_id TEXT NOT NULL REFERENCES clubs(id),
  formation TEXT NOT NULL,
  possession INTEGER NOT NULL CHECK(possession BETWEEN 0 AND 100),
  shots INTEGER NOT NULL, shots_on_target INTEGER NOT NULL, corners INTEGER NOT NULL, fouls INTEGER NOT NULL,
  yellow INTEGER NOT NULL, red INTEGER NOT NULL, injuries INTEGER NOT NULL, subs INTEGER NOT NULL,
  PRIMARY KEY(match_id, club_id)) WITHOUT ROWID;

CREATE TABLE match_player_stats(
  match_id TEXT NOT NULL REFERENCES matches(id),
  player_id TEXT NOT NULL REFERENCES players(id),
  club_id TEXT NOT NULL REFERENCES clubs(id),
  started INTEGER NOT NULL CHECK(started IN (0,1)),
  minutes INTEGER NOT NULL CHECK(minutes BETWEEN 0 AND 130),
  goals INTEGER NOT NULL, assists INTEGER NOT NULL, shots INTEGER NOT NULL, shots_on_target INTEGER NOT NULL,
  yellow INTEGER NOT NULL, red INTEGER NOT NULL,
  rating_x10 INTEGER NOT NULL CHECK(rating_x10 BETWEEN 0 AND 100),
  PRIMARY KEY(match_id, player_id)) WITHOUT ROWID;
CREATE INDEX ix_mps_player ON match_player_stats(player_id);

CREATE TABLE match_events(
  id TEXT PRIMARY KEY,
  match_id TEXT NOT NULL REFERENCES matches(id),
  seq INTEGER NOT NULL,
  minute INTEGER NOT NULL CHECK(minute BETWEEN 0 AND 130),
  kind TEXT NOT NULL CHECK(kind IN ('goal','yellow','red','injury','sub')),
  club_id TEXT NOT NULL REFERENCES clubs(id),
  player_id TEXT NOT NULL REFERENCES players(id),
  other_player_id TEXT REFERENCES players(id),
  UNIQUE(match_id, seq)) WITHOUT ROWID;
"#;

/// V5 (Fase 4): bilheteria. Preço do ingresso escolhido pelo clube (0 = automático) e público/preço de cada partida.
const V5: &str = r#"
ALTER TABLE clubs ADD COLUMN ticket_price_cents INTEGER NOT NULL DEFAULT 0 CHECK(ticket_price_cents >= 0);
ALTER TABLE matches ADD COLUMN attendance INTEGER CHECK(attendance IS NULL OR attendance >= 0);
ALTER TABLE matches ADD COLUMN ticket_price_cents INTEGER CHECK(ticket_price_cents IS NULL OR ticket_price_cents > 0);
"#;

/// V6 (Fase 4): propostas de outros clubes pelos jogadores do usuário.
const V6: &str = r#"
CREATE TABLE transfer_offers(
  id TEXT PRIMARY KEY,
  player_id TEXT NOT NULL REFERENCES players(id),
  buyer_club_id TEXT NOT NULL REFERENCES clubs(id),
  seller_club_id TEXT NOT NULL REFERENCES clubs(id),
  fee_cents INTEGER NOT NULL CHECK(fee_cents >= 0),
  salary_cents INTEGER NOT NULL CHECK(salary_cents > 0),
  years INTEGER NOT NULL CHECK(years BETWEEN 1 AND 5),
  status TEXT NOT NULL CHECK(status IN ('pending','accepted','rejected','withdrawn','expired')),
  created_date TEXT NOT NULL,
  expires_date TEXT NOT NULL,
  resolved_date TEXT,
  CHECK(buyer_club_id != seller_club_id)) WITHOUT ROWID;
CREATE INDEX ix_offers_seller ON transfer_offers(seller_club_id, status);
"#;

const MIGRATIONS: &[&str] = &[V1, V2, V3, V4, V5, V6];
pub const LATEST_VERSION: i64 = MIGRATIONS.len() as i64;

pub fn current_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Aplica todas as migrations pendentes. Retorna as versões aplicadas.
pub fn migrate(conn: &mut Connection) -> Result<Vec<i64>> {
    migrate_to(conn, LATEST_VERSION)
}

/// Migra até `target` (útil em testes para fabricar bancos antigos).
pub fn migrate_to(conn: &mut Connection, target: i64) -> Result<Vec<i64>> {
    let cur = current_version(conn)?;
    if cur > LATEST_VERSION {
        return Err(FmError::SchemaTooNew { found: cur, supported: LATEST_VERSION });
    }
    let mut applied = vec![];
    for v in (cur + 1)..=target.min(LATEST_VERSION) {
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATIONS[(v - 1) as usize])?;
        tx.pragma_update(None, "user_version", v)?;
        tx.commit()?;
        log::info!("migration v{v} aplicada");
        applied.push(v);
    }
    Ok(applied)
}
