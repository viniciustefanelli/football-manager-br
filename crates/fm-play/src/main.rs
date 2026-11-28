use std::io::{stdin, stdout};
use std::path::PathBuf;

fn default_saves() -> PathBuf {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/FootballManagerBR/saves")
    } else {
        home.join(".local/share/football-manager-br/saves")
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root = default_saves();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--saves" => root = PathBuf::from(args.next().unwrap_or_default()),
            "--ajuda" | "-h" | "--help" => {
                println!("uso: fm-play [--saves <pasta dos saves>]\nSaves em: {}", default_saves().display());
                return;
            }
            outro => {
                eprintln!("argumento desconhecido: {outro}");
                std::process::exit(2);
            }
        }
    }
    let mut game = match fm_play::Game::new(stdin().lock(), stdout().lock(), root) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("erro ao iniciar: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = game.run() {
        eprintln!("erro: {e}");
        std::process::exit(1);
    }
}
