# Football Manager BR

Jogo de gestão de futebol offline para macOS. Estado atual: **Fase 3 (MVP jogável no terminal)**.

```bash
cargo test --release --workspace       # toda a suíte (inclui 500 ciclos de save/load)
cargo run -p fm-cli --release -- create ./saves "Teste" 1 20 25 42
cargo run -p fm-cli --release -- audit-all ./saves
```

Documentação: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Dados atuais são sintéticos.

## Importar o Brasfoot (uso pessoal)

```bash
cargo run -p fm-import --release -- new-career \
  --teams <pasta com os .ban> --cfg <pasta conf_ligas_nacionais> --saves ./saves --name "Brasileirão 2026"
```

Os dados do Brasfoot nunca entram no repositório. Metodologia e limites: [docs/DATA_METHODOLOGY.md](docs/DATA_METHODOLOGY.md).

## Jogar

```bash
cargo run -p fm-play --release                    # jogo no terminal
cargo run -p fm-play --release -- --saves ./saves # saves em outra pasta
```

No Mac (Apple Silicon) há um binário pronto: veja `dist/mac/LEIA-ME.txt` e o artefato `FootballManagerBR-mac-arm64`
gerado pelo CI. O motor de partidas, as táticas e a rodada estão descritos em [docs/PHASE3.md](docs/PHASE3.md).
