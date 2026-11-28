//! fm-core: núcleo do Football Manager BR.
//!
//! Este crate NÃO conhece interface gráfica. Toda regra crítica (banco, saves,
//! transferências, calendário, auditoria) vive aqui e é testável sem UI.

pub mod audit;
pub mod competition;
pub mod contracts;
pub mod date;
pub mod db;
pub mod engine;
pub mod error;
pub mod finance;
pub mod fingerprint;
pub mod ids;
pub mod market;
pub mod matchday;
pub mod rng;
pub mod valuation;
pub mod save;
pub mod season;
pub mod seed;
pub mod transfer;

pub use error::{FmError, Result};
