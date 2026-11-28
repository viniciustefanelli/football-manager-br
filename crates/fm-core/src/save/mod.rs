//! SaveSystem.
//!
//! Layout em disco, uma pasta por carreira (nome da pasta = CareerId, permanente):
//!   <root>/<career_id>/career.sqlite          save confirmado (só é trocado por rename atômico)
//!   <root>/<career_id>/backups/career.N.sqlite backups rotativos (1 = mais recente)
//!   <root>/<career_id>/backups/pre-migration-vN.sqlite  cópia antes de migrar
//!   <root>/<career_id>/backups/corrupt-*.sqlite         save corrompido posto em quarentena
//!   <root>/<career_id>/work.sqlite            cópia de trabalho da sessão (descartável)
//!   <root>/<career_id>/tmp/                   rascunhos (limpos ao carregar)
//!   <root>/<career_id>/manifest.json          metadados informativos
//!
//! INVARIANTE: `career.sqlite` só muda por `rename` de um snapshot já auditado.
mod failpoint;

pub use failpoint::FailPoint;

use crate::audit::audit;
use crate::db::migrations::{self, LATEST_VERSION};
use crate::db::{meta_get, meta_set, open_connection, open_read_only};
use crate::error::{FmError, Result};
use crate::fingerprint::fingerprint;
use crate::ids::CareerId;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct SaveOptions {
    pub backups_to_keep: usize,
    /// Somente testes: injeta uma falha em um ponto da gravação.
    pub failpoint: Option<FailPoint>,
}

