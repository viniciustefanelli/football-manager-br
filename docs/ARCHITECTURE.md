# Football Manager BR: arquitetura (Fase 1, fundação)

## Decisão de stack

| Camada | Escolha | Por quê |
|---|---|---|
| Núcleo do jogo | **Rust** (`fm-core`) | Tipagem forte, sem GC, compila nativo para Apple Silicon, testável sem UI. |
| Banco | **SQLite** embutido (rusqlite, `bundled`) | Um arquivo por carreira, transações ACID, sem servidor, sem dependência do sistema. |
| App desktop | **Tauri** (Fase 3) | `.app` leve e nativo no macOS, usa o núcleo Rust direto. |
| Interface | **React + TypeScript** (Fase 3) | Telas de gestão são tabelas e formulários; ecossistema maduro. |

**Regra de ouro:** a interface nunca toca em tabelas. Ela chama comandos do núcleo (`Session`, `transfer`, `season`...), que validam e gravam em transação.
O crate `fm-core` não importa nada de UI, então tudo que ele faz é testado em CI sem abrir janela.

## Mapa de módulos

| Módulo pedido | Onde está | Estado |
|---|---|---|
| Database | `fm-core/src/db` (schema versionado, migrations) | Fase 1 pronto |
| SaveSystem | `fm-core/src/save` | Fase 1 pronto |
| (auditoria) | `fm-core/src/audit.rs`, `fingerprint.rs`, `fm-cli audit-all` | Fase 1 pronto |
| TransferSystem | `fm-core/src/transfer.rs` (compra, venda a agente livre, rescisão, renovação) | Núcleo atômico pronto; negociação e propostas na Fase 4 |
| CompetitionSystem | `fm-core/src/competition.rs`, `season.rs` (pontos corridos, classificação, virada de ano) | Base pronta; copas, grupos, promoção/rebaixamento depois |
| FinanceSystem | `ledger` + saldo conferido pela auditoria | Base pronta |
| PlayerSystem / ClubSystem | tabelas `players`, `clubs`, `contracts` | Campos mínimos; atributos completos na Fase 2 (via migration v3) |
| MatchEngine, TacticalSystem, ProgressionSystem | pendentes | Fase 3 e 4 (hoje só existe um *placeholder* de resultado nos testes) |
| DataImporter | `fm-import` (leitor Java, decodificador Brasfoot, estimador, importação transacional) | Fase 2 iniciada: Brasfoot, 1ª divisão de um país. Ver [DATA_METHODOLOGY.md](DATA_METHODOLOGY.md) |
| UI | pendente | Fase 3 |

## Modelo de dados e IDs

- Todo ID é UUID v4 tipado (`PlayerId`, `ClubId`...), então não dá para passar um ID de clube onde se espera um de jogador. Nome nunca identifica nada.
- Um jogador tem **no máximo um contrato ativo**, garantido pelo próprio banco (índice único parcial), e `players.club_id` precisa bater com o contrato ativo (a auditoria confere).
- **Classificação nunca é armazenada**: é calculada das partidas, então não existe como divergir delas.
- Saldo do clube = saldo inicial + soma do livro-caixa (`ledger`). A auditoria recalcula e compara.
- Cada jogador e clube tem `data_source`, `data_quality` (`official | estimated | synthetic | unknown`) e `last_updated`.

## Sistema de save

Uma pasta por carreira (nome = `CareerId`):

```
career.sqlite            save confirmado (só muda por rename atômico)
backups/career.1..3      backups rotativos (1 = mais recente)
backups/pre-migration-vN cópia antes de migrar
backups/corrupt-*        save corrompido em quarentena (nunca apagado)
work.sqlite              cópia de trabalho da sessão (descartável)
tmp/                     rascunhos (limpos no próximo load)
manifest.json            informativo
```

**Salvar:** `VACUUM INTO tmp` → audita o snapshot → compara a impressão digital (SHA-256 de todas as linhas) com o estado em memória → `fsync` → rotaciona backups (só promove o save atual se ele estiver íntegro) → `rename` atômico → `fsync` da pasta.
Em qualquer falha antes do `rename`, `career.sqlite` continua byte a byte igual.

