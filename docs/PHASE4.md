# Fase 4: dinheiro, contratos e mercado

**Estado:** finanças, contratos, mercado e terminal feitos (detalhes, calibração e limitações em `docs/FINANCE.md`). Empréstimos ficaram de fora. Falta a Fase 4b (evolução, aposentadoria, base, moral).

Ordem escolhida (a economia vem antes, porque o mercado só faz sentido com dinheiro de verdade):

1. **Finanças**: receitas (bilheteria com preço de ingresso ajustável, patrocínio, TV, premiação por posição), despesas
   (folha salarial por rodada, estrutura), fluxo de caixa por categoria, tudo no livro-caixa já auditado.
2. **Contratos e agentes livres**: vencimento, renovação negociada, rescisão, clubes da IA renovando ou liberando.
3. **Mercado**: propostas de compra, venda e empréstimo com resposta da IA, propostas recebidas, janelas de transferência,
   mercado entre clubes da IA, elenco mínimo e máximo.
4. **Terminal**: telas de finanças e mercado.
5. (Fase 4b, depois) Evolução dos jogadores, treino, moral, eventos.

## Princípios

- Dinheiro só se move por lançamentos no livro-caixa; `saldo = caixa inicial + soma dos lançamentos` é conferido pela auditoria.
- Cada rodada grava os resultados **e** o financeiro na mesma transação.
- Nenhum valor de receita vem de dado real: são parâmetros de projeto, calibrados para que a liga seja sustentável e
  desigual (clubes grandes lucram, pequenos apertam). A calibração e o teste de sustentabilidade ficam em `docs/FINANCE.md`.
- Salário no Brasfoot é **mensal** (confirmado pelo usuário); o contrato guarda o valor anual (12x).

## Riscos

| Risco | Tratamento |
|---|---|
| Economia que quebra todos os clubes ou enriquece todos em poucas temporadas | Teste de 10 temporadas da Série A real: distribuição do saldo, nenhum colapso em massa |
| Dinheiro criado ou perdido por bug | Auditoria do livro-caixa; testes de conservação nas transferências; sabotagens |
| IA que esvazia o próprio elenco | Elenco mínimo por posição imposto a todas as transações; mercado da IA repõe jogadores |
| Negociação "viciada" (explorável) | Resposta da IA depende de valor, necessidade do elenco, caixa e duração do contrato; testes de regras |
| Estado de negociação perdido ao salvar | Propostas pendentes são persistidas; teste de salvar e reabrir no meio de uma negociação |
