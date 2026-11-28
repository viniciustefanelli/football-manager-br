//! Estimativas controladas para o que o Brasfoot NÃO guarda nos arquivos de time.
//!
//! TUDO aqui é estimativa e é gravado como `data_quality='estimated'`, com `ability_method`
//! identificando a versão do método, para poder ser recalibrado depois sem perder o original
//! (o registro bruto fica em `external_refs.raw_json`).
//!
//! CALIBRAÇÃO (método v1): três elencos do editor do usuário (Cruzeiro nível 20, Mirassol 19,
//! Bayern 24; 76 jogadores). Veja docs/DATA_METHODOLOGY.md.
use fm_core::date::Date;
use sha2::{Digest, Sha256};

pub const METHOD: &str = "brasfoot-estimate-v1";

/// Faixa de níveis com observação direta. Fora dela a força é EXTRAPOLADA (e sinalizada).
pub const CALIBRATED_LEVELS: std::ops::RangeInclusive<i32> = 19..=24;

// Média de força dos jogadores "comuns" por nível observada: (19) 42,1  (20) 47,0  (24) 51,9.
// Ajuste linear por mínimos quadrados: resíduos de até 1,8 pontos.
const BASE_INTERCEPT: f64 = 10.25;
const BASE_SLOPE: f64 = 1.75;
// Bônus médios sobre a média comum do time (observados em 3 times):
const BONUS_F: f64 = 8.8; //  f=1:       +8,4 / +9,3 / +8,6
const BONUS_STAR: f64 = 9.4; // estrela:  +10,1 / +7,9 / +10,3
const BONUS_BOTH: f64 = 16.0; // os dois: +15 a +18
const JITTER: f64 = 2.5; // dispersão dos comuns dentro do time: ±2 a ±2,5

/// Número pseudoaleatório estável em [0,1) derivado de uma chave (mesma chave, mesmo valor).
pub fn unit_from_key(key: &str, salt: &str) -> f64 {
    let h = Sha256::digest(format!("{salt}|{key}").as_bytes());
    let n = u64::from_be_bytes(h[..8].try_into().unwrap());
    (n >> 11) as f64 / (1u64 << 53) as f64
}

pub fn base_for_level(level: i32) -> f64 {
    BASE_INTERCEPT + BASE_SLOPE * level as f64
}

/// Força esperada (centro da distribuição), sem a dispersão individual.
pub fn expected_ability(level: i32, tier_f: bool, star: bool) -> f64 {
    let bonus = match (tier_f, star) {
        (true, true) => BONUS_BOTH,
        (true, false) => BONUS_F,
        (false, true) => BONUS_STAR,
        (false, false) => 0.0,
    };
    base_for_level(level) + bonus
}

/// Retorna (força estimada, extrapolada?).
pub fn ability(level: i32, tier_f: bool, star: bool, key: &str) -> (i32, bool) {
    let jitter = (unit_from_key(key, "ability") * 2.0 - 1.0) * JITTER;
    let v = (expected_ability(level, tier_f, star) + jitter).round() as i32;
    (v.clamp(10, 95), !CALIBRATED_LEVELS.contains(&level))
}

/// Potencial na nossa escala (>= habilidade). `pot10` é o "Potencial" 0..10 do Brasfoot.
/// Margem = pot10 * anos até os 30 / 6: um jovem com 9/10 ganha bastante, um veterano nada.
pub fn potential(ability: i32, age: i32, pot10: i32) -> i32 {
    let years = (30 - age).max(0);
    (ability + pot10.clamp(0, 10) * years / 6).clamp(ability, 100)
}

/// Salário anual em centavos. Ponto observado: força 46 => 108.000/mês (Japa, Cruzeiro).
/// O crescimento de 12% por ponto de força é SUPOSIÇÃO (sem outros pontos observados).
pub fn annual_salary_cents(ability: i32) -> i64 {
    let monthly = 108_000.0 * 1.12f64.powi(ability - 46);
    (monthly * 12.0 * 100.0).round() as i64
}

