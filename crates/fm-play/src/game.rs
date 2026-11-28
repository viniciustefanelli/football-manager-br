use fm_core::competition::standings;
use fm_core::db::game_date;
use fm_core::contracts::{self, FreeAgent, Negotiation};
use fm_core::market::{self, IncomingOffer, OfferResult, SearchHit};
use fm_core::engine::lineup::auto_lineup;
use fm_core::engine::{formation_by_name, MatchSim, Role, Tactics, FORMATIONS};
use fm_core::ids::{ClubId, CompetitionId, PlayerId};
use fm_core::matchday::*;
use fm_core::save::{Session, SaveManager};
use fm_core::seed::{self, SyntheticSpec};
use fm_core::{season, FmError, Result};
use fm_import::brasfoot::{load_league_configs, load_teams_dir};
use fm_import::import::{import_top_division, BalancePolicy, ImportSpec};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub struct Game<R: BufRead, W: Write> {
    input: R,
    out: W,
    mgr: SaveManager,
    session: Option<Session>,
    user: Option<ClubId>,
    last_free_agents: Vec<FreeAgent>,
    last_search: Vec<SearchHit>,
    last_offers: Vec<IncomingOffer>,
}

fn pad(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    format!("{t:<n$}", n = n)
}

fn rpad(s: &str, n: usize) -> String {
    format!("{s:>n$}", n = n)
}

/// Aceita o caminho como o Terminal do Mac o cola: com aspas, com `\ ` no lugar de espaços e com `~/`.
fn expand(p: &str) -> PathBuf {
    let p = p.trim().trim_matches('"').trim_matches('\'').replace("\\ ", " ");
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(h) = std::env::var("HOME") {
            return Path::new(&h).join(rest);
        }
    }
    PathBuf::from(p)
}

#[cfg(test)]
mod tests {
    use super::expand;
    #[test]
    fn caminhos_como_o_terminal_do_mac_cola() {
        assert_eq!(expand("/Applications/Brasfoot.app/Contents/Resources/teams"), std::path::PathBuf::from("/Applications/Brasfoot.app/Contents/Resources/teams"));
        assert_eq!(expand("/Users/x/Downloads/BRASFOOT\\ DADOS/teams "), std::path::PathBuf::from("/Users/x/Downloads/BRASFOOT DADOS/teams"));
        assert_eq!(expand("\"/Users/x/BRASFOOT DADOS\""), std::path::PathBuf::from("/Users/x/BRASFOOT DADOS"));
        assert_eq!(expand("'/a b/c'"), std::path::PathBuf::from("/a b/c"));
    }
}

fn norm(s: &str) -> String {
    s.chars().map(|c| match c {
        'á' | 'à' | 'â' | 'ã' => 'a', 'é' | 'ê' => 'e', 'í' => 'i', 'ó' | 'ô' | 'õ' => 'o', 'ú' => 'u', 'ç' => 'c', c => c,
    }).collect::<String>().to_lowercase()
}

fn group(r: Role) -> u8 {
    match r { Role::GK => 0, Role::CB | Role::LB | Role::RB => 1, Role::DM | Role::CM | Role::AM => 2, Role::LW | Role::RW | Role::ST => 3 }
}

fn role_str(code: &str) -> &'static str {
    role_pt(Role::parse(code).unwrap_or(Role::CM))
}

fn role_pt(r: Role) -> &'static str {
    match r { Role::GK => "GOL", Role::CB => "ZAG", Role::LB => "LE", Role::RB => "LD", Role::DM => "VOL", Role::CM => "MEI",
              Role::AM => "MEO", Role::LW => "PTE", Role::RW => "PTD", Role::ST => "ATA" }
}

const AXES: [(&str, &str, &str); 6] = [
    ("mentalidade", "-2 muito defensiva ... +2 muito ofensiva", "mentality"),
    ("pressao", "-2 recuada e poupa fôlego ... +2 pressão alta (cansa, mais faltas)", "pressing"),
    ("linha", "-2 linha recuada ... +2 linha alta (sobe o time, arrisca contra-ataques)", "def_line"),
    ("ritmo", "-2 lento ... +2 acelerado (mais lances para os dois lados, mais desgaste)", "tempo"),
    ("largura", "-2 pelo meio ... +2 pelos lados (vale onde o adversário é mais fraco)", "width"),
    ("estilo", "-2 contra-ataque ... +2 posse de bola", "style"),
];

fn set_axis(t: &mut Tactics, key: &str, v: i8) {
    match key { "mentality" => t.mentality = v, "pressing" => t.pressing = v, "def_line" => t.def_line = v, "tempo" => t.tempo = v,
                "width" => t.width = v, _ => t.style = v }
}

fn get_axis(t: &Tactics, key: &str) -> i8 {
    match key { "mentality" => t.mentality, "pressing" => t.pressing, "def_line" => t.def_line, "tempo" => t.tempo, "width" => t.width, _ => t.style }
}

impl<R: BufRead, W: Write> Game<R, W> {
    pub fn new(input: R, out: W, root: PathBuf) -> Result<Self> {
        Ok(Self { input, out, mgr: SaveManager::new(root)?, session: None, user: None, last_free_agents: vec![], last_search: vec![], last_offers: vec![] })
    }

    pub fn into_output(self) -> W {
        self.out
    }

    fn say(&mut self, s: &str) {
        let _ = writeln!(self.out, "{s}");
    }

