//! Carga de times e jogadores do Brasfoot no banco do jogo.
//!
//! Regras: uma transação só (ou entra tudo ou nada); nenhum dado sem origem (`external_refs` com o
//! registro bruto); tudo que não vem do arquivo é ESTIMATIVA identificada; entidades suspeitas
//! são puladas e listadas no relatório, nunca importadas em silêncio.
use crate::brasfoot::{BanPlayer, BanTeam, DivisionConfig};
use crate::estimate;
use fm_core::date::Date;
use fm_core::ids::*;
use fm_core::{season, FmError, Result};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const SOURCE: &str = "brasfoot-local";
const MIN_AGE: i32 = 15;
const MAX_AGE: i32 = 45;

/// Regra de caixa inicial definida pelo usuário: clubes com nível ACIMA da mediana da liga importada
/// recebem `high_cents`; os demais, `low_cents`. (Ele não informou onde fica o corte; a mediana é a
/// escolha padrão e a regra aparece no relatório.)
#[derive(Debug, Clone, Copy)]
pub struct BalancePolicy {
    pub high_cents: i64,
    pub low_cents: i64,
}

impl Default for BalancePolicy {
    fn default() -> Self {
        Self { high_cents: 15_000_000_00, low_cents: 10_000_000_00 }
    }
}

fn median_level(levels: &[i32]) -> f64 {
    let mut v = levels.to_vec();
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 { v[n / 2] as f64 } else { (v[n / 2 - 1] + v[n / 2]) as f64 / 2.0 }
}

#[derive(Debug, Clone)]
pub struct ImportSpec {
    pub country_code: String,
    /// Quantos clubes da 1ª divisão (padrão: `nTimes` do `.cfg` do país).
    pub top_n: Option<usize>,
    pub season_year: i32,
    pub balance: BalancePolicy,
}

#[derive(Debug, Default, Serialize)]
pub struct ClubLine {
    pub slug: String,
    pub name: String,
    pub level: i32,
    pub players: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct ImportReport {
    pub league: String,
    pub clubs: Vec<ClubLine>,
    pub players_imported: usize,
    pub players_skipped: Vec<String>,
    pub countries_created: usize,
    pub countries_without_name: Vec<String>,
    pub extrapolated_levels: Vec<i32>,
    pub balance_rule: String,
    /// Clubes cujo arquivo traz Potencial fora de 0..=10 (defeito do dado): "slug: N jogadores".
    pub invalid_potential: Vec<String>,
    pub warnings: Vec<String>,
}

/// Nomes de países comprovados contra o editor do usuário. Os demais ficam como "Brasfoot:<código>"
/// até existir fonte de nomes (não se inventa nome).
fn country_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "BRA" => "Brasil", "ARG" => "Argentina", "COL" => "Colômbia", "EQU" => "Equador", "ESP" => "Espanha",
        "ALB" => "Albânia", "GAN" => "Gana", "CHI" => "Chile", "VEN" => "Venezuela", "PAN" => "Panamá",
        "MON" => "Montenegro", "HOL" => "Holanda", "CPR" => "Chipre", "GRE" => "Grécia", "SUE" => "Suécia",
        "DIN" => "Dinamarca", "EUA" => "Estados Unidos", "ROM" => "Romênia", "ITC" => "Ilhas Turks e Caicos",
        "ALE" => "Alemanha",
        _ => return None,
    })
}

fn valid_hex_color(s: &str, fallback: &str) -> String {
    let ok = s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit());
    if ok { s.to_string() } else { fallback.to_string() }
}

fn short_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_ascii_alphabetic()).take(3).collect::<String>().to_uppercase();
    if s.is_empty() { "CLB".into() } else { s }
}

fn add_ref(tx: &rusqlite::Transaction, kind: &str, id: &str, ext: &str, date: &str, raw: &impl Serialize) -> Result<()> {
    tx.execute(
        "INSERT INTO external_refs(entity_type,entity_id,source,external_id,imported_for,raw_json)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![kind, id, SOURCE, ext, date, serde_json::to_string(raw)?],
    )?;
    Ok(())
}

fn skip_reason(p: &BanPlayer) -> Option<String> {
    if p.name.trim().is_empty() {
        return Some("nome vazio".into());
    }
    if !(MIN_AGE..=MAX_AGE).contains(&p.age) {
        return Some(format!("idade {} fora de {MIN_AGE}..={MAX_AGE}", p.age));
    }
    if estimate::position(p.position, p.left_sided).is_none() {
        return Some(format!("posição {} desconhecida", p.position));
    }
    None
}

