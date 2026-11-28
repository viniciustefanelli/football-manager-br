//! Auditoria de integridade. Uma carreira só é salva ou carregada se passar aqui.
use crate::db::migrations::LATEST_VERSION;
use crate::error::{FmError, Result};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct AuditIssue {
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Default, Serialize)]
pub struct AuditReport {
    pub issues: Vec<AuditIssue>,
    pub counts: BTreeMap<String, i64>,
}

impl AuditReport {
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty()
    }
    pub fn into_result(self) -> Result<AuditReport> {
        if self.is_ok() {
            Ok(self)
        } else {
            let msg = self
                .issues
                .iter()
                .take(5)
                .map(|i| format!("[{}] {}", i.code, i.detail))
                .collect::<Vec<_>>()
                .join("; ");
            Err(FmError::Integrity(format!("{} problema(s): {msg}", self.issues.len())))
        }
    }
}

const MAX_PER_CODE: usize = 20;

/// Cada verificação devolve uma linha de texto por violação encontrada.
const CHECKS: &[(&str, &str)] = &[
    ("jogador_com_clube_sem_contrato",
     "SELECT 'jogador '||p.id||' registrado no clube '||p.club_id FROM players p
      WHERE p.club_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM contracts c
        WHERE c.player_id=p.id AND c.status='active' AND c.club_id=p.club_id)"),
    ("jogador_sem_clube_com_contrato",
     "SELECT 'jogador '||p.id FROM players p WHERE p.club_id IS NULL
      AND EXISTS(SELECT 1 FROM contracts c WHERE c.player_id=p.id AND c.status='active')"),
    ("contratos_ativos_multiplos",
     "SELECT 'jogador '||player_id||' tem '||COUNT(*) FROM contracts WHERE status='active'
      GROUP BY player_id HAVING COUNT(*)>1"),
    ("contrato_datas_invertidas",
     "SELECT 'contrato '||id FROM contracts WHERE end_date < start_date"),
    ("partida_fora_da_competicao",
     "SELECT 'partida '||m.id FROM matches m WHERE
        NOT EXISTS(SELECT 1 FROM competition_entries e WHERE e.competition_id=m.competition_id AND e.club_id=m.home_club_id)
     OR NOT EXISTS(SELECT 1 FROM competition_entries e WHERE e.competition_id=m.competition_id AND e.club_id=m.away_club_id)"),
    ("clube_joga_duas_vezes_no_mesmo_dia",
     "SELECT 'clube '||club||' em '||match_date FROM (
        SELECT home_club_id club, match_date FROM matches
        UNION ALL SELECT away_club_id, match_date FROM matches)
      GROUP BY club, match_date HAVING COUNT(*)>1"),
    ("calendario_incompleto_ou_duplicado",
     "SELECT 'competição '||t.id||' esperava '||(t.n*(t.n-1))||' jogos, tem '||t.m FROM (
        SELECT c.id,
          (SELECT COUNT(*) FROM competition_entries e WHERE e.competition_id=c.id) n,
          (SELECT COUNT(*) FROM matches m WHERE m.competition_id=c.id) m
        FROM competitions c) t WHERE t.m != t.n*(t.n-1)"),
    ("saldo_do_clube_diverge_do_livro_caixa",
     "SELECT 'clube '||c.id FROM clubs c WHERE c.balance_cents !=
        c.initial_balance_cents + COALESCE((SELECT SUM(amount_cents) FROM ledger l WHERE l.club_id=c.id),0)"),
    ("transferencia_sem_lancamento_financeiro",
     "SELECT 'transferência '||t.id FROM transfers t WHERE t.fee_cents>0 AND (
        (t.to_club_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM ledger l WHERE l.ref_id=t.id AND l.club_id=t.to_club_id AND l.amount_cents=-t.fee_cents))
     OR (t.from_club_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM ledger l WHERE l.ref_id=t.id AND l.club_id=t.from_club_id AND l.amount_cents=t.fee_cents)))"),
    ("temporada_ativa_invalida",
     "SELECT 'temporadas ativas: '||COUNT(*) FROM seasons WHERE status='active' HAVING COUNT(*)>1"),
    ("meta_sem_career_id",
     "SELECT 'meta.career_id ausente' WHERE NOT EXISTS(SELECT 1 FROM meta WHERE key='career_id')"),
    ("estado_do_jogo_ausente",
     "SELECT 'game_state ausente' WHERE NOT EXISTS(SELECT 1 FROM game_state)"),
    ("data_de_nascimento_invalida",
     "SELECT 'jogador '||id FROM players
      WHERE birth_date NOT GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'"),
    ("referencia_externa_orfa",
     "SELECT 'ref '||r.entity_type||':'||r.entity_id FROM external_refs r WHERE
        (r.entity_type='club' AND NOT EXISTS(SELECT 1 FROM clubs x WHERE x.id=r.entity_id))
     OR (r.entity_type='player' AND NOT EXISTS(SELECT 1 FROM players x WHERE x.id=r.entity_id))
     OR (r.entity_type='country' AND NOT EXISTS(SELECT 1 FROM countries x WHERE x.id=r.entity_id))
     OR (r.entity_type='league' AND NOT EXISTS(SELECT 1 FROM leagues x WHERE x.id=r.entity_id))"),
    ("entidade_com_referencia_duplicada",
     "SELECT entity_type||':'||entity_id||' fonte '||source FROM external_refs
      GROUP BY entity_type, entity_id, source HAVING COUNT(*)>1"),
    ("gols_da_partida_x_eventos",
     "SELECT 'partida '||m.id FROM matches m WHERE EXISTS(SELECT 1 FROM match_team_stats s WHERE s.match_id=m.id)
        AND (m.home_goals != (SELECT COUNT(*) FROM match_events e WHERE e.match_id=m.id AND e.kind='goal' AND e.club_id=m.home_club_id)
          OR m.away_goals != (SELECT COUNT(*) FROM match_events e WHERE e.match_id=m.id AND e.kind='goal' AND e.club_id=m.away_club_id))"),
    ("gols_da_partida_x_jogadores",
     "SELECT 'partida '||m.id FROM matches m WHERE EXISTS(SELECT 1 FROM match_team_stats s WHERE s.match_id=m.id)
        AND (m.home_goals != COALESCE((SELECT SUM(goals) FROM match_player_stats p WHERE p.match_id=m.id AND p.club_id=m.home_club_id),0)
          OR m.away_goals != COALESCE((SELECT SUM(goals) FROM match_player_stats p WHERE p.match_id=m.id AND p.club_id=m.away_club_id),0))"),
    ("estatisticas_de_partida_nao_jogada",
     "SELECT 'partida '||m.id FROM matches m WHERE m.status!='played' AND
        (EXISTS(SELECT 1 FROM match_team_stats s WHERE s.match_id=m.id) OR EXISTS(SELECT 1 FROM match_events e WHERE e.match_id=m.id))"),
    ("estatisticas_de_partida_incompletas",
     "SELECT 'partida '||match_id FROM match_team_stats GROUP BY match_id HAVING COUNT(*)!=2"),
    ("escalacao_com_jogador_de_outro_clube",
     "SELECT 'clube '||l.club_id||' jogador '||l.player_id FROM lineup_slots l JOIN players p ON p.id=l.player_id
      WHERE p.club_id IS NOT l.club_id"),
    ("categoria_invalida_no_livro_caixa",
     "SELECT 'lançamento '||id||' categoria '||category FROM ledger WHERE category NOT IN
        ('transfer_in','transfer_out','salary','ticket','tv','sponsor','ops','prize','loan_in','loan_out','release_fee','bonus')"),
    ("bilheteria_x_livro_caixa",
     "SELECT 'partida '||m.id FROM matches m WHERE m.attendance IS NOT NULL AND (m.ticket_price_cents IS NULL OR NOT EXISTS(
        SELECT 1 FROM ledger l WHERE l.ref_id=m.id AND l.category='ticket' AND l.club_id=m.home_club_id AND l.amount_cents=m.attendance*m.ticket_price_cents))"),
    ("publico_acima_da_capacidade",
     "SELECT 'partida '||m.id FROM matches m JOIN clubs c ON c.id=m.home_club_id WHERE m.attendance > c.capacity"),
    ("proposta_pendente_de_jogador_que_nao_e_do_vendedor",
     "SELECT 'proposta '||o.id FROM transfer_offers o WHERE o.status='pending'
        AND NOT EXISTS(SELECT 1 FROM players p WHERE p.id=o.player_id AND p.club_id=o.seller_club_id)"),
    ("mais_de_um_clube_do_usuario",
     "SELECT 'clubes controlados: '||SUM(user_controlled) FROM clubs HAVING SUM(user_controlled)>1"),
];

const ID_TABLES: &[&str] = &[
    "countries", "leagues", "clubs", "players", "contracts", "seasons",
    "competitions", "matches", "transfers", "ledger",
];

pub fn audit(conn: &Connection) -> Result<AuditReport> {
    let mut rep = AuditReport::default();
    let push = |rep: &mut AuditReport, code: &str, detail: String| {
        if rep.issues.iter().filter(|i| i.code == code).count() < MAX_PER_CODE {
            rep.issues.push(AuditIssue { code: code.into(), detail });
        }
    };

    // 1. Integridade estrutural do SQLite.
    let ic: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if ic != "ok" {
        push(&mut rep, "sqlite_integrity_check", ic);
        return Ok(rep); // não faz sentido consultar um banco estruturalmente quebrado
    }
    let fk_violations = conn
        .prepare("PRAGMA foreign_key_check")?
        .query_map([], |r| Ok(format!("{}→{}", r.get::<_, String>(0)?, r.get::<_, String>(2)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for v in fk_violations {
        push(&mut rep, "chave_estrangeira", v);
    }

    // 2. Versão do schema.
    let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if ver != LATEST_VERSION {
        push(&mut rep, "versao_do_schema", format!("v{ver}, esperado v{LATEST_VERSION}"));
        return Ok(rep);
    }

    // 3. Formato dos IDs.
    for t in ID_TABLES {
        let sql = format!("SELECT '{t}:'||id FROM {t} WHERE length(id)!=36");
        for d in query_strings(conn, &sql)? {
            push(&mut rep, "id_mal_formado", d);
        }
    }

    // 4. Regras de negócio.
    for (code, sql) in CHECKS {
        for d in query_strings(conn, sql)? {
            push(&mut rep, code, d);
        }
    }

    // 5. Contagens (úteis para comparar antes/depois).
    for t in ID_TABLES.iter().chain(["competition_entries"].iter()) {
        let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?;
        rep.counts.insert((*t).to_string(), n);
    }
    Ok(rep)
}

fn query_strings(conn: &Connection, sql: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare(sql)?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<_, _>>()?)
}
