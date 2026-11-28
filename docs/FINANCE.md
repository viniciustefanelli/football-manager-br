# Finanças, contratos e mercado (Fase 4a)

Tudo aqui é **parâmetro de projeto**, não dado do Brasfoot. Só o salário e o valor de mercado foram ajustados a observações
(ver `DATA_METHODOLOGY.md`); receitas, premiação, regras de negociação e mercado da IA são decisões de design, calibradas
para a liga ser sustentável e desigual. Constantes em `crates/fm-core/src/finance.rs`, `valuation.rs`, `contracts.rs`, `market.rs`.

## Livro-caixa

`saldo = caixa inicial + soma dos lançamentos` (conferido pela auditoria). Categorias: `ticket`, `tv`, `sponsor`, `prize`,
`salary`, `ops`, `transfer_in`, `transfer_out`, `release_fee` (`loan_in`, `loan_out`, `bonus` reservadas; empréstimo não existe ainda).
O ID de cada lançamento deriva da operação, então refazer uma rodada reproduz os mesmos registros.

## Receitas e despesas por rodada

| Item | Regra |
|---|---|
| TV | `16 mi x (0,8 + 0,4 x rep) x 0,5^(divisão-1)` por ano, dividido pelas rodadas |
| Patrocínio | `13 mi x (0,5 + 1,2 x rep^1,5) x 0,6^(divisão-1)` por ano |
| Bilheteria | só o mandante: público x preço. Público = capacidade x ocupação(reputação, fase das últimas 5 partidas, adversário) x (preço/referência)^-1,3 |
| Preço do ingresso | referência `R$ 6 + 16 x rep`; o usuário muda entre 0,5x e 3x (`preco <valor>` ou `preco auto`). Elasticidade 1,3 > 1: existe um preço ótimo |
| Folha | soma dos contratos ativos, dividida pelas rodadas (salário mensal x 12 no contrato) |
| Estrutura | `2,5 mi + R$ 30 x lugares` por ano |
| Premiação | no fim da temporada, por posição (12 mi para o campeão até 0,5 mi para o último; 40% por divisão abaixo) |

(`rep` = reputação do clube / 100.)

## Contratos

- Renovação: o jogador pede `max(modelo de salário, 97% do atual)`, 10% menos se tem 34+ anos, 5% mais se tem até 21.
  Oferta >= pedido: aceita. Entre 85% e 100%: contraproposta. Abaixo de 85%: recusa.
- Rescisão: multa de 50% do salário restante; o jogador vira agente livre.
- Elenco: mínimo 18, máximo 40, pelo menos 2 goleiros, em toda transação (compra, venda, rescisão).
- Virada de temporada: o usuário perde quem não renovou. A IA renova os melhores (rank < 28 ou promessa até 23 anos, até 36 anos),
  mantém pelo menos 24 e 2 goleiros, e libera o excedente.

## Mercado

- Janelas: janeiro a março e julho a agosto (a temporada começa em 15/01, rodadas semanais). Agentes livres: a qualquer momento.
- Preço pedido pelo vendedor: valor de mercado x (1,15 a 1,35 conforme a importância do jogador no elenco dele).
  Taxa >= pedido: aceita; entre 85% e 100%: contraproposta de taxa; abaixo: recusa. Depois o jogador avalia o salário pelo mesmo critério.
  O vendedor não vende se o elenco dele ficaria abaixo do mínimo.
- Propostas recebidas: a IA faz propostas por jogadores do usuário (chance de 12% por rodada na janela, no máximo 3 pendentes, 14 dias de validade,
  taxa de 95% a 125% do pedido). Ficam na tabela `transfer_offers`, sobrevivem ao salvar e fechar, e caem se o jogador for vendido ou liberado.
- Rotina da IA (`market::tick`), dentro da transação da rodada, determinística (semente = carreira + data):
  1. agentes livres: o clube de elenco mais curto escolhe primeiro; meta de 26 jogadores e mínimo por grupo (3 goleiros, 7 defensores, 6 meias, 5 atacantes);
     só contrata se a folha cabe (<= 1,45 x TV+patrocínio) ou se o elenco está abaixo de 22;
  2. trocas entre clubes da IA na janela (6% por clube e rodada; jogador de rotação que melhora o time do comprador);
  3. clubes no vermelho vendem um jogador de rotação ao clube mais rico que couber.
  Cada tentativa roda num SAVEPOINT: violar uma regra desfaz só aquela tentativa.

## Calibração e o que foi medido

Teste `economia_da_serie_a_real_em_dez_temporadas` (Série A real, 20 clubes, 10 temporadas, sem usuário; só roda com os arquivos do Brasfoot):

- receita da liga ~ R$ 865 mi por temporada, estável;
- margem da liga nas 5 primeiras temporadas: -1,2%, 3,9%, 7,9%, 13,1%, 16,0% (média ~8%, na faixa pedida de 0 a 15%);
- liga desigual: Flamengo ~ +34%, Fluminense ~ +31%; Chapecoense e Bragantino com prejuízo; ninguém acima de 50%.

**Limitação conhecida (Fase 4b):** a partir da 6ª temporada a margem sobe (chega a ~28% na 10ª). O mundo ainda não se renova:
não há evolução, aposentadoria nem entrada de jovens, então todos envelhecem juntos, o pool de agentes livres seca, os elencos
encolhem de 31 para ~23 e a folha cai de R$ 754 mi para 535 mi, sem que a receita mude. O teste exige margem nas 5 primeiras
temporadas e elenco médio >= 22 nas 10. A solução é a Fase 4b (evolução, aposentadoria e base), não retocar receitas.

## Não implementado

Empréstimos, multa rescisória do jogador (cláusula), bônus, negociação com agente, transferências para o exterior (a base só tem a Série A).