/// Importa a 1ª divisão de um país para uma carreira ainda sem temporada.
pub fn import_top_division(
    conn: &mut Connection,
    teams: &[BanTeam],
    country_codes: &BTreeMap<i32, String>,
    league_cfg: &[DivisionConfig],
    spec: &ImportSpec,
) -> Result<ImportReport> {
    let country_num = country_codes
        .iter()
        .find(|(_, c)| **c == spec.country_code)
        .map(|(id, _)| *id)
        .ok_or_else(|| FmError::Rule(format!("país '{}' desconhecido", spec.country_code)))?;
    let div1 = league_cfg.iter().find(|d| d.division == 1);
    let n = spec
        .top_n
        .or(div1.map(|d| d.n_teams as usize))
        .ok_or_else(|| FmError::Rule("sem --top e sem configuração de liga para o país".into()))?;

    // seleção: maiores níveis do país (a divisão no Brasfoot é distribuída por nível; ver metodologia)
    let mut cands: Vec<&BanTeam> = teams
        .iter()
        .filter(|t| t.country_id == country_num && t.valid && !t.players.is_empty())
        .collect();
    cands.sort_by(|a, b| b.level.cmp(&a.level).then(a.name.cmp(&b.name)).then(a.slug.cmp(&b.slug)));
    if cands.len() < n.max(2) {
        return Err(FmError::Rule(format!("só {} times válidos para {} (precisa de {n})", cands.len(), spec.country_code)));
    }
    let mut report = ImportReport::default();
    if cands.len() > n && cands[n - 1].level == cands[n].level {
        let tied: Vec<&str> = cands.iter().filter(|t| t.level == cands[n - 1].level).map(|t| t.name.as_str()).collect();
        report.warnings.push(format!(
            "empate de nível {} na fronteira da divisão; desempate por nome. Candidatos: {}",
            cands[n - 1].level, tied.join(", ")
        ));
    }
    let chosen = &cands[..n];
    let median = median_level(&chosen.iter().map(|t| t.level).collect::<Vec<_>>());
    let reais = |c: i64| c / 100;
    report.balance_rule = format!(
        "caixa inicial: R$ {} para nível acima de {median} (mediana da liga), R$ {} para os demais",
        reais(spec.balance.high_cents), reais(spec.balance.low_cents)
    );

    let year_start = Date::new(spec.season_year, 1, 1);
    let ref_date = year_start.to_string();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let seasons: i64 = tx.query_row("SELECT COUNT(*) FROM seasons", [], |r| r.get(0))?;
    if seasons > 0 {
        return Err(FmError::Rule("importação só é permitida em carreira sem temporada iniciada".into()));
    }

    // países: o do campeonato + todas as nacionalidades dos jogadores
    let mut needed: BTreeSet<i32> = BTreeSet::from([country_num]);
    for t in chosen {
        needed.extend(t.players.iter().filter(|p| skip_reason(p).is_none()).map(|p| p.nationality_id));
    }
    let mut country_ids: HashMap<i32, CountryId> = HashMap::new();
    for num in &needed {
        let code = country_codes.get(num).cloned().unwrap_or_else(|| format!("N{num}"));
        let name = match country_name(&code) {
            Some(n) => n.to_string(),
            None => {
                report.countries_without_name.push(code.clone());
                format!("Brasfoot:{code}")
            }
        };
        let id = CountryId::new();
        tx.execute("INSERT INTO countries(id,code,name) VALUES(?1,?2,?3)", params![id, code, name])?;
        add_ref(&tx, "country", id.as_str(), &num.to_string(), &ref_date, &serde_json::json!({"brasfoot_id": num, "code": code}))?;
        country_ids.insert(*num, id);
        report.countries_created += 1;
    }

    let league_name = match div1 {
        Some(d) => format!("{} - {}", d.league_name, d.division_name),
        None => format!("{} - Divisão 1", spec.country_code),
    };
    let league = LeagueId::new();
    tx.execute(
        "INSERT INTO leagues(id,country_id,name,tier) VALUES(?1,?2,?3,1)",
        params![league, country_ids[&country_num], league_name],
    )?;
    add_ref(&tx, "league", league.as_str(), &format!("{}:1", spec.country_code), &ref_date, &div1)?;
    report.league = league_name;

    let mut extrapolated = BTreeSet::new();
    for t in chosen {
        if !estimate::CALIBRATED_LEVELS.contains(&t.level) {
            extrapolated.insert(t.level);
        }
        let club = ClubId::new();
        let none = "(não informado)";
        tx.execute(
            "INSERT INTO clubs(id,name,short_name,country_id,league_id,city,stadium,capacity,reputation,
               primary_color,secondary_color,initial_balance_cents,balance_cents,user_controlled,
               data_source,data_quality,last_updated)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12,0,?13,'estimated',?14)",
            params![
                club, t.name, short_name(&t.name), country_ids[&country_num], league, none,
                if t.stadium.trim().is_empty() { none } else { t.stadium.as_str() },
                t.capacity.max(0), estimate::club_reputation(t.level, t.reputation),
                valid_hex_color(&t.color1, "#000000"), valid_hex_color(&t.color2, "#ffffff"),
                if (t.level as f64) > median { spec.balance.high_cents } else { spec.balance.low_cents }, SOURCE, ref_date
            ],
        )?;
        let raw = serde_json::json!({
            "slug": t.slug, "level": t.level, "reputation_raw": t.reputation, "o_raw": t.o_raw, "state_id": t.state_id,
            "coach": t.coach, "capacity": t.capacity, "balance_tier": if (t.level as f64) > median { "high" } else { "low" }, "format_version": t.format_version, "valid": t.valid,
        });
        add_ref(&tx, "club", club.as_str(), &t.slug, &ref_date, &raw)?;

        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut imported = 0;
        let mut bad_potential = 0;
        for p in &t.players {
            if let Some(why) = skip_reason(p) {
                report.players_skipped.push(format!("{} / {}: {why}", t.slug, p.name));
                continue;
            }
            // chave externa estável: time + nome (+ contador se houver homônimos no mesmo elenco)
            let base = format!("{}|{}", t.slug, p.name);
            let k = seen.entry(base.clone()).or_insert(0);
            let key = if *k == 0 { base.clone() } else { format!("{base}#{k}") };
            *k += 1;

            let (ca, extra) = estimate::ability(t.level, p.tier_f, p.star_local || p.star_world, &key);
            // Potencial fora de 0..=10 é defeito do arquivo: NÃO se aproveita (nem se limita a 10), usa-se o neutro
            let pot_ok = estimate::potential_in_range(p.potential);
            if !pot_ok {
                bad_potential += 1;
            }
            let pot = estimate::potential(ca, p.age, if pot_ok { p.potential } else { estimate::NEUTRAL_POTENTIAL });
            let id = PlayerId::new();
            tx.execute(
                "INSERT INTO players(id,name,birth_date,nationality_id,club_id,primary_position,current_ability,potential,
                   data_source,data_quality,last_updated,field_side,ability_method,trait1,trait2)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'estimated',?10,?11,?12,?13,?14)",
                params![
                    id, p.name.trim(), estimate::birth_date(p.age, spec.season_year, &key).to_string(),
                    country_ids[&p.nationality_id], club, estimate::position(p.position, p.left_sided).unwrap(),
                    ca, pot, SOURCE, ref_date, if p.left_sided { "L" } else { "R" }, estimate::METHOD,
                    (0..=13).contains(&p.trait1).then_some(p.trait1), (0..=13).contains(&p.trait2).then_some(p.trait2)
                ],
            )?;
            tx.execute(
                "INSERT INTO contracts(id,player_id,club_id,parent_club_id,kind,status,salary_cents,start_date,end_date,data_quality)
                 VALUES(?1,?2,?3,NULL,'permanent','active',?4,?5,?6,'estimated')",
                params![
                    ContractId::new(), id, club, estimate::annual_salary_cents(ca, p.star_local || p.star_world, p.position == 0), ref_date,
                    estimate::contract_end(spec.season_year, &key).to_string()
                ],
            )?;
            let mut raw = serde_json::to_value(p)?;
            raw["ability_extrapolated"] = extra.into();
            raw["team_level"] = t.level.into();
            raw["potential_invalid"] = (!pot_ok).into();
            add_ref(&tx, "player", id.as_str(), &key, &ref_date, &raw)?;
            imported += 1;
        }
        if bad_potential > 0 {
            report.invalid_potential.push(format!("{}: {bad_potential} jogadores", t.slug));
        }
        report.players_imported += imported;
        report.clubs.push(ClubLine { slug: t.slug.clone(), name: t.name.clone(), level: t.level, players: imported });
    }
    report.extrapolated_levels = extrapolated.into_iter().collect();
    if !report.extrapolated_levels.is_empty() {
        report.warnings.push(format!(
            "força EXTRAPOLADA para os níveis {:?} (calibração observada só em {:?})",
            report.extrapolated_levels, estimate::CALIBRATED_LEVELS
        ));
    }

    if !report.invalid_potential.is_empty() {
        report.warnings.push(format!(
            "Potencial fora de 0..=10 no arquivo de origem (valor ignorado, usado o neutro {}): {}",
            estimate::NEUTRAL_POTENTIAL, report.invalid_potential.join("; ")
        ));
    }
    season::start_season(&tx, spec.season_year)?;
    tx.commit()?;
    Ok(report)
}
