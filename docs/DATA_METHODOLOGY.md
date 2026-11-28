# Metodologia de dados (Fase 2)

## Fonte e licença

Única fonte importada até agora: os arquivos do **Brasfoot instalado no Mac do usuário** (`teams/*.ban`, `conf_ligas_nacionais/*.cfg`), para **uso pessoal**.
São conteúdo de terceiros: **nada disso é versionado** (`.gitignore` bloqueia `*.ban`, `*.cfg`, `*.sav`) e os testes usam arquivos sintéticos gerados em memória.
Todo registro importado grava `data_source='brasfoot-local'` e uma linha em `external_refs` com o **registro bruto original** (JSON), para reprocessar sem reler os arquivos.

## Formato dos arquivos

Java Object Serialization (protocolo 5), sem criptografia. O leitor (`fm-import/src/javaser.rs`) foi escrito do zero, trata a entrada como não confiável (limites de profundidade e de alocação, recusa referência circular, nunca executa nada) e foi validado contra uma biblioteca independente (Python `javaobj`) nos **4.694 arquivos reais: 1.388.608 campos, 0 divergências**.
Os nomes de campo são ofuscados; o significado foi deduzido comparando com o editor de saves do usuário:

| Campo | Significado | Evidência |
|---|---|---|
| time `c` | Nível | 22 de 22 |
| time `n` | Reputação (0 municipal ... 5 mundial) | 20 de 20 |
| time `g` | capacidade do estádio | confere (Cartagonova 15.105) |
| jogador `e` | posição: 0 goleiro, 1 lateral, 2 zagueiro, 3 meia, 4 atacante | 76 de 76 |
| jogador `i` | **lado em campo** (não é o pé) | 32 de 32 |
| jogador `g`, `h` | características 1 e 2 (0 a 13) | amostra |
| jogador `hash` | Potencial 0 a 10 | 188 de 190 (Gerson: 9 no arquivo e 10 no editor; Corinthians: valores fora da escala, ver Lacunas) |
| jogador `b` | estrela local | 4 de 4 |
| jogador `f` | marca jogadores de destaque (~+9 de força) | padrão em 3 times |
| jogador `j` | estrela mundial (inferido, 4 casos em 110 mil) | sem amostra |
| time `o`, `b`(estado), jogador `tid` | desconhecidos / inferidos, preservados no registro bruto | |

## Divisões

O Brasfoot não guarda a divisão no arquivo do time. Regra adotada: dentro de cada país, ordenar por **nível** e preencher as divisões na ordem, com os tamanhos do `.cfg`.
Validação: no Brasil, os 20 maiores níveis são **exatamente** a Série A do save do usuário (20 de 20) e o Ituano (48º) aparece na Série C. Só a Série A foi testada de ponta a ponta; B, C e D são inferência. Empates de nível na fronteira geram aviso e desempate por nome.

## O que é ESTIMADO (`data_quality='estimated'`, `ability_method='brasfoot-estimate-v3'`)

O arquivo de time **não contém a força do jogador** (nem salário, contrato, valor de mercado, pé, altura, cidade, data de nascimento).

