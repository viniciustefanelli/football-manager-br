# Football Manager BR

Jogo de gestão de futebol offline para macOS. Estado atual: **Fase 1 (fundação)**.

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
