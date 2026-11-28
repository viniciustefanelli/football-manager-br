use fm_core::audit::audit;
use fm_core::save::SaveManager;
use fm_play::Game;
use std::io::Cursor;
use std::path::Path;

fn run(root: &Path, script: &str) -> String {
    let mut g = Game::new(Cursor::new(script.to_string()), Vec::<u8>::new(), root.to_path_buf()).unwrap();
    g.run().unwrap();
    String::from_utf8(g.into_output()).unwrap()
}

fn count(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn temporada_inteira_pelo_terminal_e_a_carreira_continua_na_seguinte() {
    let dir = tempfile::tempdir().unwrap();
    let mut script = String::from("1\nMinha carreira\n2\n3\n"); // nova carreira, demo, 3º clube
    script += "1\n";                                              // elenco
    script += "2\nformacao 4-3-3\ntatica mentalidade +1\ntatica pressao 3\ntatica xyz 1\nformacao 9-9-9\ntrocar 1 99\nauto\nelenco\nok\n"; // escalação e tática
    for _ in 0..38 {
        script += "3\nn\n"; // jogar a rodada sem intervalo
    }
    script += "4\n5\n6\n7\nok\n"; // tabela, artilharia, calendário, finanças (a tela de finanças fecha com ok)
    script += "9\ns\n";       // virar temporada (confirma o aviso de contratos vencendo)
    script += "3\nn\n";       // primeira rodada da temporada seguinte
    script += "0\n3\n";       // menu principal, sair
    let out = run(dir.path(), &script);

    assert!(out.contains("Você é o técnico do"), "{out}");
    assert!(out.contains("Formação 4-3-3"));
    assert!(out.contains("Erro: o valor precisa estar entre -2 e +2"), "tática inválida deve ser recusada com mensagem");
    assert!(out.contains("Erro: eixo desconhecido"));
    assert!(out.contains("Erro: formação desconhecida: 9-9-9"));
    assert!(out.contains("Erro: jogador inexistente"));
    assert_eq!(out.matches("== Rodada de").count(), 39, "38 rodadas + a primeira da temporada seguinte");
    assert!(out.contains("Temporada 2026 encerrada. Começa a temporada 2027"), "{}", &out[out.len().saturating_sub(1500)..]);
    assert!(out.contains("Folha salarial") && out.contains("gols,") && out.contains("Próximos jogos"));
    assert!(out.contains("(jogo salvo automaticamente)"));
    assert!(out.contains("Carreira salva."));

    // o que ficou no disco: íntegro, com tudo jogado e a escolha do usuário gravada
    let mgr = SaveManager::new(dir.path()).unwrap();
    let id = mgr.list_saves().unwrap()[0].career_id.clone();
    let (s, rep) = mgr.load(&id).unwrap();
    assert!(!rep.recovered_from_backup);
    assert!(audit(&s.conn).unwrap().is_ok());
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM seasons"), 2);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 380 + 10);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM clubs WHERE user_controlled=1"), 1);
    let (f, m): (String, i64) = s.conn.query_row("SELECT formation, mentality FROM club_setup", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((f.as_str(), m), ("4-3-3", 1));
}

#[test]
fn intervalo_interativo_aplica_troca_e_tatica_pelo_terminal() {
    let dir = tempfile::tempdir().unwrap();
    // nova carreira demo, clube 1; jogar com intervalo: comandos de intervalo logo após o "s"
    let script = "1\nInterativo\n2\n1\n3\ns\ntroca 2 1\ntroca 99 1\ntatica estilo -2\ntatica ritmo 7\nfoo\nok\n0\n3\n";
    let out = run(dir.path(), script);
    assert!(out.contains("--- INTERVALO:"), "{out}");
    assert!(out.contains("Tática: mentalidade"));
    assert!(out.contains("Erro: números inválidos."));
    assert!(out.contains("Erro: use tatica") || out.contains("Erro:"), "valor fora da faixa recusado");
    assert!(out.contains("Comando desconhecido."));
    assert!(out.contains("substituição: sai"), "a troca do intervalo aparece no relato do jogo");
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = mgr.load(&mgr.list_saves().unwrap()[0].career_id).unwrap();
    assert!(count(&s.conn, "SELECT COUNT(*) FROM match_events WHERE kind='sub' AND minute=45") >= 1);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn fechar_e_continuar_a_carreira_restaura_o_estado() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), "1\nContinuável\n2\n2\n3\nn\n3\nn\n3\nn\n0\n3\n");
    let mgr = SaveManager::new(dir.path()).unwrap();
    let id = mgr.list_saves().unwrap()[0].career_id.clone();
    let antes = {
        let (s, _) = mgr.load(&id).unwrap();
        assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 30);
        fm_core::fingerprint::fingerprint(&s.conn).unwrap()
    };
    // "app reaberto": continua a carreira, olha a tabela e sai sem jogar
    let out = run(dir.path(), "2\n1\n4\n0\n3\n");
    assert!(out.contains("Continuável"), "{out}");
    assert!(out.contains("Clube") && out.contains("SG"), "tabela exibida");
    let (s, _) = mgr.load(&id).unwrap();
    assert_eq!(fm_core::fingerprint::fingerprint(&s.conn).unwrap(), antes, "abrir, olhar e sair não altera o jogo");
}