impl Default for SaveOptions {
    fn default() -> Self {
        Self { backups_to_keep: 3, failpoint: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub career_id: String,
    pub name: String,
    pub saved_at_unix: u64,
    pub schema_version: i64,
    pub game_date: String,
    pub save_counter: u64,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct SaveSummary {
    pub career_id: String,
    pub name: Option<String>,
    pub manifest: Option<Manifest>,
}

#[derive(Debug, Clone)]
pub struct SaveReport {
    pub fingerprint: String,
    pub bytes: u64,
    pub backup_rotated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    pub loaded_from: PathBuf,
    /// true quando o save principal estava inválido e um backup foi usado.
    pub recovered_from_backup: bool,
    pub migrated_from: Option<i64>,
    /// Candidatos rejeitados e o motivo.
    pub rejected: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    FailIfExists,
    AsNewCopy,
}

#[derive(Debug, Clone)]
struct Slot {
    dir: PathBuf,
    primary: PathBuf,
    work: PathBuf,
    backups: PathBuf,
    tmp: PathBuf,
    manifest: PathBuf,
}

impl Slot {
    fn new(root: &Path, id: &CareerId) -> Self {
        let dir = root.join(id.as_str());
        Slot {
            primary: dir.join("career.sqlite"),
            work: dir.join("work.sqlite"),
            backups: dir.join("backups"),
            tmp: dir.join("tmp"),
            manifest: dir.join("manifest.json"),
            dir,
        }
    }
    fn backup_n(&self, n: usize) -> PathBuf {
        self.backups.join(format!("career.{n}.sqlite"))
    }
    fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.backups)?;
        fs::create_dir_all(&self.tmp)?;
        Ok(())
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn fsync_file(p: &Path) -> Result<()> {
    fs::File::open(p)?.sync_all()?;
    Ok(())
}

fn fsync_dir(p: &Path) {
    #[cfg(unix)]
    if let Ok(f) = fs::File::open(p) {
        let _ = f.sync_all();
    }
    #[cfg(not(unix))]
    let _ = p;
}

/// Copia para `<dst>.part`, sincroniza em disco e troca por rename atômico.
fn atomic_copy(src: &Path, dst: &Path) -> Result<()> {
    let part = dst.with_extension("part");
    fs::copy(src, &part)?;
    fsync_file(&part)?;
    fs::rename(&part, dst)?;
    if let Some(parent) = dst.parent() {
        fsync_dir(parent);
    }
    Ok(())
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(fs::read(p)?);
    Ok(format!("{:x}", h.finalize()))
}

/// Verificação estrutural rápida (usada antes de promover o save atual a backup).
fn structurally_sound(path: &Path) -> bool {
    let Ok(conn) = open_read_only(path) else { return false };
    conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .map(|s| s == "ok")
        .unwrap_or(false)
        && conn
            .prepare("PRAGMA foreign_key_check")
            .and_then(|mut s| s.query([]).and_then(|mut r| r.next().map(|x| x.is_none())))
            .unwrap_or(false)
}

/// Copia `src` para `staging`, abre, migra e audita. Nunca toca em `src`.
/// Devolve a conexão de trabalho e a versão original do schema.
fn stage_and_validate(src: &Path, staging: &Path, expected: Option<&CareerId>) -> Result<(Connection, i64)> {
    if staging.exists() {
        fs::remove_file(staging)?;
    }
    fs::copy(src, staging)?;
    let mut conn = open_connection(staging)
        .map_err(|e| FmError::InvalidSave(format!("não abre: {e}")))?;
    let ic: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| FmError::InvalidSave(format!("integrity_check falhou: {e}")))?;
    if ic != "ok" {
        return Err(FmError::InvalidSave(format!("integrity_check: {ic}")));
    }
    let from = migrations::current_version(&conn)?;
    if from == 0 {
        return Err(FmError::InvalidSave("banco sem versão de schema".into()));
    }
    migrations::migrate(&mut conn)?; // SchemaTooNew é propagado como está
    audit(&conn)?.into_result().map_err(|e| FmError::InvalidSave(e.to_string()))?;
    if let Some(id) = expected {
        let found = meta_get(&conn, "career_id")?;
        if found.as_deref() != Some(id.as_str()) {
            return Err(FmError::InvalidSave(format!("career_id do arquivo ({found:?}) difere da pasta ({id})")));
        }
    }
    Ok((conn, from))
}

pub struct SaveManager {
    root: PathBuf,
    opts: SaveOptions,
}

impl SaveManager {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        Self::with_options(root, SaveOptions::default())
    }

    pub fn with_options(root: impl Into<PathBuf>, opts: SaveOptions) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root, opts })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Cria uma carreira nova. Se QUALQUER etapa falhar, nada fica no disco.
    pub fn create_career(
        &self,
        name: &str,
        build: impl FnOnce(&mut Connection) -> Result<()>,
    ) -> Result<Session> {
        let id = CareerId::new();
        let slot = Slot::new(&self.root, &id);
        slot.ensure_dirs()?;
        let attempt = (|| -> Result<Session> {
            let mut conn = open_connection(&slot.work)?;
            migrations::migrate(&mut conn)?;
            crate::seed::init_career_meta(&conn, &id, name)?;
            build(&mut conn)?;
            let mut s = Session { conn, slot: slot.clone(), opts: self.opts.clone(), career_id: id.clone() };
            s.save()?;
            Ok(s)
        })();
        if attempt.is_err() {
            let _ = fs::remove_dir_all(&slot.dir);
        }
        attempt
    }

    pub fn load(&self, career_id: &str) -> Result<(Session, LoadReport)> {
        let id = CareerId::parse(career_id)?; // impede path traversal
        let slot = Slot::new(&self.root, &id);
        if !slot.dir.is_dir() {
            return Err(FmError::InvalidSave(format!("carreira {id} não existe")));
        }
        slot.ensure_dirs()?;
        // Recuperação após falha: rascunhos e cópia de trabalho de sessões interrompidas são descartados.
        for entry in fs::read_dir(&slot.tmp)? {
            let _ = fs::remove_file(entry?.path());
        }
        let _ = fs::remove_file(&slot.work);

        let mut candidates = vec![slot.primary.clone()];
        for n in 1..=self.opts.backups_to_keep {
            candidates.push(slot.backup_n(n));
        }
        let mut report = LoadReport::default();
        let staging = slot.tmp.join("staging.sqlite");

        for (idx, cand) in candidates.iter().enumerate() {
            if !cand.exists() {
                continue;
            }
            match stage_and_validate(cand, &staging, Some(&id)) {
                Ok((conn, from_version)) => {
                    drop(conn);
                    if from_version < LATEST_VERSION && idx == 0 {
                        let keep = slot.backups.join(format!("pre-migration-v{from_version}.sqlite"));
                        atomic_copy(cand, &keep)?;
                    }
                    if from_version < LATEST_VERSION {
                        report.migrated_from = Some(from_version);
                    }
                    fs::rename(&staging, &slot.work)?;
                    let conn = open_connection(&slot.work)?;
                    report.loaded_from = cand.clone();
                    report.recovered_from_backup = idx > 0;
                    let mut session = Session { conn, slot: slot.clone(), opts: self.opts.clone(), career_id: id };
                    if idx > 0 || report.migrated_from.is_some() {
                        if idx > 0 && slot.primary.exists() {
                            let q = slot.backups.join(format!("corrupt-{}.sqlite", now_unix()));
                            let _ = fs::rename(&slot.primary, q);
                        }
                        session.save()?; // regrava o save principal já íntegro e na versão atual
                    }
                    return Ok((session, report));
                }
                // Um save de versão MAIS NOVA é válido, só não é compreendido: nunca se faz fallback
                // para backup antigo (isso sobrescreveria progresso real).
                Err(e @ FmError::SchemaTooNew { .. }) => return Err(e),
                Err(e) => {
                    log::warn!("candidato {} rejeitado: {e}", cand.display());
                    report.rejected.push(format!("{}: {e}", cand.display()));
                }
            }
        }
        let _ = fs::remove_file(&staging);
        Err(FmError::InvalidSave(format!(
            "nenhum save válido para {id}. Rejeitados: {}",
            if report.rejected.is_empty() { "nenhum arquivo encontrado".into() } else { report.rejected.join(" | ") }
        )))
    }

    pub fn list_saves(&self) -> Result<Vec<SaveSummary>> {
        let mut out = vec![];
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().to_string();
            if CareerId::parse(&name).is_err() || !e.path().is_dir() {
                continue;
            }
            let manifest: Option<Manifest> = fs::read(e.path().join("manifest.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            out.push(SaveSummary { career_id: name, name: manifest.as_ref().map(|m| m.name.clone()), manifest });
        }
        out.sort_by(|a, b| a.career_id.cmp(&b.career_id));
        Ok(out)
    }

    /// Exclui a carreira. Renomeia antes de apagar, para nunca deixar uma pasta pela metade.
    pub fn delete_career(&self, career_id: &str) -> Result<()> {
        let id = CareerId::parse(career_id)?;
        let slot = Slot::new(&self.root, &id);
        if !slot.dir.is_dir() {
            return Err(FmError::InvalidSave(format!("carreira {id} não existe")));
        }
        let trash = self.root.join(format!(".trash-{}", CareerId::new()));
        fs::rename(&slot.dir, &trash)?;
        fs::remove_dir_all(&trash)?;
        Ok(())
    }

    /// Exporta o save CONFIRMADO (já validado) para um arquivo + checksum `.sha256`.
    pub fn export_career(&self, career_id: &str, dest: &Path) -> Result<()> {
        let id = CareerId::parse(career_id)?;
        let slot = Slot::new(&self.root, &id);
        slot.ensure_dirs()?;
        let staging = slot.tmp.join("export-check.sqlite");
        let (conn, _) = stage_and_validate(&slot.primary, &staging, Some(&id))?;
        drop(conn);
        let _ = fs::remove_file(&staging);
        atomic_copy(&slot.primary, dest)?;
        fs::write(sidecar(dest), format!("{}\n", sha256_file(dest)?))?;
        Ok(())
    }

    /// Importa uma carreira exportada. Valida checksum, schema, integridade e IDs antes de aceitar.
    pub fn import_career(&self, src: &Path, mode: ImportMode) -> Result<CareerId> {
        if let Ok(expected) = fs::read_to_string(sidecar(src)) {
            if expected.trim() != sha256_file(src)? {
                return Err(FmError::InvalidSave("checksum do arquivo importado não confere".into()));
            }
        }
        let stage_dir = self.root.join(format!(".import-{}", CareerId::new()));
        fs::create_dir_all(&stage_dir)?;
        let result = (|| -> Result<CareerId> {
            let (conn, _) = stage_and_validate(src, &stage_dir.join("stage.sqlite"), None)?;
            let original = CareerId::parse(&meta_get(&conn, "career_id")?.unwrap_or_default())?;
            let exists = Slot::new(&self.root, &original).dir.exists();
            let final_id = match (exists, mode) {
                (true, ImportMode::FailIfExists) => {
                    return Err(FmError::Rule(format!("a carreira {original} já existe; use ImportMode::AsNewCopy")))
                }
                (true, ImportMode::AsNewCopy) => {
                    let n = CareerId::new();
                    meta_set(&conn, "career_id", n.as_str())?;
                    let name = meta_get(&conn, "career_name")?.unwrap_or_default();
                    meta_set(&conn, "career_name", &format!("{name} (cópia)"))?;
                    n
                }
                (false, _) => original,
            };
            let slot = Slot::new(&self.root, &final_id);
            slot.ensure_dirs()?;
            drop(conn);
            fs::rename(stage_dir.join("stage.sqlite"), &slot.work)?;
            let conn = open_connection(&slot.work)?;
            let mut s = Session { conn, slot: slot.clone(), opts: self.opts.clone(), career_id: final_id.clone() };
            if let Err(e) = s.save() {
                let _ = fs::remove_dir_all(&slot.dir);
                return Err(e);
            }
            Ok(final_id)
        })();
        let _ = fs::remove_dir_all(&stage_dir);
        result
    }
}

