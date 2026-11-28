//! DataImporter: leitura de bases externas e carga no banco do jogo, sempre com origem registrada.
//!
//! Os dados de entrada são de terceiros e tratados como NÃO CONFIÁVEIS: limites de tamanho,
//! profundidade e validação de cada campo antes de tocar no banco.

pub mod brasfoot;
pub mod estimate;
pub mod import;
pub mod javaser;
#[doc(hidden)]
pub mod testutil;