/// Caixa inicial provisório em centavos (até existir o FinanceSystem). Pontos observados:
/// Bayern (24) 29,1 mi; Mirassol (19) 15,3 mi; Ituano (11) 10 mi; piso 3,5 mi.
pub fn club_balance_cents(level: i32) -> i64 {
    ((1_200_000i64 * level as i64).max(3_500_000)) * 100
}

/// Reputação 0..100 a partir da reputação Brasfoot (0..5) e do nível (1..24).
pub fn club_reputation(level: i32, rep: i32) -> i32 {
    (10 * rep.clamp(0, 5) + 2 * level).clamp(0, 100)
}

/// O Brasfoot só informa a idade. Data de nascimento ESTIMADA: ano = temporada - idade;
/// mês e dia estáveis a partir da chave.
pub fn birth_date(age: i32, season_year: i32, key: &str) -> Date {
    let m = 1 + (unit_from_key(key, "month") * 12.0) as u32;
    let d = 1 + (unit_from_key(key, "day") * 28.0) as u32;
    Date::new(season_year - age, m.min(12), d.min(28))
}

/// Fim de contrato ESTIMADO: 1 a 3 anos.
pub fn contract_end(season_year: i32, key: &str) -> Date {
    let years = 1 + (unit_from_key(key, "contract") * 3.0) as i32;
    Date::new(season_year + years.min(3) - 1, 12, 31)
}

