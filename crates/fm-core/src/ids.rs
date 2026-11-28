//! IDs permanentes e tipados (UUID v4). Nunca derivados de nomes.
use crate::error::{FmError, Result};
use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use std::fmt;
use uuid::Uuid;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4().to_string())
            }
            /// Valida o formato (UUID canônico em minúsculas).
            pub fn parse(s: &str) -> Result<Self> {
                let ok = s.len() == 36
                    && Uuid::parse_str(s).is_ok()
                    && s == s.to_ascii_lowercase();
                if ok {
                    Ok(Self(s.to_string()))
                } else {
                    Err(FmError::Integrity(format!("ID inválido: {s:?}")))
                }
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.0.as_str()))
            }
        }
        impl FromSql for $name {
            fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
                Ok(Self(v.as_str()?.to_string()))
            }
        }
    };
}

id_type!(CareerId);
id_type!(CountryId);
id_type!(LeagueId);
id_type!(ClubId);
id_type!(PlayerId);
id_type!(ContractId);
id_type!(SeasonId);
id_type!(CompetitionId);
id_type!(MatchId);
id_type!(TransferId);
id_type!(LedgerId);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_sao_unicos_e_validos() {
        let a = PlayerId::new();
        let b = PlayerId::new();
        assert_ne!(a, b);
        assert!(PlayerId::parse(a.as_str()).is_ok());
        assert!(PlayerId::parse("../../etc/passwd").is_err());
        assert!(PlayerId::parse(&a.as_str().to_uppercase()).is_err());
    }
}