**Carregar:** copia o candidato para `tmp`, roda `integrity_check`, migra, audita e confere o `career_id`. Ordem de candidatos: principal, backup 1, 2, 3. Se o principal falhar, ele vai para quarentena e é regravado a partir do backup válido.
Exceção: save de versão **mais nova** que o jogo é recusado sem fallback (não se troca progresso real por backup antigo).

**Autosave:** `Session::autosave()` roda o mesmo pipeline e recusa salvar com transação aberta. A camada de jogo deve chamá-lo após cada rodada, após cada transferência concluída e na virada de temporada.

**Limitação consciente:** alterações feitas depois do último save/autosave se perdem se o app cair, por design (a cópia de trabalho é descartada no load para nunca misturar estados). Autosave frequente reduz a janela.

## Matriz de falhas testadas

| Cenário | Resultado garantido | Teste |
|---|---|---|
| Processo morto (`abort`) em 5 pontos da gravação | Reabre no estado antigo ou no novo, nunca num meio-termo, auditoria ok | `fm-cli/tests/process.rs`, `crash_and_corruption.rs` |
| Bytes corrompidos, arquivo truncado ou removido | Recupera do backup, corrompido vai para quarentena | `crash_and_corruption.rs` |
| Corrupção lógica (SQLite válido, regra quebrada) | Detectada pela auditoria, usa backup | idem |
| Estado inválido em memória | `save()` recusa e o save anterior fica intacto | idem |
| Todos os arquivos corrompidos | Erro claro, nada apagado | idem |
| Transferência falha no meio | Rollback completo, zero rastro | `transfers.rs` |
| Save de schema antigo | Migra, preserva IDs e dados, guarda cópia pré-migração | `migrations.rs` |
| Save de schema novo | Recusa sem tocar em nada | idem |
| 100 e 500 ciclos de save/load com transferências | Estado idêntico, IDs imutáveis | `persistence.rs` |
| 10 e 20 temporadas com app reaberto a cada uma | Sem jogador sumindo/duplicando, calendário íntegro, classificação fecha | `seasons.rs` |
| Importar arquivo adulterado | Recusado, sem lixo no disco | `save_management.rs` |

Os testes foram validados também por **sabotagem**: remover a auditoria do save, promover save corrompido a backup e quebrar a atomicidade da transferência fazem testes falharem.

## Dados reais (Fase 2, em andamento)

Primeira importação real feita a partir do Brasfoot do usuário (uso pessoal, nada versionado): 20 clubes da Série A, 659 jogadores, com origem, estimativas e procedência registradas. Os testes continuam usando dados **sintéticos** gerados em memória.
Antes de importar, preciso levantar fontes e conferir licença uma a uma. Hipóteses a verificar, sem assumir nada ainda:
- Wikidata (CC0) para clubes, estádios, cidades, jogadores com datas de nascimento e nacionalidade.
- Sites como Transfermarkt e bases de jogos comerciais (FIFA/EA, FM) têm termos que normalmente proíbem uso/raspagem; não serão usados sem licença explícita.
- Atributos (finalização, passe etc.) não existem como dado aberto: serão **estimados** por metodologia documentada, marcados `estimated`.

## Riscos abertos

1. **Disponibilidade de dados abertos de elencos**: é o maior risco do projeto; pode limitar a base inicial.
2. **Build do `.app`**: foi feito só em Linux x86_64. O código é portável, mas a compilação em Apple Silicon e o empacotamento Tauri precisam ser validados num Mac (o CI em `macos-14` já está configurado).
3. **Dois processos no mesmo save**: não há trava de arquivo ainda. Tauri roda uma instância; adicionar lock antes da Fase 3.
4. **Autosave em carreiras grandes** (50 países): `VACUUM INTO` copia o banco inteiro; medir na Fase 5 e, se preciso, usar snapshots incrementais.