fn sidecar(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".sha256");
    PathBuf::from(s)
}

/// Sessão de jogo aberta. A UI só enxerga o jogo através da sessão.
pub struct Session {
    pub conn: Connection,
    slot: Slot,
    opts: SaveOptions,
    career_id: CareerId,
}

impl Session {
    pub fn career_id(&self) -> &CareerId {
        &self.career_id
    }

    /// Salvar = snapshot → auditoria → fsync → backup rotativo → rename atômico.
    /// Se qualquer etapa falhar, o save anterior permanece intacto.
    pub fn save(&mut self) -> Result<SaveReport> {
        if !self.conn.is_autocommit() {
            return Err(FmError::Rule("não é possível salvar no meio de uma transação".into()));
        }
        self.slot.ensure_dirs()?;
        let tmp = self.slot.tmp.join(format!("career-{}.sqlite", CareerId::new()));
        let result = self.save_inner(&tmp);
        match &result {
            // Falha simulada imita queda de energia: não limpa nada (o load deve se recuperar).
            Err(FmError::Simulated(_)) => {}
            Err(_) => {
                let _ = fs::remove_file(&tmp);
            }
            Ok(_) => {}
        }
        result
    }

    fn save_inner(&mut self, tmp: &Path) -> Result<SaveReport> {
        let o = &self.opts;
        let work_fp = fingerprint(&self.conn)?;
        self.conn.execute("VACUUM INTO ?1", [tmp.to_string_lossy().as_ref()])?;
        o.hit(FailPoint::AfterSnapshot)?;

        // Verifica o snapshot ANTES de qualquer coisa tocar no save atual.
        {
            let snap = open_read_only(tmp)?;
            audit(&snap)?.into_result()?;
            if fingerprint(&snap)? != work_fp {
                return Err(FmError::Integrity("snapshot difere do estado em memória".into()));
            }
        }
        fsync_file(tmp)?;
        o.hit(FailPoint::AfterVerify)?;

        // Backup rotativo: só promove o save atual se ele próprio estiver estruturalmente são.
        let mut rotated = false;
        if self.slot.primary.exists() && structurally_sound(&self.slot.primary) {
            for n in (1..o.backups_to_keep).rev() {
                let from = self.slot.backup_n(n);
                if from.exists() {
                    fs::rename(&from, self.slot.backup_n(n + 1))?;
                }
            }
            atomic_copy(&self.slot.primary, &self.slot.backup_n(1))?;
            rotated = true;
        }
        o.hit(FailPoint::AfterBackupRotate)?;
        o.hit(FailPoint::BeforeRename)?;

        fs::rename(tmp, &self.slot.primary)?;
        fsync_dir(&self.slot.dir);
        o.hit(FailPoint::AfterRename)?;

        let bytes = fs::metadata(&self.slot.primary)?.len();
        self.write_manifest(&work_fp);
        Ok(SaveReport { fingerprint: work_fp, bytes, backup_rotated: rotated })
    }

