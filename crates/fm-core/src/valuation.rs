//! Valor de mercado, salário e limites de elenco. Modelos ajustados nos prints do jogo do usuário
//! (ver docs/DATA_METHODOLOGY.md e docs/FINANCE.md); são ESTIMATIVAS.

pub const MIN_SQUAD: usize = 18;
pub const MAX_SQUAD: usize = 40;
pub const MIN_GOALKEEPERS: usize = 2;
/// Piso arbitrário do salário mensal (reais): abaixo de força 38 não há observação.
pub const MIN_MONTHLY_SALARY: f64 = 20_000.0;

/// Salário MENSAL estimado em reais para jogadores de clubes BRASILEIROS.
///
/// Mínimos quadrados em 50 jogadores do Cruzeiro (nível 20) e do Chapecoense (nível 16), forças 38 a 65:
/// `-1,71 + 2,27 x força + 58,71 x estrela - 6,96 x goleiro` (mil reais). RMSE 3,6 mil na amostra e
/// 3,7 mil deixando um time de fora (só jogadores sem estrela; o bônus de estrela vem de 4 jogadores).
/// NÃO vale para outras ligas: em força igual, clubes europeus grandes pagam até ~40 mil a mais.
/// Suposição confirmada pelo usuário: o valor exibido pelo Brasfoot é mensal.
pub fn monthly_salary_reais(ability: i32, star: bool, goalkeeper: bool) -> f64 {
    let k = -1.71 + 2.27 * ability as f64 + if star { 58.71 } else { 0.0 } - if goalkeeper { 6.96 } else { 0.0 };
    (k * 1000.0).max(MIN_MONTHLY_SALARY)
}

/// Salário anual em centavos (o jogo cobra a folha por rodada, em 1/rodadas do valor anual).
pub fn annual_salary_cents(ability: i32, star: bool, goalkeeper: bool) -> i64 {
    (monthly_salary_reais(ability, star, goalkeeper) * 12.0 * 100.0).round() as i64
}

/// Valor de mercado em centavos.
///
/// `ln(V em milhões) = -2,479 + 0,0884 x força + 0,0340 x anos abaixo de 27 - 0,03 x anos acima de 29`.
/// Os dois primeiros coeficientes foram ajustados em 64 jogadores (Cruzeiro, Chapecoense e 14 goleiros de elite);
/// erro típico ~24% em log 0,213. A QUEDA depois dos 29 anos é uma SUPOSIÇÃO (a amostra não a identifica: sem ela
/// o ajuste dava efeito nulo ou até positivo da idade, e o erro cairia só de 0,213 para 0,196).
/// Subestima os goleiros de clubes gigantes (Courtois: 50 mi observado, ~32 mi previsto).
pub fn market_value_cents(ability: f64, age: i32) -> i64 {
    let young = (27 - age).max(0) as f64;
    let old = (age - 29).max(0) as f64;
    let millions = (-2.47935 + 0.08838 * ability + 0.03398 * young - 0.03 * old).exp();
    (millions * 1_000_000.0 * 100.0).round() as i64
}

/// Salário anual (centavos) que o jogador pede para assinar ou renovar.
/// Nunca menos que o do modelo; na renovação mantém 97% do que já ganha; veteranos aceitam menos, jovens pedem mais.
pub fn salary_demand_cents(ability: i32, age: i32, current_annual: Option<i64>) -> i64 {
    let base = annual_salary_cents(ability, false, false);
    let mut d = base.max(current_annual.map(|c| (c as f64 * 0.97) as i64).unwrap_or(0)) as f64;
    d *= if age >= 34 { 0.90 } else if age <= 21 { 1.05 } else { 1.0 };
    d.round() as i64
}

/// Anos de contrato que o jogador aceita de bom grado (mais jovem, mais longo).
pub fn natural_contract_years(age: i32) -> i32 {
    if age <= 24 { 3 } else if age <= 30 { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (força, idade, valor em milhões) dos prints do jogo: Cruzeiro, Chapecoense e goleiros de elite.
    const OBS: &[(i32, i32, f64)] = &[
        (65,38,18.0),(48,24,6.8),(47,20,7.3),(57,19,12.0),(56,23,11.0),(49,17,8.5),(46,30,5.1),(44,36,4.0),(48,25,6.3),(47,20,6.9),(47,30,5.3),(46,31,4.9),
        (46,21,6.8),(46,20,6.9),(59,28,14.0),(57,29,13.0),(56,30,9.0),(54,28,8.7),(48,25,6.6),(48,20,7.3),(48,31,5.4),(46,22,6.6),(45,33,4.9),(56,24,18.0),
        (55,22,12.0),(45,36,3.2),(39,27,2.7),(38,35,2.1),(47,28,4.5),(47,25,5.3),(40,31,2.5),(39,30,2.4),(38,22,3.3),(38,34,2.4),(38,22,3.3),(48,27,4.9),
        (48,28,4.7),(40,28,2.7),(39,29,2.5),(39,32,2.5),(38,22,3.3),(38,21,3.5),(49,22,6.4),(48,27,4.9),(46,36,3.3),(41,20,4.0),(40,26,2.8),(40,26,2.9),
        (39,26,2.8),(38,31,2.2),(68,33,50.0),(65,39,45.0),(61,26,32.0),(61,24,14.0),(61,24,14.0),(60,33,18.0),(59,30,12.0),(59,28,12.0),(59,28,12.0),
        (59,29,13.0),(58,33,20.0),(58,31,11.0),(57,35,11.0),(57,30,11.0),
    ];

    #[test]
    fn erro_do_valor_de_mercado_contra_os_64_observados() {
        assert_eq!(OBS.len(), 64);
        let e: Vec<f64> = OBS.iter().map(|&(f, a, v)| (market_value_cents(f as f64, a) as f64 / 1e8 / v).ln()).collect();
        let rmse = (e.iter().map(|x| x * x).sum::<f64>() / e.len() as f64).sqrt();
        let bias = e.iter().sum::<f64>() / e.len() as f64;
        assert!(rmse < 0.24, "RMSE em log {rmse:.3} (~{:.0}%)", 100.0 * (rmse.exp() - 1.0)); // medido: 0,213
        assert!(bias.abs() < 0.05, "viés {bias:.3}");
    }

    #[test]
    fn valor_cresce_com_a_forca_e_cai_com_a_idade_depois_dos_27() {
        for f in 35..70 {
            assert!(market_value_cents(f as f64 + 1.0, 25) > market_value_cents(f as f64, 25));
        }
        assert!(market_value_cents(50.0, 20) > market_value_cents(50.0, 27));
        assert!(market_value_cents(50.0, 27) > market_value_cents(50.0, 35));
        assert!(market_value_cents(50.0, 17) > market_value_cents(50.0, 22), "promessa vale mais");
    }

    #[test]
    fn salario_do_modelo_e_o_calibrado_e_a_exigencia_respeita_as_regras() {
        assert_eq!(annual_salary_cents(46, false, false), (monthly_salary_reais(46, false, false) * 1200.0).round() as i64);
        assert!(monthly_salary_reais(1, false, true) == MIN_MONTHLY_SALARY);
        let base = annual_salary_cents(50, false, false);
        assert_eq!(salary_demand_cents(50, 27, None), base);
        assert!(salary_demand_cents(50, 27, Some(base * 2)) > base * 19 / 10, "renovação mantém o que ganha");
        assert!(salary_demand_cents(50, 36, None) < base && salary_demand_cents(50, 19, None) > base);
    }
}