    /// `None` = fim da entrada.
    fn ask(&mut self, msg: &str) -> Option<String> {
        let _ = write!(self.out, "{msg} ");
        let _ = self.out.flush();
        let mut line = String::new();
        match self.input.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim().to_string()),
        }
    }

    fn conn(&mut self) -> Result<&mut rusqlite::Connection> {
        self.session.as_mut().map(|s| &mut s.conn).ok_or_else(|| FmError::Rule("nenhuma carreira aberta".into()))
    }

    pub fn run(&mut self) -> Result<()> {
        self.say("\n=== FOOTBALL MANAGER BR ===");
        loop {
            self.say("\n1) Nova carreira\n2) Continuar carreira\n3) Sair");
            let Some(c) = self.ask("> ") else { break };
            let r = match c.as_str() {
                "1" => self.new_career(),
                "2" => self.continue_career(),
                "3" => break,
                _ => {
                    self.say("Opção inválida.");
                    Ok(())
                }
            };
            match r {
                Ok(()) => {}
                Err(FmError::Rule(m)) | Err(FmError::InvalidSave(m)) => self.say(&format!("Erro: {m}")),
                Err(e) => return Err(e),
            }
        }
        self.say("Até a próxima!");
        Ok(())
    }

    // ---------------------------------------------------------------- carreira

    fn new_career(&mut self) -> Result<()> {
        let Some(name) = self.ask("Nome da carreira:") else { return Ok(()) };
        let name = if name.is_empty() { "Minha carreira".to_string() } else { name };
        self.say("Fonte dos dados:\n  1) Brasfoot (arquivos locais, para uso pessoal)\n  2) Demo (20 clubes fictícios)");
        let Some(src) = self.ask("> ") else { return Ok(()) };
        let session = match src.as_str() {
            "1" => {
                let Some(teams) = self.ask("Pasta com os arquivos .ban dos times:") else { return Ok(()) };
                let Some(cfg) = self.ask("Pasta conf_ligas_nacionais:") else { return Ok(()) };
                let Some(code) = self.ask("Código do país [BRA]:") else { return Ok(()) };
                let code = if code.is_empty() { "BRA".to_string() } else { code.to_uppercase() };
                let Some(year) = self.ask("Ano da temporada [2026]:") else { return Ok(()) };
                let year: i32 = if year.is_empty() { 2026 } else { year.parse().map_err(|_| FmError::Rule("ano inválido".into()))? };
                self.say("Lendo os arquivos...");
                let ds = load_teams_dir(&expand(&teams)).map_err(|e| FmError::Rule(e.to_string()))?;
                let (codes, cfgs) = load_league_configs(&expand(&cfg)).map_err(|e| FmError::Rule(e.to_string()))?;
                if !ds.failures.is_empty() {
                    self.say(&format!("Aviso: {} arquivo(s) .ban não puderam ser lidos.", ds.failures.len()));
                }
                let cfg_country = cfgs.get(&code).cloned().unwrap_or_default();
                let spec = ImportSpec { country_code: code, top_n: None, season_year: year, balance: BalancePolicy::default() };
                let mut report = None;
                let s = self.mgr.create_career(&name, |conn| {
                    report = Some(import_top_division(conn, &ds.teams, &codes, &cfg_country, &spec)?);
                    Ok(())
                })?;
                if let Some(r) = report {
                    self.say(&format!("{}: {} clubes, {} jogadores importados.", r.league, r.clubs.len(), r.players_imported));
                    for w in r.warnings {
                        self.say(&format!("  Aviso: {w}"));
                    }
                }
                s
            }
            "2" => {
                let spec = SyntheticSpec { leagues: 1, clubs_per_league: 20, players_per_club: 25, ..Default::default() };
                self.mgr.create_career(&name, |c| seed::build_synthetic_world(c, &spec))?
            }
            _ => {
                self.say("Opção inválida.");
                return Ok(());
            }
        };
        self.session = Some(session);
        self.pick_club()?;
        self.career_menu()
    }

    fn pick_club(&mut self) -> Result<()> {
        let clubs: Vec<(ClubId, String, i64)> = {
            let c = self.conn()?;
            c.prepare("SELECT c.id,c.name,c.reputation FROM clubs c ORDER BY c.reputation DESC, c.name")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<std::result::Result<_, _>>()?
        };
        self.say("\nEscolha o seu clube:");
        for (i, (_, n, rep)) in clubs.iter().enumerate() {
            self.say(&format!("  {} {} (reputação {rep})", rpad(&(i + 1).to_string(), 2), n));
        }
        loop {
            let Some(a) = self.ask("Número do clube:") else { return Ok(()) };
            if let Some((id, name, _)) = a.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| clubs.get(i)) {
                set_user_club(self.conn()?, id)?;
                self.user = Some(id.clone());
                self.session.as_mut().unwrap().save()?;
                self.say(&format!("Você é o técnico do {name}. Boa sorte!"));
                return Ok(());
            }
            self.say("Número inválido.");
        }
    }

    fn continue_career(&mut self) -> Result<()> {
        let saves = self.mgr.list_saves()?;
        if saves.is_empty() {
            self.say("Nenhuma carreira salva.");
            return Ok(());
        }
        self.say("\nCarreiras salvas:");
        for (i, s) in saves.iter().enumerate() {
            let (name, date) = (s.name.clone().unwrap_or("(sem nome)".into()), s.manifest.as_ref().map(|m| m.game_date.clone()).unwrap_or_default());
            self.say(&format!("  {}) {}  {date}", i + 1, name));
        }
        let Some(a) = self.ask("Número:") else { return Ok(()) };
        let Some(sum) = a.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| saves.get(i)) else {
            self.say("Número inválido.");
            return Ok(());
        };
        let (session, rep) = self.mgr.load(&sum.career_id)?;
        if rep.recovered_from_backup {
            self.say("ATENÇÃO: o save principal estava danificado; foi recuperado do último backup válido.");
        }
        if let Some(v) = rep.migrated_from {
            self.say(&format!("Save atualizado da versão {v} do formato."));
        }
        self.user = user_club(&session.conn)?;
        self.session = Some(session);
        if self.user.is_none() {
            self.pick_club()?;
        }
        self.career_menu()
    }

    fn career_menu(&mut self) -> Result<()> {
        if self.user.is_none() {
            if let Some(mut s) = self.session.take() {
                s.save()?;
                s.close();
            }
            return Ok(());
        }
        loop {
            let (club, date) = {
                let user = self.user.clone();
                let c = self.conn()?;
                let name: String = c.query_row("SELECT name FROM clubs WHERE id=?1", [&user], |r| r.get(0))?;
                (name, game_date(c)?)
            };
            self.say(&format!("\n--- {club} | {date} ---"));
            self.say("1) Elenco   2) Escalação e tática   3) Jogar próxima rodada   4) Classificação\n5) Artilharia   6) Calendário   7) Finanças   8) Contratos e mercado   s) Salvar   9) Virar temporada   0) Menu principal");
            let Some(c) = self.ask("> ") else { break };
            let r = match c.as_str() {
                "1" => self.show_squad(),
                "2" => self.setup_menu(),
                "3" => self.play_round(),
                "4" => self.show_table(),
                "5" => self.show_scorers(),
                "6" => self.show_calendar(),
                "7" => self.show_finances(),
                "8" => self.market_menu(),
                "s" | "S" => self.session.as_mut().unwrap().save().map(|_| self.say("Jogo salvo.")),
                "9" => self.next_season(),
                "0" => break,
                _ => {
                    self.say("Opção inválida.");
                    Ok(())
                }
            };
            match r {
                Ok(()) => {}
                Err(FmError::Rule(m)) => self.say(&format!("Erro: {m}")),
                Err(e) => return Err(e),
            }
        }
        if let Some(mut s) = self.session.take() {
            s.save()?;
            s.close();
            self.say("Carreira salva.");
        }
        Ok(())
    }

    // ---------------------------------------------------------------- telas

    fn sorted_squad(&mut self) -> Result<Vec<SquadMember>> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let mut sq = load_squad(self.conn()?, &user)?;
        sq.sort_by(|a, b| group(a.card.natural).cmp(&group(b.card.natural))
            .then(b.card.ability.total_cmp(&a.card.ability)).then(a.card.name.cmp(&b.card.name)).then(a.card.id.cmp(&b.card.id)));
        Ok(sq)
    }

    fn show_squad(&mut self) -> Result<()> {
        let sq = self.sorted_squad()?;
        let stats: std::collections::HashMap<PlayerId, (i64, i64, i64)> = {
            let c = self.conn()?;
            c.prepare("SELECT player_id,SUM(minutes>0),SUM(goals),SUM(assists) FROM match_player_stats GROUP BY player_id")?
                .query_map([], |r| Ok((r.get::<_, PlayerId>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))))?
                .collect::<std::result::Result<_, _>>()?
        };
        self.say(&format!("\n{} {} {} {} {} {} {}  {}", rpad("Nº", 3), pad("Pos", 4), pad("Nome", 24), rpad("Idade", 5), rpad("Força", 5), rpad("Forma", 5), pad("Situação", 12), "J G A"));
        for (i, m) in sq.iter().enumerate() {
            let (j, g, a) = stats.get(&m.card.id).copied().unwrap_or((0, 0, 0));
            let st = match m.unavailable_reason() { Some("lesionado") => format!("lesão {}j", m.injured_matches), Some(_) => format!("suspenso {}j", m.suspended_matches),
                                                    None => if m.yellow_cards > 0 { format!("{} amarelo(s)", m.yellow_cards) } else { "ok".into() } };
            self.say(&format!("{} {} {} {} {} {} {}  {j} {g} {a}", rpad(&(i + 1).to_string(), 3), pad(role_pt(m.card.natural), 4), pad(&m.card.name, 24),
                              rpad(&m.card.age.to_string(), 5), rpad(&format!("{:.0}", m.card.ability), 5), rpad(&format!("{:.0}", m.card.fitness), 5), pad(&st, 12)));
        }
        Ok(())
    }

    fn user_competition(&mut self) -> Result<CompetitionId> {
        let user = self.user.clone();
        Ok(self.conn()?.query_row(
            "SELECT e.competition_id FROM competition_entries e JOIN competitions c ON c.id=e.competition_id JOIN seasons s ON s.id=c.season_id
             WHERE e.club_id=?1 AND s.status='active'", [&user], |r| r.get(0))?)
    }

    fn show_table(&mut self) -> Result<()> {
        let comp = self.user_competition()?;
        let user = self.user.clone();
        let c = self.conn()?;
        let rows = standings(c, &comp)?;
        let names: std::collections::HashMap<ClubId, String> = c.prepare("SELECT id,name FROM clubs")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
        let mut lines = vec![format!("\n{} {} {} {} {} {} {} {} {} {}", rpad("#", 2), pad("Clube", 24), rpad("P", 3), rpad("J", 3), rpad("V", 3), rpad("E", 3), rpad("D", 3), rpad("GP", 3), rpad("GC", 3), rpad("SG", 4))];
        for (i, r) in rows.iter().enumerate() {
            let me = if Some(&r.club_id) == user.as_ref() { "*" } else { " " };
            lines.push(format!("{} {}{} {} {} {} {} {} {} {} {}", rpad(&(i + 1).to_string(), 2), me, pad(names.get(&r.club_id).map(String::as_str).unwrap_or("?"), 23),
                rpad(&r.points.to_string(), 3), rpad(&r.played.to_string(), 3), rpad(&r.won.to_string(), 3), rpad(&r.drawn.to_string(), 3), rpad(&r.lost.to_string(), 3),
                rpad(&r.goals_for.to_string(), 3), rpad(&r.goals_against.to_string(), 3), rpad(&format!("{:+}", r.goal_diff()), 4)));
        }
        for l in lines {
            self.say(&l);
        }
        Ok(())
    }

    fn show_scorers(&mut self) -> Result<()> {
        let comp = self.user_competition()?;
        let rows = top_scorers(self.conn()?, &comp, 15)?;
        if rows.is_empty() {
            self.say("Ninguém marcou ainda.");
        }
        for (i, r) in rows.iter().enumerate() {
            self.say(&format!("{} {} {} {} gols, {} assist.", rpad(&(i + 1).to_string(), 2), pad(&r.name, 24), pad(&r.club, 22), r.goals, r.assists));
        }
        Ok(())
    }

    fn show_calendar(&mut self) -> Result<()> {
        let user = self.user.clone();
        let rows: Vec<(String, i64, String, String, Option<i64>, Option<i64>, String)> = {
            let c = self.conn()?;
            c.prepare("SELECT m.match_date,m.round,h.name,a.name,m.home_goals,m.away_goals,m.status FROM matches m
                       JOIN clubs h ON h.id=m.home_club_id JOIN clubs a ON a.id=m.away_club_id
                       JOIN competitions c ON c.id=m.competition_id JOIN seasons s ON s.id=c.season_id AND s.status='active'
                       WHERE m.home_club_id=?1 OR m.away_club_id=?1 ORDER BY m.match_date, m.id")?
                .query_map([&user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        let played: Vec<_> = rows.iter().filter(|r| r.6 == "played").collect();
        let todo: Vec<_> = rows.iter().filter(|r| r.6 != "played").collect();
        self.say("\nÚltimos resultados:");
        for r in played.iter().rev().take(5).rev() {
            self.say(&format!("  R{:<2} {}  {} {} x {} {}", r.1, r.0, pad(&r.2, 22), r.4.unwrap_or(0), r.5.unwrap_or(0), r.3));
        }
        self.say("Próximos jogos:");
        for r in todo.iter().take(5) {
            self.say(&format!("  R{:<2} {}  {} x {}", r.1, r.0, pad(&r.2, 22), r.3));
        }
        if todo.is_empty() {
            self.say("  Temporada encerrada. Use 9 para virar a temporada.");
        }
        Ok(())
    }

    fn show_finances(&mut self) -> Result<()> {
        loop {
            let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
            let (bal, year, prof, summary, att) = {
                let c = self.conn()?;
                let bal: i64 = c.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&user], |r| r.get(0))?;
                let year = game_date(c)?.y;
                let att: Option<f64> = c.query_row("SELECT AVG(attendance) FROM matches WHERE status='played' AND home_club_id=?1 AND attendance IS NOT NULL", [&user], |r| r.get(0))?;
                (bal, year, fm_core::finance::profile(c, &user)?, fm_core::finance::season_summary(c, &user, year)?, att)
            };
            let mi = |c: i64| format!("{:>8.2}", c as f64 / 1e8);
            let g = |k: &str| summary.get(k).copied().unwrap_or(0);
            self.say(&format!("\nCaixa: R$ {} mi", mi(bal).trim()));
            self.say(&format!("Temporada {year} (R$ mi):  Receitas  bilheteria {}  TV {}  patrocínio {}  premiação {}", mi(g("ticket")), mi(g("tv")), mi(g("sponsor")), mi(g("prize"))));
            self.say(&format!("                       Despesas  salários {}  estrutura {}  compras/vendas {}", mi(g("salary")), mi(g("ops")), mi(g("transfer_in") + g("transfer_out"))));
            let res: i64 = summary.values().sum();
            self.say(&format!("                       Resultado do ano: {} mi", mi(res).trim()));
            self.say(&format!("Folha salarial: R$ {:.2} mi por mês | estrutura: R$ {:.2} mi por ano", prof.payroll_annual as f64 / 12.0 / 1e8, prof.ops_annual as f64 / 1e8));
            self.say(&format!("Ingresso: R$ {:.2} ({}; referência R$ {:.2}) | público médio {} de {} lugares",
                prof.ticket_price as f64 / 100.0, if prof.auto_price { "automático" } else { "definido por você" }, prof.ref_ticket_price as f64 / 100.0,
                att.map(|a| format!("{a:.0}")).unwrap_or("-".into()), prof.capacity));
            self.say("Comandos: preco <valor em reais> | preco auto | ok   (preço menor lota o estádio; maior reduz o público)");
            let Some(line) = self.ask("finanças> ") else { return Ok(()) };
            let w: Vec<String> = line.split_whitespace().map(norm).collect();
            match w.first().map(String::as_str) {
                None => continue,
                Some("ok") | Some("sair") | Some("0") => return Ok(()),
                Some("preco") => {
                    let r: Result<()> = (|| {
                        let arg = w.get(1).ok_or_else(|| FmError::Rule("uso: preco <valor em reais> ou preco auto".into()))?;
                        let cents = if arg == "auto" { 0 } else {
                            let v: f64 = arg.replace(',', ".").parse().map_err(|_| FmError::Rule("valor inválido".into()))?;
                            (v * 100.0).round() as i64
                        };
                        fm_core::finance::set_ticket_price(self.conn()?, &user, cents)
                    })();
                    match r {
                        Ok(()) => {}
                        Err(FmError::Rule(m)) => self.say(&format!("Erro: {m}")),
                        Err(e) => return Err(e),
                    }
                }
                _ => self.say("Comando desconhecido."),
            }
        }
    }

    fn next_season(&mut self) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let pending: i64 = self.conn()?.query_row("SELECT COUNT(*) FROM matches WHERE status!='played' AND competition_id IN (SELECT c.id FROM competitions c JOIN seasons s ON s.id=c.season_id AND s.status='active')", [], |r| r.get(0))?;
        if pending == 0 {
            let exp = contracts::expiring(self.conn()?, &user)?;
            if !exp.is_empty() {
                self.say(&format!("Atenção: {} contrato(s) seu(s) vencem agora e os jogadores SAEM do clube se você não renovar:", exp.len()));
                for c in exp.iter().take(12) {
                    self.say(&format!("   {} {} (força {}, {} anos)", pad(role_str(&c.position), 4), pad(&c.name, 24), c.ability, c.age));
                }
                self.say("Use 8 (Contratos e mercado) > renovar, antes de virar a temporada.");
                let ok = self.ask("Virar a temporada mesmo assim? [s/N]").map(|a| norm(&a)).unwrap_or_default();
                if ok != "s" && ok != "sim" {
                    self.say("Cancelado.");
                    return Ok(());
                }
            }
        }
        let r = season::advance_season(self.conn()?)?;
        self.session.as_mut().unwrap().autosave()?;
        self.say(&format!("Temporada {} encerrada. Começa a temporada {}.", r.finished_year, r.new_year));
        self.say(&format!("Contratos: a IA renovou {} e liberou {}.", r.expiry.ai_renewed, r.expiry.ai_released));
        if !r.expiry.user_released.is_empty() {
            self.say(&format!("Saíram do seu clube (contrato vencido): {}.", r.expiry.user_released.join(", ")));
        }
        Ok(())
    }

    // ---------------------------------------------------------------- contratos e mercado

    fn market_menu(&mut self) -> Result<()> {
        self.say("\nContratos e mercado. Comandos: contratos | vencendo | renovar <nº> <salário mensal em mil> <anos> | rescindir <nº>\n  livres [GK|CB|LB|RB|DM|CM|AM|LW|RW|ST] | contratar <nº da lista> <salário mensal em mil> <anos>
  buscar [POS] [força mínima] [idade máxima] | comprar <nº da busca> <taxa em mi> <salário mensal em mil> <anos>
  propostas | aceitar <nº> | recusar <nº> | ok
(janela de transferências: janeiro a março e julho a agosto)");
        self.say("(os números dos jogadores são os da tela Elenco; o salário é MENSAL, em milhares de reais)");
        loop {
            let Some(line) = self.ask("mercado> ") else { return Ok(()) };
            let w: Vec<String> = line.split_whitespace().map(norm).collect();
            let Some(cmd) = w.first().cloned() else { continue };
            if matches!(cmd.as_str(), "ok" | "sair" | "0") {
                return Ok(());
            }
            let r: Result<()> = (|| match cmd.as_str() {
                "contratos" => self.show_contracts(false),
                "vencendo" => self.show_contracts(true),
                "renovar" => self.cmd_renew(&w),
                "rescindir" => self.cmd_release(&w),
                "livres" => self.cmd_free_agents(&w),
                "contratar" => self.cmd_sign(&w),
                "buscar" => self.cmd_search(&w),
                "comprar" => self.cmd_buy(&w),
                "propostas" => self.cmd_offers(),
                "aceitar" => self.cmd_answer(&w, true),
                "recusar" => self.cmd_answer(&w, false),
                _ => Err(FmError::Rule("comando desconhecido".into())),
            })();
            match r {
                Ok(()) => {}
                Err(FmError::Rule(m)) => self.say(&format!("Erro: {m}")),
                Err(e) => return Err(e),
            }
        }
    }

    fn show_contracts(&mut self, only_expiring: bool) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let sq = self.sorted_squad()?;
        let info: std::collections::HashMap<PlayerId, contracts::ContractInfo> =
            contracts::squad_contracts(self.conn()?, &user)?.into_iter().map(|c| (c.player_id.clone(), c)).collect();
        let limit = { let t = game_date(self.conn()?)?; fm_core::date::Date::new(t.y, 12, 31) };
        self.say(&format!("\n{} {} {} {} {} {} {} {}", rpad("Nº", 3), pad("Pos", 4), pad("Nome", 24), rpad("Idade", 5), rpad("Força", 5), rpad("Sal./mês", 9), pad("Fim", 11), "Valor"));
        for (i, m) in sq.iter().enumerate() {
            let Some(c) = info.get(&m.card.id) else { continue };
            if only_expiring && c.end_date > limit {
                continue;
            }
            self.say(&format!("{} {} {} {} {} {} {} R$ {:.1} mi", rpad(&(i + 1).to_string(), 3), pad(role_pt(m.card.natural), 4), pad(&m.card.name, 24), rpad(&c.age.to_string(), 5),
                rpad(&c.ability.to_string(), 5), rpad(&format!("{:.0} mil", c.salary_cents as f64 / 12.0 / 100_000.0), 9), pad(&c.end_date.to_string(), 11), c.value_cents as f64 / 1e8));
        }
        Ok(())
    }

    fn squad_player(&mut self, n: Option<&String>) -> Result<(PlayerId, String)> {
        let n: usize = n.and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("informe o nº do jogador (tela Elenco)".into()))?;
        let sq = self.sorted_squad()?;
        let m = sq.get(n.wrapping_sub(1)).ok_or_else(|| FmError::Rule("jogador inexistente".into()))?;
        Ok((m.card.id.clone(), m.card.name.clone()))
    }

    fn parse_money_years(w: &[String], i: usize) -> Result<(i64, i32)> {
        let k: f64 = w.get(i).and_then(|v| v.replace(',', ".").parse().ok()).ok_or_else(|| FmError::Rule("informe o salário mensal em mil reais".into()))?;
        let years: i32 = w.get(i + 1).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("informe os anos de contrato (1 a 5)".into()))?;
        Ok(((k * 1000.0 * 12.0 * 100.0).round() as i64, years))
    }

    fn report(&mut self, who: &str, r: Negotiation) {
        match r {
            Negotiation::Accepted => self.say(&format!("{who} aceitou. Contrato assinado.")),
            Negotiation::Counter { salary_cents } => self.say(&format!("{who} quase aceita: pede R$ {:.0} mil por mês. Faça a proposta de novo.", salary_cents as f64 / 12.0 / 100_000.0)),
            Negotiation::Refused(m) => self.say(&format!("{who} recusou: {m}.")),
        }
    }

    fn cmd_renew(&mut self, w: &[String]) -> Result<()> {
        let (id, name) = self.squad_player(w.get(1))?;
        let (salary, years) = Self::parse_money_years(w, 2)?;
        let today = game_date(self.conn()?)?;
        let demand = contracts::renewal_demand(self.conn()?, &id)?;
        self.say(&format!("{name} ganha hoje o equivalente a R$ {:.0} mil por mês e pede cerca de R$ {:.0} mil.", 0.0_f64.max(demand as f64 / 0.97 / 12.0 / 100_000.0), demand as f64 / 12.0 / 100_000.0));
        let r = contracts::negotiate_renewal(self.conn()?, &id, salary, years, today)?;
        self.report(&name, r);
        Ok(())
    }

    fn cmd_release(&mut self, w: &[String]) -> Result<()> {
        let (id, name) = self.squad_player(w.get(1))?;
        let today = game_date(self.conn()?)?;
        let (sal, end): (i64, String) = self.conn()?.query_row("SELECT salary_cents,end_date FROM contracts WHERE player_id=?1 AND status='active'", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let fee = fm_core::transfer::severance_cents(sal, fm_core::date::Date::parse(&end)?, today);
        let ok = self.ask(&format!("Rescindir o contrato de {name}? Multa de R$ {:.2} mi. [s/N]", fee as f64 / 1e8)).map(|a| norm(&a)).unwrap_or_default();
        if ok == "s" || ok == "sim" {
            fm_core::transfer::release_player(self.conn()?, &id, today)?;
            self.say(&format!("{name} foi liberado e virou agente livre."));
        } else {
            self.say("Cancelado.");
        }
        Ok(())
    }

    fn cmd_free_agents(&mut self, w: &[String]) -> Result<()> {
        let pos = w.get(1).map(|p| p.to_uppercase());
        let list = contracts::free_agents(self.conn()?, pos.as_deref(), 25)?;
        self.say(&format!("\n{} {} {} {} {} {}", rpad("Nº", 3), pad("Pos", 4), pad("Nome", 24), rpad("Idade", 5), rpad("Força", 5), "Pede por mês"));
        for (i, f) in list.iter().enumerate() {
            self.say(&format!("{} {} {} {} {} R$ {:.0} mil", rpad(&(i + 1).to_string(), 3), pad(role_str(&f.position), 4), pad(&f.name, 24), rpad(&f.age.to_string(), 5), rpad(&f.ability.to_string(), 5), f.demand_cents as f64 / 12.0 / 100_000.0));
        }
        if list.is_empty() {
            self.say("Nenhum agente livre no momento.");
        }
        self.last_free_agents = list;
        Ok(())
    }

    fn cmd_sign(&mut self, w: &[String]) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let n: usize = w.get(1).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("uso: contratar <nº da lista de livres> <salário mensal em mil> <anos>".into()))?;
        let f = self.last_free_agents.get(n.wrapping_sub(1)).cloned().ok_or_else(|| FmError::Rule("liste os agentes livres antes (comando livres) e use o número da lista".into()))?;
        let (salary, years) = Self::parse_money_years(w, 2)?;
        let today = game_date(self.conn()?)?;
        let r = contracts::sign_free_agent(self.conn()?, &user, &f.player_id, salary, years, today)?;
        self.report(&f.name, r);
        Ok(())
    }

    fn cmd_search(&mut self, w: &[String]) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let mut pos: Option<String> = None;
        let mut nums: Vec<i64> = vec![];
        for a in &w[1..] {
            match a.parse::<i64>() {
                Ok(n) => nums.push(n),
                Err(_) => pos = Some(a.to_uppercase()),
            }
        }
        let list = market::search_players(self.conn()?, &user, pos.as_deref(), nums.first().copied().unwrap_or(0), nums.get(1).copied().unwrap_or(99) as i32, 25)?;
        self.say(&format!("\n{} {} {} {} {} {} {}", rpad("Nº", 3), pad("Pos", 4), pad("Nome", 24), pad("Clube", 20), rpad("Idade", 5), rpad("Força", 5), "Pede (mi)"));
        for (i, h) in list.iter().enumerate() {
            self.say(&format!("{} {} {} {} {} {} R$ {:.1}", rpad(&(i + 1).to_string(), 3), pad(role_str(&h.position), 4), pad(&h.name, 24), pad(&h.club, 20), rpad(&h.age.to_string(), 5), rpad(&h.ability.to_string(), 5), h.ask_cents as f64 / 1e8));
        }
        if list.is_empty() {
            self.say("Nenhum jogador encontrado.");
        }
        self.last_search = list;
        Ok(())
    }

    fn cmd_buy(&mut self, w: &[String]) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let n: usize = w.get(1).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("uso: comprar <nº da busca> <taxa em mi> <salário mensal em mil> <anos>".into()))?;
        let h = self.last_search.get(n.wrapping_sub(1)).cloned().ok_or_else(|| FmError::Rule("faça uma busca antes (comando buscar) e use o número da lista".into()))?;
        let fee_mi: f64 = w.get(2).and_then(|v| v.replace(',', ".").parse().ok()).ok_or_else(|| FmError::Rule("informe a taxa em milhões de reais".into()))?;
        let (salary, years) = Self::parse_money_years(w, 3)?;
        let today = game_date(self.conn()?)?;
        let r = market::make_offer(self.conn()?, &user, &h.player_id, (fee_mi * 1e8).round() as i64, salary, years, today)?;
        match r {
            OfferResult::Accepted => {
                self.say(&format!("Negócio fechado: {} é do seu clube.", h.name));
                self.session.as_mut().unwrap().autosave()?;
            }
            OfferResult::CounterFee(c) => self.say(&format!("{} pede R$ {:.1} mi por {}. Faça a proposta de novo.", h.club, c as f64 / 1e8, h.name)),
            OfferResult::CounterSalary(c) => self.say(&format!("{} quase aceita: pede R$ {:.0} mil por mês. Faça a proposta de novo.", h.name, c as f64 / 12.0 / 100_000.0)),
            OfferResult::Refused(m) => self.say(&format!("Recusada: {m}.")),
        }
        Ok(())
    }

    fn cmd_offers(&mut self) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let list = market::pending_offers(self.conn()?, &user)?;
        if list.is_empty() {
            self.say("Nenhuma proposta pendente.");
        }
        for (i, o) in list.iter().enumerate() {
            self.say(&format!("{}. {} quer {} por R$ {:.1} mi (salário R$ {:.0} mil/mês, {} anos). Vale até {}.",
                i + 1, o.buyer_name, o.player_name, o.fee_cents as f64 / 1e8, o.salary_cents as f64 / 12.0 / 100_000.0, o.years, o.expires));
        }
        self.last_offers = list;
        Ok(())
    }

    fn cmd_answer(&mut self, w: &[String], accept: bool) -> Result<()> {
        let n: usize = w.get(1).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("informe o nº da proposta (comando propostas)".into()))?;
        let o = self.last_offers.get(n.wrapping_sub(1)).cloned().ok_or_else(|| FmError::Rule("liste as propostas antes (comando propostas)".into()))?;
        let today = game_date(self.conn()?)?;
        market::respond_to_offer(self.conn()?, &o.id, accept, today)?;
        self.say(&if accept { format!("{} vendido ao {}.", o.player_name, o.buyer_name) } else { format!("Proposta do {} por {} recusada.", o.buyer_name, o.player_name) });
        self.last_offers.clear();
        if accept {
            self.session.as_mut().unwrap().autosave()?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- escalação e tática

    fn current_setup(&mut self) -> Result<SavedSetup> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let c = self.conn()?;
        if let Some(s) = get_setup(c, &user)? {
            return Ok(s);
        }
        let b = build_setup(c, &user)?.setup;
        Ok(SavedSetup { formation: b.formation.name.to_string(), tactics: b.tactics, xi: b.lineup.iter().map(|p| p.id.clone()).collect(), bench: b.bench.iter().map(|p| p.id.clone()).collect() })
    }

    fn print_setup(&mut self) -> Result<()> {
        let s = self.current_setup()?;
        let sq = self.sorted_squad()?;
        let f = formation_by_name(&s.formation).ok_or_else(|| FmError::Rule("formação inválida".into()))?;
        let find = |id: &PlayerId| sq.iter().enumerate().find(|(_, m)| &m.card.id == id);
        self.say(&format!("\nFormação {}   |   mentalidade {:+}  pressão {:+}  linha {:+}  ritmo {:+}  largura {:+}  estilo {:+}",
            s.formation, s.tactics.mentality, s.tactics.pressing, s.tactics.def_line, s.tactics.tempo, s.tactics.width, s.tactics.style));
        for (i, id) in s.xi.iter().enumerate() {
            let line = match find(id) { Some((n, m)) => format!("{} {} #{:<2} {}  força {:.0}{}", rpad(&(i + 1).to_string(), 2), pad(role_pt(f.slots[i]), 4), n + 1, pad(&m.card.name, 22), m.card.ability,
                              m.unavailable_reason().map(|r| format!("  [{r}]")).unwrap_or_default()), None => "?".into() };
            self.say(&line);
        }
        self.say("Banco:");
        for (i, id) in s.bench.iter().enumerate() {
            if let Some((n, m)) = find(id) {
                self.say(&format!("{} {} #{:<2} {}  força {:.0}", rpad(&(i + 12).to_string(), 2), pad(role_pt(m.card.natural), 4), n + 1, pad(&m.card.name, 22), m.card.ability));
            }
        }
        Ok(())
    }

    fn setup_menu(&mut self) -> Result<()> {
        self.print_setup()?;
        self.say("\nComandos: formacao <ex.: 4-3-3> | tatica <eixo> <-2..2> | trocar <vaga 1-18> <nº do elenco> | auto | elenco | ajuda | ok");
        loop {
            let Some(line) = self.ask("escalação> ") else { return Ok(()) };
            let w: Vec<String> = line.split_whitespace().map(norm).collect();
            let Some(cmd) = w.first().cloned() else { continue };
            let r: Result<()> = (|| match cmd.as_str() {
                "ok" | "sair" | "0" => Ok(()),
                "ajuda" => {
                    self.say(&format!("Formações: {}", FORMATIONS.iter().map(|f| f.name).collect::<Vec<_>>().join(", ")));
                    for (n, d, _) in AXES {
                        self.say(&format!("  {n:<12} {d}"));
                    }
                    Ok(())
                }
                "elenco" => self.show_squad(),
                "auto" => {
                    let mut s = self.current_setup()?;
                    self.refill(&mut s)?;
                    self.save_current(&s)?;
                    self.print_setup()
                }
                "formacao" => {
                    let name = line.split_whitespace().nth(1).unwrap_or("");
                    formation_by_name(name).ok_or_else(|| FmError::Rule(format!("formação desconhecida: {name}")))?;
                    let mut s = self.current_setup()?;
                    s.formation = name.to_string();
                    self.refill(&mut s)?;
                    self.save_current(&s)?;
                    self.print_setup()
                }
                "tatica" => {
                    let axis = w.get(1).cloned().unwrap_or_default();
                    let (_, _, key) = AXES.iter().find(|a| a.0 == axis).ok_or_else(|| FmError::Rule("eixo desconhecido (use: mentalidade, pressao, linha, ritmo, largura, estilo)".into()))?;
                    let v: i8 = w.get(2).and_then(|v| v.trim_start_matches('+').parse().ok()).ok_or_else(|| FmError::Rule("valor de -2 a +2".into()))?;
                    let mut s = self.current_setup()?;
                    set_axis(&mut s.tactics, key, v);
                    if !s.tactics.is_valid() {
                        return Err(FmError::Rule("o valor precisa estar entre -2 e +2".into()));
                    }
                    self.save_current(&s)?;
                    let _ = get_axis(&s.tactics, key);
                    self.print_setup()
                }
                "trocar" => {
                    let slot: usize = w.get(1).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("uso: trocar <vaga 1-18> <nº do elenco>".into()))?;
                    let n: usize = w.get(2).and_then(|v| v.parse().ok()).ok_or_else(|| FmError::Rule("uso: trocar <vaga 1-18> <nº do elenco>".into()))?;
                    let sq = self.sorted_squad()?;
                    let id = sq.get(n.wrapping_sub(1)).ok_or_else(|| FmError::Rule("jogador inexistente".into()))?.card.id.clone();
                    let mut s = self.current_setup()?;
                    let mut all: Vec<PlayerId> = s.xi.iter().chain(&s.bench).cloned().collect();
                    if slot == 0 || slot > 18 || slot - 1 > all.len() {
                        return Err(FmError::Rule("vaga inválida (1 a 11 titulares, 12 em diante banco)".into()));
                    }
                    let target = slot - 1;
                    if target == all.len() {
                        all.push(id.clone());
                    }
                    if let Some(q) = all.iter().position(|p| *p == id) {
                        all.swap(q, target);
                    } else {
                        all[target] = id;
                    }
                    s.xi = all[..11].to_vec();
                    s.bench = all[11..].to_vec();
                    self.save_current(&s)?;
                    self.print_setup()
                }
                _ => Err(FmError::Rule("comando desconhecido (digite ajuda)".into())),
            })();
            if matches!(cmd.as_str(), "ok" | "sair" | "0") {
                return Ok(());
            }
            match r {
                Ok(()) => {}
                Err(FmError::Rule(m)) => self.say(&format!("Erro: {m}")),
                Err(e) => return Err(e),
            }
        }
    }

    /// Reescala automaticamente (melhor onze e banco) para a formação do `setup`.
    fn refill(&mut self, s: &mut SavedSetup) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        let f = formation_by_name(&s.formation).ok_or_else(|| FmError::Rule("formação inválida".into()))?;
        let avail: Vec<_> = load_squad(self.conn()?, &user)?.into_iter().filter(|m| m.available()).map(|m| m.card).collect();
        let (xi, bench) = auto_lineup(&avail, &f.slots)?;
        s.xi = xi.iter().map(|p| p.id.clone()).collect();
        s.bench = bench.iter().map(|p| p.id.clone()).collect();
        Ok(())
    }

    fn save_current(&mut self, s: &SavedSetup) -> Result<()> {
        let user = self.user.clone().ok_or_else(|| FmError::Rule("sem clube".into()))?;
        save_setup(self.conn()?, &user, s)
    }

    // ---------------------------------------------------------------- rodada

    fn play_round(&mut self) -> Result<()> {
        let live = matches!(self.ask("Acompanhar a sua partida com intervalo (trocas e tática)? [s/N]").as_deref().map(norm).as_deref(), Some("s") | Some("sim"));
        let user = self.user.clone();
        // o closure do intervalo usa a entrada e a saída; a sessão fica separada
        let session = self.session.as_mut().ok_or_else(|| FmError::Rule("nenhuma carreira aberta".into()))?;
        let (input, out) = (&mut self.input, &mut self.out);
        let mut hook = |sim: &mut MatchSim, side: usize| halftime(input, out, sim, side);
        let rep = if live {
            play_next_round(&mut session.conn, user.as_ref(), Some(&mut hook))?
        } else {
            play_next_round(&mut session.conn, user.as_ref(), None)?
        };
        let user_id = self.user.clone();
        self.say(&format!("\n== Rodada de {} ==", rep.date));
        for w in &rep.warnings {
            self.say(&format!("  Aviso: {w}"));
        }
        for m in &rep.matches {
            let mark = if m.involves_user { ">>" } else { "  " };
            self.say(&format!("{mark} {} {} x {} {}", pad(&m.home, 22), m.goals[0], m.goals[1], m.away));
            if m.involves_user {
                self.match_detail(&m.match_id)?;
            }
        }
        let _ = user_id;
        if rep.market.offers_created > 0 {
            self.say("\nO mercado se mexeu: há proposta(s) por jogadores seus. Veja em 8 (Contratos e mercado) > propostas.");
        }
        self.session.as_mut().unwrap().autosave()?;
        self.say("(jogo salvo automaticamente)");
        Ok(())
    }

    fn match_detail(&mut self, id: &fm_core::ids::MatchId) -> Result<()> {
        let (events, stats): (Vec<(i64, String, String, String, Option<String>)>, Vec<(String, i64, i64, i64, i64, i64, i64, i64, String)>) = {
            let c = self.conn()?;
            let ev = c.prepare("SELECT e.minute,e.kind,cl.name,p.name,o.name FROM match_events e JOIN clubs cl ON cl.id=e.club_id JOIN players p ON p.id=e.player_id
                                LEFT JOIN players o ON o.id=e.other_player_id WHERE e.match_id=?1 ORDER BY e.seq")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<std::result::Result<_, _>>()?;
            let st = c.prepare("SELECT cl.name,s.possession,s.shots,s.shots_on_target,s.corners,s.fouls,s.yellow,s.red,s.formation FROM match_team_stats s
                                JOIN clubs cl ON cl.id=s.club_id JOIN matches m ON m.id=s.match_id WHERE s.match_id=?1 ORDER BY (s.club_id=m.home_club_id) DESC")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))?.collect::<std::result::Result<_, _>>()?;
            (ev, st)
        };
        for (min, kind, club, who, other) in events {
            let txt = match kind.as_str() {
                "goal" => match other { Some(a) => format!("GOL de {who} (assistência de {a})"), None => format!("GOL de {who}") },
                "yellow" => format!("cartão amarelo para {who}"), "red" => format!("EXPULSÃO de {who}"), "injury" => format!("{who} se lesionou"),
                _ => format!("substituição: sai {who}, entra {}", other.unwrap_or_default()),
            };
            self.say(&format!("       {min}' {txt} ({club})"));
        }
        self.say("       (posse | chutes | no alvo | escanteios | faltas | amarelos | vermelhos | formação)");
        for s in stats {
            self.say(&format!("       {} {}% | {} | {} | {} | {} | {} | {} | {}", pad(&s.0, 20), s.1, s.2, s.3, s.4, s.5, s.6, s.7, s.8));
        }
        Ok(())
    }
}

/// Pausa de intervalo da partida do usuário: mostra o jogo e aceita trocas e mudanças de tática.
fn halftime<R: BufRead, W: Write>(input: &mut R, out: &mut W, sim: &mut MatchSim, side: usize) {
    let sc = sim.score();
    let _ = writeln!(out, "\n--- INTERVALO: {} x {} ---", sc[0], sc[1]);
    let show = |out: &mut W, sim: &MatchSim| {
        let _ = writeln!(out, "Em campo (nº, posição, jogador, fôlego):");
        for (i, (_, n, r, st)) in sim.on_pitch(side).iter().enumerate() {
            let _ = writeln!(out, "  {:>2} {} {} {st:.0}%", i + 1, pad(role_pt(*r), 4), pad(n, 22));
        }
        let _ = writeln!(out, "Banco:");
        for (i, (_, n, r)) in sim.bench(side).iter().enumerate() {
            let _ = writeln!(out, "  {:>2} {} {}", i + 1, pad(role_pt(*r), 4), pad(n, 22));
        }
        let t = sim.tactics(side);
        let _ = writeln!(out, "Tática: mentalidade {:+} pressão {:+} linha {:+} ritmo {:+} largura {:+} estilo {:+} | trocas restantes: {}",
            t.mentality, t.pressing, t.def_line, t.tempo, t.width, t.style, sim.subs_left(side));
    };
    show(out, sim);
    let _ = writeln!(out, "Comandos: troca <nº em campo> <nº do banco> | tatica <eixo> <valor> | ok");
    loop {
        let _ = write!(out, "intervalo> ");
        let _ = out.flush();
        let mut line = String::new();
        if input.read_line(&mut line).map(|n| n == 0).unwrap_or(true) {
            return;
        }
        let w: Vec<String> = line.split_whitespace().map(norm).collect();
        match w.first().map(String::as_str) {
            None => continue,
            Some("ok") => return,
            Some("troca") | Some("sub") => {
                let (a, b): (Option<usize>, Option<usize>) = (w.get(1).and_then(|v| v.parse().ok()), w.get(2).and_then(|v| v.parse().ok()));
                let ids = (a.and_then(|a| sim.on_pitch(side).get(a.wrapping_sub(1)).map(|p| p.0.clone())), b.and_then(|b| sim.bench(side).get(b.wrapping_sub(1)).map(|p| p.0.clone())));
                match ids {
                    (Some(o), Some(i)) => match sim.substitute(side, &o, &i) {
                        Ok(()) => show(out, sim),
                        Err(e) => { let _ = writeln!(out, "Erro: {e}"); }
                    },
                    _ => { let _ = writeln!(out, "Erro: números inválidos."); }
                }
            }
            Some("tatica") => {
                let axis = w.get(1).cloned().unwrap_or_default();
                let v: Option<i8> = w.get(2).and_then(|v| v.trim_start_matches('+').parse().ok());
                match (AXES.iter().find(|a| a.0 == axis), v) {
                    (Some((_, _, key)), Some(v)) => {
                        let mut t = sim.tactics(side);
                        set_axis(&mut t, key, v);
                        match sim.set_tactics(side, t) {
                            Ok(()) => show(out, sim),
                            Err(e) => { let _ = writeln!(out, "Erro: {e}"); }
                        }
                    }
                    _ => { let _ = writeln!(out, "Erro: use tatica <mentalidade|pressao|linha|ritmo|largura|estilo> <-2..2>"); }
                }
            }
            _ => { let _ = writeln!(out, "Comando desconhecido."); }
        }
    }
}