    fn write_manifest(&self, fp: &str) {
        let counter = fs::read(&self.slot.manifest)
            .ok()
            .and_then(|b| serde_json::from_slice::<Manifest>(&b).ok())
            .map(|m| m.save_counter)
            .unwrap_or(0)
            + 1;
        let m = Manifest {
            career_id: self.career_id.to_string(),
            name: meta_get(&self.conn, "career_name").ok().flatten().unwrap_or_default(),
            saved_at_unix: now_unix(),
            schema_version: LATEST_VERSION,
            game_date: self
                .conn
                .query_row("SELECT game_date FROM game_state WHERE id=1", [], |r| r.get(0))
                .unwrap_or_default(),
            save_counter: counter,
            fingerprint: fp.to_string(),
        };
        // O manifest é informativo: falhar aqui nunca invalida o save.
        let write = || -> Result<()> {
            let part = self.slot.manifest.with_extension("part");
            fs::write(&part, serde_json::to_vec_pretty(&m)?)?;
            fs::rename(part, &self.slot.manifest)?;
            Ok(())
        };
        if let Err(e) = write() {
            log::warn!("manifest não gravado: {e}");
        }
    }

    /// Autosave: só em ponto seguro (nenhuma transação aberta). A UI/Game chama após cada rodada,
    /// após transferências concluídas e na virada de temporada.
    pub fn autosave(&mut self) -> Result<SaveReport> {
        self.save()
    }

    /// Fecha a sessão e descarta a cópia de trabalho (o save confirmado permanece).
    pub fn close(self) {
        let work = self.slot.work.clone();
        drop(self.conn);
        let _ = fs::remove_file(work);
    }
}
