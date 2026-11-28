//! Estimativas controladas para o que o Brasfoot NÃO guarda nos arquivos de time.
//!
//! TUDO aqui é estimativa e é gravado como `data_quality='estimated'`, com `ability_method`
//! identificando a versão do método, para poder ser recalibrado depois sem perder o original
//! (o registro bruto fica em `external_refs.raw_json`).
//!
//! CALIBRAÇÃO (método v2): oito elencos do editor do usuário (190 jogadores): níveis 16 (Internacional,
//! Remo), 18 (Botafogo), 19 (Mirassol, Corinthians), 20 (Cruzeiro, Palmeiras) e 24 (Bayern).
//! Erro: RMSE 1,74 na amostra e 2,12 deixando um time de fora de cada vez (o realista).
//! O v1 (3 times) previu os 5 elencos seguintes sem vê-los com RMSE 1,66. Veja docs/DATA_METHODOLOGY.md.
use fm_core::date::Date;
use sha2::{Digest, Sha256};

pub const METHOD: &str = "brasfoot-estimate-v2";

/// Faixa de níveis com observação direta. Fora dela a força é EXTRAPOLADA (e sinalizada).
pub const CALIBRATED_LEVELS: std::ops::RangeInclusive<i32> = 16..=24;

// Mínimos quadrados em 190 jogadores: força = 9,85 + 1,790 x nível + bônus de camada.
// Médias de "comuns" observadas: (16) 38,7  (18) 40,5  (19) 42,8  (20) 47,5  (24) 51,9.
const BASE_INTERCEPT: f64 = 9.85;
const BASE_SLOPE: f64 = 1.790;
// Bônus sobre os comuns do time. Amostras: destaque f=1 (53), estrela (14), os dois (só 4!).
const BONUS_F: f64 = 8.4;
const BONUS_STAR: f64 = 9.7;
const BONUS_BOTH: f64 = 15.8;
/// Potencial do Brasfoot válido: 0 a 10. Valores fora disso são defeito do arquivo de origem.
pub const NEUTRAL_POTENTIAL: i32 = 5;
pub fn potential_in_range(p: i32) -> bool {
    (0..=10).contains(&p)
}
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
    fn reproduz_as_medias_dos_comuns_por_time_dentro_da_tolerancia() {
        // (nível, média dos jogadores comuns observada): Internacional/Remo 16, Botafogo 18,
        // Mirassol/Corinthians 19, Cruzeiro/Palmeiras 20, Bayern 24
        for (lvl, obs) in [(16, 38.9), (16, 38.5), (18, 40.5), (19, 42.1), (19, 43.5), (20, 47.0), (20, 47.9), (24, 51.9)] {
            assert!((base_for_level(lvl) - obs).abs() < 3.0, "nível {lvl}: {} vs {obs}", base_for_level(lvl));
        }
    }

    #[test]
    fn camadas_respeitam_a_ordem_observada() {
        let media = |f, s| -> f64 {
            (0..400).map(|i| ability(20, f, s, &format!("k{i}")).0 as f64).sum::<f64>() / 400.0
        };
        let (comum, f, star, ambos) = (media(false, false), media(true, false), media(false, true), media(true, true));
        assert!(comum < f && f < ambos && comum < star && star < ambos, "{comum} {f} {star} {ambos}");
        assert!((f - comum - 8.4).abs() < 1.0 && (ambos - comum - 15.8).abs() < 1.0);
    }

    /// (nível, f, estrela, força) dos 190 jogadores lidos no editor do usuário, 8 times:
    /// Internacional e Remo (16), Botafogo (18), Mirassol e Corinthians (19), Cruzeiro e Palmeiras (20), Bayern (24).
    const OBSERVADOS: &[(i32, u8, u8, i32)] = &[(24,1,1,65), (24,0,0,51), (24,1,0,62), (24,0,1,62), (24,1,0,60), (24,0,0,53), (24,0,0,52), (24,1,1,69), (24,0,0,51), (24,0,0,51), (24,1,0,59), (24,0,1,61), (24,1,0,61), (24,1,0,60), (24,0,0,54), (24,1,0,60), (24,1,0,60), (24,0,1,63), (24,0,0,50), (24,0,0,53), (24,0,0,52), (24,0,0,52), (19,0,0,42), (19,0,0,42), (19,0,1,50), (19,0,0,42), (19,1,0,52), (19,0,0,40), (19,0,0,43), (19,0,0,44), (19,0,0,43), (19,0,0,39), (19,0,0,44), (19,1,0,51), (19,0,0,44), (19,1,0,50), (19,0,0,43), (19,0,0,42), (19,1,0,52), (19,0,0,42), (19,1,0,52), (19,0,0,41), (19,0,0,42), (19,0,0,40), (20,1,0,57), (20,1,0,54), (20,0,0,47), (20,0,0,47), (20,0,0,47), (20,0,0,49), (20,0,0,48), (20,1,0,56), (20,0,1,57), (20,0,0,47), (20,0,0,48), (20,1,0,55), (20,0,0,48), (20,0,0,46), (20,1,0,56), (20,0,0,47), (20,0,0,49), (20,0,0,48), (20,0,0,46), (20,0,0,46), (20,0,1,59), (20,0,0,48), (20,0,0,46), (20,0,0,48), (20,0,0,48), (20,0,0,45), (20,0,0,46), (20,0,1,56), (20,0,0,47), (20,0,0,46), (20,1,1,65), (20,0,0,44), (18,0,0,40), (18,1,0,48), (18,1,0,49), (18,1,0,48), (18,0,0,41), (18,1,0,52), (18,0,0,41), (18,0,0,39), (18,1,0,51), (18,0,0,41), (18,0,0,41), (18,0,1,50), (18,0,0,38), (18,0,0,42), (18,0,0,40), (18,0,0,42), (18,0,0,41), (18,1,0,50), (18,1,0,49), (18,0,0,41), (18,1,0,51), (18,1,0,48), (18,0,0,39), (19,1,0,50), (19,0,0,42), (19,0,0,44), (19,0,0,45), (19,0,1,54), (19,0,0,44), (19,0,0,44), (19,0,0,43), (19,0,0,42), (19,0,1,52), (19,0,0,43), (19,0,0,44), (19,1,0,50), (19,1,0,52), (19,0,0,44), (19,1,0,53), (19,1,0,50), (19,0,1,54), (19,0,0,44), (19,0,0,43), (19,1,0,50), (19,0,0,44), (16,0,0,38), (16,1,0,46), (16,1,0,48), (16,0,0,38), (16,0,0,38), (16,1,0,46), (16,1,1,54), (16,1,0,47), (16,0,0,37), (16,0,0,39), (16,0,0,38), (16,0,0,41), (16,0,0,39), (16,1,0,45), (16,0,1,47), (16,0,0,38), (16,1,0,47), (16,1,0,47), (16,0,0,40), (16,0,0,39), (16,0,0,41), (16,0,0,39), (16,0,0,40), (16,0,0,38), (16,0,0,39), (16,0,0,38), (16,0,0,40), (16,0,0,37), (16,0,0,38), (16,0,0,39), (16,0,0,39), (16,1,0,48), (16,0,0,38), (16,0,0,37), (16,0,0,38), (16,0,0,39), (16,0,0,38), (16,0,0,40), (16,0,0,40), (16,1,0,48), (16,0,0,39), (16,1,0,49), (16,0,0,39), (16,1,0,47), (16,0,0,37), (16,0,0,39), (20,1,0,55), (20,1,0,57), (20,0,1,55), (20,0,0,50), (20,0,0,48), (20,1,0,56), (20,0,0,48), (20,0,0,48), (20,0,0,50), (20,0,0,48), (20,1,0,56), (20,1,0,55), (20,1,0,56), (20,0,0,48), (20,1,0,57), (20,0,0,47), (20,1,0,57), (20,1,0,54), (20,0,0,44), (20,0,0,47), (20,0,1,58), (20,0,0,49), (20,1,0,55)];

    #[test]
    fn erro_do_modelo_contra_os_190_jogadores_observados() {
        let n = OBSERVADOS.len() as f64;
        assert_eq!(OBSERVADOS.len(), 190);
        let res: Vec<f64> = OBSERVADOS
            .iter()
            .map(|&(l, f, s, forca)| forca as f64 - expected_ability(l, f == 1, s == 1))
            .collect();
        let rmse = (res.iter().map(|r| r * r).sum::<f64>() / n).sqrt();
        let max = res.iter().fold(0f64, |m, r| m.max(r.abs()));
        // medido: RMSE 1,74 na amostra (2,12 deixando um time de fora, ver a metodologia). Se mudar a fórmula, isto avisa.
        assert!(rmse < 2.0, "RMSE {rmse}");
        assert!(max < 5.4, "erro máximo {max}");
    }

    #[test]
    fn dispersao_individual_fica_em_torno_da_base_do_modelo() {
        for lvl in [16, 20, 24] {
            for i in 0..500 {
                let v = ability(lvl, false, false, &format!("x{i}")).0 as f64;
                assert!((v - base_for_level(lvl)).abs() <= JITTER + 0.51, "nível {lvl}: {v}");
            }
        }
    }

    #[test]
    fn determinismo_limites_e_extrapolacao() {
        assert_eq!(ability(20, true, false, "a"), ability(20, true, false, "a"));
                assert!(ability(11, false, false, "a").1 && ability(30, false, false, "a").1);
        assert!(!ability(16, false, false, "a").1 && !ability(24, false, false, "a").1);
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
