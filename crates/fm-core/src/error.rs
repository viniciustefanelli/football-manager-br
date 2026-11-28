use thiserror::Error;

#[derive(Debug, Error)]
pub enum FmError {
    #[error("erro de banco de dados: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("erro de E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("regra de negócio violada: {0}")]
    Rule(String),
    #[error("integridade violada: {0}")]
    Integrity(String),
    #[error("save inválido: {0}")]
    InvalidSave(String),
    #[error("falha simulada em '{0}'")]
    Simulated(String),
    #[error("o save usa schema v{found}, mas esta versão do jogo só suporta até v{supported}")]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("erro de serialização: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, FmError>;
