//! Adaptação a posição, escalação automática e validação.
use super::{PlayerCard, Role, Role::*};
use crate::error::{FmError, Result};
use std::collections::HashSet;

/// Quanto da habilidade o jogador mantém quando joga num espaço que não é o natural.
pub fn fit(natural: Role, slot: Role) -> f64 {
    if natural == slot {
        return 1.0;
    }
    match (natural, slot) {
        (GK, _) | (_, GK) => 0.15,
        (CB, LB) | (CB, RB) | (LB, RB) | (RB, LB) => 0.90,
        (LB, CB) | (RB, CB) => 0.88,
        (CB, DM) => 0.94,
        (LB, DM) | (RB, DM) => 0.88,
        (LB, LW) | (RB, RW) => 0.95,
        (LB, RW) | (RB, LW) => 0.88,
        (CM, DM) | (DM, CM) | (CM, AM) | (AM, CM) => 0.97,
        (DM, AM) | (AM, DM) => 0.92,
        (CM, LW) | (CM, RW) => 0.93,
        (AM, LW) | (AM, RW) | (LW, AM) | (RW, AM) => 0.96,
        (DM, CB) => 0.93,
        (CM, CB) => 0.85,
        (CM, LB) | (CM, RB) => 0.85,
        (ST, LW) | (ST, RW) => 0.96,
        (ST, AM) => 0.94,
        (LW, RW) | (RW, LW) => 0.93,
        (LW, ST) | (RW, ST) => 0.93,
        (AM, ST) => 0.92,
        (ST, CM) => 0.82,
        (LW, CM) | (RW, CM) => 0.90,
        _ => 0.80,
    }
}

/// Fator de forma física na habilidade (100 => 1,0; 50 => 0,91).
pub fn energy(fitness: f64) -> f64 {
    0.82 + 0.18 * (fitness.clamp(0.0, 100.0) / 100.0)
}

/// Habilidade efetiva de um jogador num espaço (sem características).
pub fn effective(card: &PlayerCard, slot: Role) -> f64 {
    card.ability * fit(card.natural, slot) * energy(card.fitness)
}

/// Monta os 11 titulares (na ordem dos espaços) e o banco (até 7).
/// `squad` deve conter só jogadores disponíveis (sem lesão ou suspensão).
pub fn auto_lineup(squad: &[PlayerCard], slots: &[Role; 11]) -> Result<(Vec<PlayerCard>, Vec<PlayerCard>)> {
    if squad.len() < 11 {
        return Err(FmError::Rule(format!("elenco disponível com só {} jogadores (mínimo 11)", squad.len())));
    }
    // ordem de preenchimento: espaços mais escassos primeiro
    let prio = |r: Role| match r { GK => 0, CB => 1, LB | RB => 2, DM => 3, CM => 4, AM => 5, LW | RW => 6, ST => 7 };
    let mut order: Vec<usize> = (0..11).collect();
    order.sort_by_key(|&i| (prio(slots[i]), i));
    let mut chosen: Vec<usize> = vec![usize::MAX; 11];
    let mut used: HashSet<usize> = HashSet::new();
    for &i in &order {
        let best = (0..squad.len())
            .filter(|k| !used.contains(k))
            .max_by(|&a, &b| effective(&squad[a], slots[i]).total_cmp(&effective(&squad[b], slots[i])).then(b.cmp(&a)))
            .unwrap();
        chosen[i] = best;
        used.insert(best);
    }
    // melhora por trocas entre espaços e por substituição por quem ficou de fora
    for _ in 0..4 {
        let mut improved = false;
        for i in 0..11 {
            for j in (i + 1)..11 {
                let now = effective(&squad[chosen[i]], slots[i]) + effective(&squad[chosen[j]], slots[j]);
                let swp = effective(&squad[chosen[j]], slots[i]) + effective(&squad[chosen[i]], slots[j]);
                if swp > now + 1e-9 {
                    chosen.swap(i, j);
                    improved = true;
                }
            }
            for k in 0..squad.len() {
                if !used.contains(&k) && effective(&squad[k], slots[i]) > effective(&squad[chosen[i]], slots[i]) + 1e-9 {
                    used.remove(&chosen[i]);
                    chosen[i] = k;
                    used.insert(k);
                    improved = true;
                }
            }
        }
        if !improved {
            break;
        }
    }
    let xi: Vec<PlayerCard> = chosen.iter().map(|&k| squad[k].clone()).collect();

    // banco: um goleiro reserva, um defensor, um meia, um atacante e os melhores restantes
    let mut rest: Vec<usize> = (0..squad.len()).filter(|k| !used.contains(k)).collect();
    rest.sort_by(|&a, &b| squad[b].ability.total_cmp(&squad[a].ability).then(a.cmp(&b)));
    let mut bench: Vec<usize> = vec![];
    let group = |r: Role| match r { GK => 0, CB | LB | RB => 1, DM | CM | AM => 2, LW | RW | ST => 3 };
    for g in 0..4 {
        if let Some(&k) = rest.iter().find(|&&k| group(squad[k].natural) == g && !bench.contains(&k)) {
            bench.push(k);
        }
    }
    for &k in &rest {
        if bench.len() >= 7 {
            break;
        }
        if !bench.contains(&k) {
            bench.push(k);
        }
    }
    Ok((xi, bench.iter().map(|&k| squad[k].clone()).collect()))
}

/// Soma das habilidades efetivas dos titulares: critério para escolher a melhor formação.
pub fn lineup_value(xi: &[PlayerCard], slots: &[Role; 11]) -> f64 {
    xi.iter().zip(slots).map(|(p, s)| effective(p, *s)).sum()
}

/// Valida uma escalação manual. Regras duras: 11 distintos, banco distinto e disjunto, tamanho do banco.
pub fn validate(xi: &[PlayerCard], bench: &[PlayerCard]) -> Result<()> {
    if xi.len() != 11 {
        return Err(FmError::Rule(format!("a escalação precisa de 11 titulares, veio {}", xi.len())));
    }
    if bench.len() > 7 {
        return Err(FmError::Rule("o banco tem no máximo 7 reservas".into()));
    }
    let mut seen = HashSet::new();
    for p in xi.iter().chain(bench) {
        if !seen.insert(p.id.clone()) {
            return Err(FmError::Rule(format!("jogador repetido na escalação: {}", p.name)));
        }
    }
    Ok(())
}
