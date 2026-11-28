# Fase 3: MVP jogável (escalação, táticas, motor de partidas)

## Escopo desta fase

1. **Motor de partidas** (`fm-core/src/engine`): simulação minuto a minuto, determinística pela semente, independente do banco e da interface. Gols, assistências, finalizações, no alvo, posse, faltas, cartões, escanteios, lesões, substituições, nota de cada jogador.
2. **Táticas** (6 eixos, de -2 a +2): mentalidade, pressão, linha defensiva, ritmo, jogo pelos lados x pelo meio, contra-ataque x posse. Cada eixo tem efeito mensurável e testado.
3. **Formações e escalação**: 7 formações, escalação automática ótima, validação da escalação manual, banco de reservas.
4. **Persistência** (migration v4): escalação e tática por clube, estado dos jogadores (forma física, lesão, suspensão, amarelos), eventos e estatísticas de cada partida.
5. **Rodada** (`matchday`): joga todas as partidas da data, atômica (ou grava a rodada inteira ou nada), com semente derivada da partida (reproduzível).
6. **Jogo jogável no terminal** (`fm-play`): escolher clube, ver elenco, escalar, jogar rodadas, ver tabela e artilharia, salvar e continuar, virar temporada.

## Fora do escopo (declarado, não escondido)

- **Moral, entrosamento, capitão, evolução e treino**: Fase 4. Não existe coluna ou opção "decorativa" para eles agora.
- **Pênaltis e bola parada**: o motor não simula; é simplificação conhecida.
- **Interface gráfica Tauri/React**: o ambiente de desenvolvimento é Linux e não consegue empacotar nem rodar o app do Mac. O terminal usa a mesma API que a interface vai usar. A interface entra depois, validada num Mac (o CI já compila em `macos-14`).
- **Posições finas**: o Brasfoot só informa 5 grupos (goleiro, lateral, zagueiro, meia, atacante). Volante, meia ofensivo e pontas viram meia e atacante com penalidade pequena de adaptação.

## Arquitetura

`engine` não conhece o banco: recebe `TeamSetup` (formação, 11 titulares, banco, tática) e devolve `MatchOutcome`. `matchday` faz a ponte: lê elencos e estado, simula tudo em memória e só depois abre **uma** transação para gravar. Assim a escolha do usuário no intervalo (callback) nunca segura trava de escrita no banco.
A semente de cada partida é `sha256(career_id | match_id)`: reabrir o save antes de uma rodada dá o mesmo resultado, e mudar a escalação muda o resultado.

## Riscos e como serão tratados

| Risco | Tratamento |
|---|---|
| Motor com resultados irreais (placares, empates, zebras) | Testes estatísticos de 10 mil partidas com faixas de aceitação |
| Tática decorativa (opção sem efeito) | Um teste por eixo, medindo o efeito direcional com margem estatística |
| Corrupção da carreira ao gravar a rodada | Gravação atômica; auditoria nova (gols da partida = eventos de gol); testes de queda no meio |
| Jogador indisponível escalado | Validação na escalação e na rodada (lesionado, suspenso, de outro clube, repetido) |
| Escala do Brasfoot (força 38 a 65) comprimida demais | Calibração do expoente e dos ganhos com simulação; documentada |

## Resultado (medido)

**Motor, entre times iguais (6.000 partidas):** 2,7 gols por jogo; mandante 46%, empate 26%, visitante 28%;
12 finalizações e 5 no alvo por time; 2,2 amarelos por time; 0,22 expulsões e 0,26 lesões por jogo; 4,7 substituições por time.
**Diferença de força:** com 12 pontos o favorito vence ~73% em casa e ~53% fora; o azarão ainda leva ~10%.

**Série A real importada, 12 temporadas completas (4.560 jogos):** 2,78 gols por jogo; 48,9% / 24,2% / 26,9%;
7 campeões diferentes (campeão entre 68 e 81 pontos, lanterna entre 26 e 37); correlação nível x classificação final 0,84.

**Táticas (cada uma com efeito medido e testado):** mentalidade ofensiva cria chances para os dois lados; pressão alta
gera +2,9 faltas, +0,9 amarelo e -7,6 de fôlego; ritmo acelerado aumenta o volume de jogo e o desgaste; linha alta reduz
as finalizações do adversário; contra-ataque rende mais contra linha alta; jogo pelos lados x pelo meio depende de onde o
adversário é mais fraco; forma física a 60% derruba as vitórias de 46% para 38%.

**Garantias testadas:** placar = eventos de gol = gols dos jogadores em 3.000 partidas aleatórias; ninguém joga depois de expulso,
lesionado ou substituído; no máximo 5 substituições; rodada gravada de forma atômica; reabrir o save na rodada 5 e jogar
as rodadas 6 a 10 reproduz exatamente o mesmo estado; 5 sabotagens deliberadas no código foram pegas pelos testes.

## Limitações conhecidas (honestas)

- Receitas, mercado de transferências, evolução, moral, entrosamento e capitão: Fase 4.
- Pênaltis e bola parada não são simulados.
- Os parâmetros do motor (expoentes, vantagem de casa, ganhos das táticas) foram calibrados para dar números de futebol
  plausíveis; não vêm de dados reais de jogos. O efeito de cada tática é projeto, com direção testada, não medida em campo.
- Binário do Mac compilado em Linux; ainda não aberto num Mac real.
