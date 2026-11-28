//! Pontos de falha para simular queda de energia / crash durante a gravação.
use crate::error::{FmError, Result};
use crate::save::SaveOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailPoint {
    AfterSnapshot,
    AfterVerify,
    AfterBackupRotate,
    BeforeRename,
    AfterRename,
}

impl FailPoint {
    pub fn name(self) -> &'static str {
        match self {
            FailPoint::AfterSnapshot => "after_snapshot",
            FailPoint::AfterVerify => "after_verify",
            FailPoint::AfterBackupRotate => "after_backup_rotate",
            FailPoint::BeforeRename => "before_rename",
            FailPoint::AfterRename => "after_rename",
        }
    }
}

impl SaveOptions {
    /// Gancho de teste. `FM_CRASH_AT=<ponto>` mata o processo de verdade (abort),
    /// sem rodar destrutores, como uma queda real. Em produção a variável não existe.
    pub(crate) fn hit(&self, fp: FailPoint) -> Result<()> {
        if std::env::var("FM_CRASH_AT").map(|v| v == fp.name()).unwrap_or(false) {
            std::process::abort();
        }
        if self.failpoint == Some(fp) {
            return Err(FmError::Simulated(fp.name().into()));
        }
        Ok(())
    }
}
