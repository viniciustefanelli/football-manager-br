//! Datas de calendário (sem fuso). Independente do relógio do sistema.
use crate::error::{FmError, Result};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Date {
    pub fn new(y: i32, m: u32, d: u32) -> Self {
        Self { y, m, d }
    }
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || FmError::Integrity(format!("data inválida: {s:?}"));
        let p: Vec<&str> = s.split('-').collect();
        if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
            return Err(bad());
        }
        let date = Date::new(
            p[0].parse().map_err(|_| bad())?,
            p[1].parse().map_err(|_| bad())?,
            p[2].parse().map_err(|_| bad())?,
        );
        // round-trip garante que a data existe (ex.: 2025-02-30 é rejeitada)
        if date.add_days(0) != date {
            return Err(bad());
        }
        Ok(date)
    }
    fn days(&self) -> i64 {
        days_from_civil(self.y as i64, self.m as i64, self.d as i64)
    }
    pub fn add_days(&self, n: i64) -> Date {
        let (y, m, d) = civil_from_days(self.days() + n);
        Date::new(y as i32, m as u32, d as u32)
    }
    pub fn days_until(&self, other: Date) -> i64 {
        other.days() - self.days()
    }
    /// Idade completa em `on`, a partir da data de nascimento `self`.
    pub fn age_on(&self, on: Date) -> i32 {
        let mut age = on.y - self.y;
        if (on.m, on.d) < (self.m, self.d) {
            age -= 1;
        }
        age
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_format_e_aritmetica() {
        let d = Date::parse("2026-01-15").unwrap();
        assert_eq!(d.to_string(), "2026-01-15");
        assert_eq!(d.add_days(7).to_string(), "2026-01-22");
        assert_eq!(d.add_days(365).to_string(), "2027-01-15");
        assert_eq!(Date::parse("2024-02-28").unwrap().add_days(1).to_string(), "2024-02-29");
        assert_eq!(Date::parse("2023-02-28").unwrap().add_days(1).to_string(), "2023-03-01");
        assert!(Date::parse("2025-02-30").is_err());
        assert!(Date::parse("abc").is_err());
        assert_eq!(Date::parse("2000-06-10").unwrap().age_on(Date::new(2026, 6, 9)), 25);
        assert_eq!(Date::parse("2000-06-10").unwrap().age_on(Date::new(2026, 6, 10)), 26);
    }
}