#[test]
fn entradas_invalidas_e_fim_de_entrada_nao_quebram_nada() {
    let dir = tempfile::tempdir().unwrap();
    for script in ["", "9\n9\n3\n", "1\n", "1\nx\n7\n3\n", "1\nA\n2\nabc\n999\n", "2\n3\n", "1\nB\n2\n1\n99\nabc\n0\n3\n", "1\nC\n2\n1\n2\ntrocar\ntrocar 1\ntrocar 99 1\ntrocar 3 1\nok\n0\n3\n"] {
        run(dir.path(), script); // não pode entrar em pânico nem retornar erro fatal
    }
    // e o que sobrou em disco está íntegro
    let mgr = SaveManager::new(dir.path()).unwrap();
    for sum in mgr.list_saves().unwrap() {
        let (s, _) = mgr.load(&sum.career_id).unwrap();
        assert!(audit(&s.conn).unwrap().is_ok());
    }
}

/// Com os arquivos reais do Brasfoot (variáveis de ambiente), joga uma carreira real pelo terminal.
#[test]
fn carreira_real_do_brasfoot_pelo_terminal_quando_disponivel() {
    let (Ok(teams), Ok(cfg)) = (std::env::var("FM_BRASFOOT_TEAMS_DIR"), std::env::var("FM_BRASFOOT_CFG_DIR")) else {
        eprintln!("(ignorado: defina FM_BRASFOOT_TEAMS_DIR e FM_BRASFOOT_CFG_DIR)");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut script = format!("1\nBrasileirão real\n1\n{teams}\n{cfg}\n\n\n1\n"); // clube de maior reputação
    script += "1\n2\nok\n";
    for _ in 0..8 {
        script += "3\nn\n";
    }
    script += "4\n0\n3\n";
    let out = run(dir.path(), &script);
    assert!(out.contains("Brasileirão - Série A: 20 clubes"), "{}", &out[..out.len().min(1500)]);
    assert_eq!(out.matches("== Rodada de").count(), 8);
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = mgr.load(&mgr.list_saves().unwrap()[0].career_id).unwrap();
    assert!(audit(&s.conn).unwrap().is_ok());
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 80);
    let gols: i64 = count(&s.conn, "SELECT SUM(home_goals+away_goals) FROM matches WHERE status='played'");
    let media = gols as f64 / 80.0;
    assert!((1.6..=3.8).contains(&media), "média de gols da Série A real simulada: {media:.2}");
}

/// O número mostrado ao lado de cada jogador na tela de escalação é o MESMO da tela de elenco
/// (um deslocamento de 1 faria o usuário escolher o jogador errado com `trocar`).
#[test]
fn numeros_do_elenco_e_da_escalacao_sao_os_mesmos_e_trocar_usa_esse_numero() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), "1\nNúmeros\n2\n1\n1\n0\n3\n");
    // do elenco: "<nº> <pos> <nome>"
    // linha do elenco: nº (3 colunas) + espaço, posição (4) + espaço, nome (24 colunas)...
    let squad: Vec<(usize, String)> = out.lines().filter_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        (w.len() > 3 && w[0].parse::<usize>().is_ok() && ["GOL", "ZAG", "LE", "LD", "VOL", "MEI", "MEO", "PTE", "PTD", "ATA"].contains(&w[1]) && !l.contains('#'))
            .then(|| (w[0].parse().unwrap(), l.chars().skip(9).take(24).collect::<String>().trim().to_string()))
    }).collect();
    assert!(squad.len() >= 20, "elenco lido: {}", squad.len());
    // escolhe o último atacante do elenco, põe na vaga 11 e confere na tela de escalação
    let (n, nome) = squad.last().cloned().unwrap();
    let out2 = run(dir.path(), &format!("2\n1\n2\ntrocar 11 {n}\nok\n0\n3\n"));
    let chave = |nome: &str| -> String { nome.chars().take(20).collect() }; // as telas cortam o nome em larguras diferentes
    let linha = out2.lines().filter(|l| l.contains(&format!("#{n} ")) && l.contains(&chave(&nome))).last().expect("jogador escolhido deve aparecer com o número do elenco");
    assert!(linha.trim_start().starts_with("11 "), "o jogador {n} ({nome}) deveria estar na vaga 11: {linha}");
    // todo "#k" da tela de escalação aponta para o nome certo do elenco
    for l in out2.lines().filter(|l| l.contains('#') && l.contains("força")) {
        let k: usize = l.split('#').nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap();
        let (_, nome_k) = squad.iter().find(|(i, _)| *i == k).unwrap();
        assert!(l.contains(&chave(nome_k)), "#{k} deveria ser {nome_k}: {l}");
    }
}