/// Posição do Brasfoot (5 grupos) para as 10 posições do jogo. Grosseiro: o Brasfoot não separa
/// volante/meia ofensivo nem pontas; refinar com as características na Fase 3.
pub fn position(code: i32, left_sided: bool) -> Option<&'static str> {
    Some(match code {
        0 => "GK",
        1 => if left_sided { "LB" } else { "RB" },
        2 => "CB",
        3 => "CM",
        4 => "ST",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reproduz_as_medias_observadas_dentro_da_tolerancia() {
        // (nível, média comum observada)
        for (lvl, obs) in [(19, 42.1), (20, 47.0), (24, 51.9)] {
            assert!((base_for_level(lvl) - obs).abs() < 2.0, "nível {lvl}: {} vs {obs}", base_for_level(lvl));
        }
    }

    #[test]
    fn camadas_respeitam_a_ordem_observada() {
        let media = |f, s| -> f64 {
            (0..400).map(|i| ability(20, f, s, &format!("k{i}")).0 as f64).sum::<f64>() / 400.0
        };
        let (comum, f, star, ambos) = (media(false, false), media(true, false), media(false, true), media(true, true));
        assert!(comum < f && f < ambos && comum < star && star < ambos, "{comum} {f} {star} {ambos}");
        assert!((f - comum - 8.8).abs() < 1.0 && (ambos - comum - 16.0).abs() < 1.0);
    }

    /// (nível, f, estrela, força) dos 76 jogadores lidos no editor do usuário:
    /// Mirassol (19), Cruzeiro (20), Bayern (24).
    const OBSERVADOS: &[(i32, u8, u8, i32)] = &[(24,1,1,65), (24,0,0,51), (24,1,0,62), (24,0,1,62), (24,1,0,60), (24,0,0,53), (24,0,0,52), (24,1,1,69), (24,0,0,51), (24,0,0,51), (24,1,0,59), (24,0,1,61), (24,1,0,61), (24,1,0,60), (24,0,0,54), (24,1,0,60), (24,1,0,60), (24,0,1,63), (24,0,0,50), (24,0,0,53), (24,0,0,52), (24,0,0,52), (19,0,0,42), (19,0,0,42), (19,0,1,50), (19,0,0,42), (19,1,0,52), (19,0,0,40), (19,0,0,43), (19,0,0,44), (19,0,0,43), (19,0,0,39), (19,0,0,44), (19,1,0,51), (19,0,0,44), (19,1,0,50), (19,0,0,43), (19,0,0,42), (19,1,0,52), (19,0,0,42), (19,1,0,52), (19,0,0,41), (19,0,0,42), (19,0,0,40), (20,1,0,57), (20,1,0,54), (20,0,0,47), (20,0,0,47), (20,0,0,47), (20,0,0,49), (20,0,0,48), (20,1,0,56), (20,0,1,57), (20,0,0,47), (20,0,0,48), (20,1,0,55), (20,0,0,48), (20,0,0,46), (20,1,0,56), (20,0,0,47), (20,0,0,49), (20,0,0,48), (20,0,0,46), (20,0,0,46), (20,0,1,59), (20,0,0,48), (20,0,0,46), (20,0,0,48), (20,0,0,48), (20,0,0,45), (20,0,0,46), (20,0,1,56), (20,0,0,47), (20,0,0,46), (20,1,1,65), (20,0,0,44)];

    #[test]
    fn erro_do_modelo_contra_os_76_jogadores_observados() {
        let n = OBSERVADOS.len() as f64;
        assert_eq!(OBSERVADOS.len(), 76);
        let res: Vec<f64> = OBSERVADOS
            .iter()
            .map(|&(l, f, s, forca)| forca as f64 - expected_ability(l, f == 1, s == 1))
            .collect();
        let rmse = (res.iter().map(|r| r * r).sum::<f64>() / n).sqrt();
        let max = res.iter().fold(0f64, |m, r| m.max(r.abs()));
        // medido na calibração: RMSE 1,92 e erro máximo 4,5. Se mudar a fórmula, isto avisa.
        assert!(rmse < 2.2, "RMSE {rmse}");
        assert!(max < 5.0, "erro máximo {max}");
    }

    #[test]
    fn dispersao_individual_fica_em_torno_da_base_do_modelo() {
        for lvl in [19, 20, 24] {
            for i in 0..500 {
                let v = ability(lvl, false, false, &format!("x{i}")).0 as f64;
                assert!((v - base_for_level(lvl)).abs() <= JITTER + 0.51, "nível {lvl}: {v}");
            }
        }
    }

    #[test]
    fn determinismo_limites_e_extrapolacao() {
        assert_eq!(ability(20, true, false, "a"), ability(20, true, false, "a"));
        assert!(!ability(20, false, false, "a").1);
        assert!(ability(11, false, false, "a").1 && ability(30, false, false, "a").1);
        for lvl in -5..60 {
            let (v, _) = ability(lvl, true, true, "z");
            assert!((10..=95).contains(&v));
        }
    }

    #[test]
    fn potencial_nunca_abaixo_da_habilidade_e_cai_com_a_idade() {
        for age in 15..45 {
            for p in 0..=10 {
                let v = potential(50, age, p);
                assert!((50..=100).contains(&v));
            }
        }
        assert!(potential(50, 18, 9) > potential(50, 28, 9));
        assert_eq!(potential(50, 33, 10), 50);
        assert_eq!(potential(99, 17, 10), 100);
    }

    #[test]
    fn salario_passa_pelo_ponto_observado_e_cresce() {
        assert_eq!(annual_salary_cents(46), 108_000 * 12 * 100);
        assert!(annual_salary_cents(60) > annual_salary_cents(50));
    }

    #[test]
    fn datas_estaveis_e_coerentes() {
        let b = birth_date(25, 2026, "chave");
        assert_eq!(b, birth_date(25, 2026, "chave"));
        assert_eq!(b.y, 2001);
        assert_eq!(b.age_on(Date::new(2026, 12, 31)), 25);
        for i in 0..200 {
            let e = contract_end(2026, &format!("c{i}"));
            assert!((2026..=2028).contains(&e.y) && (e.m, e.d) == (12, 31));
        }
    }

    #[test]
    fn mapeamento_de_posicoes() {
        assert_eq!(position(0, false), Some("GK"));
        assert_eq!(position(1, true), Some("LB"));
        assert_eq!(position(1, false), Some("RB"));
        assert_eq!(position(9, false), None);
    }
}