| Dado | Método | Qualidade |
|---|---|---|
| Habilidade | `9,85 + 1,79 x nível` + bônus (+8,4 destaque `f`; +9,7 estrela; +15,8 os dois, **só 4 amostras**) + dispersão estável de ±2,5 | Calibrada em **190 jogadores de 8 times** (níveis 16, 16, 18, 19, 19, 20, 20, 24). Erro RMSE **1,74** na amostra e **2,12 deixando um time de fora** (o número realista; pior caso Bayern, nível 24, 3,0). O v1 (3 times) previu 5 times que nunca tinha visto com RMSE 1,66, e o v2 previu 14 goleiros de clubes de nível 20 a 24 (Real Madrid, Barcelona, PSG, Liverpool...) com RMSE 2,09. Fora dos níveis 16 a 24 é **extrapolação** e vem sinalizada (`ability_extrapolated`) |
| Potencial | habilidade + `potencial_Brasfoot x (30 - idade) / 6` | arbitrário, só respeita: nunca abaixo da habilidade, cai com a idade |
| Salário | `-1,71 + 2,27 x força + 58,71 x estrela - 6,96 x goleiro` (mil reais **por mês**, anual = 12x), piso de 20 mil | Calibrado em **50 jogadores do Cruzeiro e do Chapecoense** (força 38 a 65): RMSE 3,6 mil na amostra e 3,7 mil deixando um time de fora. O bônus de estrela vem de 4 jogadores. **Só vale para clubes brasileiros**: em força igual, clubes europeus grandes pagam até ~40 mil a mais (Barcelona 165 mil contra ~125 mil no Brasil em força 57) e o nível do time não explica; parece efeito de liga ou país. Suposição não verificada: o valor exibido pelo jogo é mensal |
| Caixa inicial | **Regra definida pelo usuário**: R$ 15 milhões para clubes com nível acima da mediana da liga importada, R$ 10 milhões para os demais (Série A BR: 8 clubes com 15 mi, 12 com 10 mi). Valores configuráveis (`--balance-high`, `--balance-low`); o corte na mediana foi escolha minha, o usuário não o especificou | Não é estimativa a partir de dado: é decisão de design. Registrada no relatório e no bruto de cada clube |
| Valor de mercado | `ln(V em mi) = -2,479 + 0,0884 x força + 0,0340 x anos abaixo de 27 - 0,03 x anos acima de 29` | Ajustado em **64 jogadores** (Cruzeiro, Chapecoense, 14 goleiros de elite): RMSE em log 0,213 (~24%), teste mede o erro. A **queda após os 29 anos é suposição** (a amostra não a identifica). Subestima goleiros de clubes gigantes (Courtois: 50 mi observado, ~32 previsto) |
| Reputação (0 a 100) | `10 x reputação_Brasfoot + 2 x nível` | arbitrário |
| Data de nascimento | ano = temporada - idade; mês e dia estáveis por hash | só o ano é informativo |
| Fim de contrato | 1 a 3 anos, estável por hash | arbitrário |
| Posição | 5 grupos do Brasfoot para 10 posições (meia vira CM, atacante vira ST) | grosseiro |

Os valores calibrados ficam em `crates/fm-import/src/estimate.rs`, com testes que **medem o erro contra as observações**. Para recalibrar: acrescentar observações, mudar as constantes e subir `METHOD` para `v2`. O bruto em `external_refs` permite recalcular.

## Lacunas conhecidas

- Pé dominante: **desconhecido** (nulo). O "lado" do Brasfoot não é pé.
- Nomes de países: só os comprovados contra o editor (20 códigos). Os demais aparecem como `Brasfoot:<código>` (ex.: ING, ITA, POR, URU na Série A).
- Idade dos dados varia por arquivo: times grandes parecem de 2025/26, mas alguns arquivos são antigos (o Cartagena tem o Rubén Castro com 39 anos, época 2020/21). Não há data de referência no arquivo.
- Qualidade: 95 jogadores com idade fora de 15 a 45 e 1 nome vazio em 110.241 (são **pulados e listados** no relatório); 2 times marcados inválidos pelo próprio Brasfoot.
- **Defeito no arquivo do Corinthians**: 30 de 34 jogadores com Potencial de 67 a 89, fora da escala 0 a 10 (o editor do usuário mostra os mesmos valores, então não é erro de leitura). O importador **ignora** o valor, usa o neutro 5 e avisa no relatório (`invalid_potential`); nunca limita a 10 em silêncio. Outros 4 casos isolados no restante da base.
- O jogo tem um "Procurar jogador" que lista a base inteira (110.204 jogadores) com força, salário e valor. Os `.ban` têm 110.241; a diferença de 37 não está explicada (7 têm idade abaixo de 16 e 1 tem nome vazio).
- A folha salarial anual estimada dos clubes da Série A (R$ 32 a 46 milhões se o salário for mensal) é maior que o caixa inicial (10 a 15 milhões): fecha com as receitas da Fase 4 (parâmetros de projeto, ver `docs/FINANCE.md`). O usuário confirmou que o salário exibido é mensal.
- O contrato real (data de fim), o valor de mercado e o pé continuam sem fonte: só existem no `.sav`.