#[test]
fn financas_pelo_terminal_mostram_categorias_e_o_preco_do_ingresso_e_ajustavel() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), "1\nFinanças\n2\n1\n3\nn\n3\nn\n3\nn\n3\nn\n7\npreco 500\npreco abc\npreco\npreco 12,5\nfoo\nok\n0\n3\n");
    assert!(out.contains("Caixa: R$"), "{out}");
    assert!(out.contains("bilheteria") && out.contains("TV") && out.contains("patrocínio") && out.contains("salários") && out.contains("estrutura"));
    assert!(out.contains("Erro: preço fora do limite"), "preço absurdo recusado com os limites");
    assert!(out.contains("Erro: valor inválido") && out.contains("Erro: uso: preco"));
    assert!(out.contains("definido por você"), "o preço novo aparece como definido pelo usuário");
    assert!(out.contains("Comando desconhecido."));
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = mgr.load(&mgr.list_saves().unwrap()[0].career_id).unwrap();
    assert_eq!(count(&s.conn, "SELECT ticket_price_cents FROM clubs WHERE user_controlled=1"), 1250);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn contratos_e_virada_de_temporada_pelo_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let mut script = String::from("1\nContratos\n2\n1\n");
    for _ in 0..38 {
        script += "3\nn\n";
    }
    // mercado: contratos, vencendo, renovações (inválida, boa), rescisão cancelada, livres, contratação inválida
    script += "8\ncontratos\nvencendo\nrenovar 1\nrenovar 1 abc 2\nrenovar 1 800 9\nrenovar 1 800 2\nrenovar 2 1 2\nrescindir 3\nn\nlivres\nlivres ZAG\ncontratar 99 100 2\ncontratar 1 100\nfoo\nok\n";
    script += "9\nn\n";   // aviso de contratos vencendo: cancela
    script += "9\ns\n";   // confirma
    script += "8\nlivres\nok\n0\n3\n";
    let out = run(dir.path(), &script);
    assert!(out.contains("Contratos e mercado. Comandos:"), "{out}");
    assert!(out.contains("Sal./mês") && out.contains("Valor"));
    assert!(out.contains("ganha hoje o equivalente") && out.contains("pede cerca de"));
    assert!(out.contains("aceitou. Contrato assinado."), "renovação com salário alto é aceita");
    assert!(out.contains("recusou: pede pelo menos") || out.contains("quase aceita"), "renovação baixa não é aceita");
    assert!(out.contains("Erro: informe o salário mensal") && out.contains("Erro: o contrato vai de 1 a 5 anos"));
    assert!(out.contains("Cancelado."), "rescisão e virada podem ser canceladas");
    assert!(out.contains("Erro: liste os agentes livres antes") || out.contains("Erro: jogador inexistente"));
    assert!(out.contains("Atenção:") && out.contains("vencem agora"), "aviso antes de virar a temporada");
    assert!(out.contains("Temporada 2026 encerrada. Começa a temporada 2027."));
    assert!(out.contains("Contratos: a IA renovou"));
    assert!(out.contains("Saíram do seu clube (contrato vencido)"));
    // depois da virada há agentes livres para contratar
    assert!(out.rfind("Pede por mês").unwrap() > out.find("Temporada 2026 encerrada").unwrap());
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = mgr.load(&mgr.list_saves().unwrap()[0].career_id).unwrap();
    assert!(count(&s.conn, "SELECT COUNT(*) FROM players WHERE club_id IS NULL") > 0);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn busca_e_propostas_de_mercado_pelo_terminal_e_erros_nao_derrubam_o_jogo() {
    let dir = tempfile::tempdir().unwrap();
    // 1/1/2026 está dentro da janela de janeiro a março
    let out = run(dir.path(), "1\nMercado\n2\n1\n8\ncomprar 1 5 100 2\nbuscar\nbuscar CB 40 30\ncomprar 99 1 100 2\ncomprar 1\ncomprar 1 0,1 100 2\ncomprar 1 5000 800 2\ncomprar 1 5000 800 9\npropostas\naceitar 1\nrecusar x\nfoo\nok\n0\n3\n");
    assert!(out.contains("buscar [POS]") && out.contains("janela de transferências"), "{out}");
    assert!(out.contains("Pede (mi)"), "a busca lista os jogadores com o preço pedido");
    assert!(out.contains("Erro: faça uma busca antes"), "comprar sem busca válida");
    assert!(out.contains("Erro: informe a taxa em milhões"));
    assert!(out.contains("Recusada: o clube pede pelo menos"), "taxa irrisória é recusada");
    assert!(out.contains("Erro: saldo insuficiente") || out.contains("Erro: o elenco ficaria"), "sem dinheiro a compra não sai");
    assert!(out.contains("Erro: valores da proposta inválidos"), "anos fora de 1 a 5");
    assert!(out.contains("Nenhuma proposta pendente."));
    assert!(out.contains("Erro: liste as propostas antes") && out.contains("Erro: informe o nº da proposta"));
    assert!(out.contains("Comando desconhecido") || out.contains("Erro: comando desconhecido"));
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = mgr.load(&mgr.list_saves().unwrap()[0].career_id).unwrap();
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfers"), 0, "nenhuma compra aconteceu");
    assert!(audit(&s.conn).unwrap().is_ok());
}
