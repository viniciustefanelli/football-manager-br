//! Gerador de fluxos Java serializados para testes (serializador mínimo, independente do leitor).
//! Serve para testar o importador SEM versionar nenhum dado real do Brasfoot.
use std::collections::HashMap;

pub enum V {
    Null,
    Bool(bool),
    Int(i32),
    Str(String),
    Obj(O),
    /// java.util.ArrayList
    List(Vec<V>),
}

pub struct O {
    pub class: &'static str,
    pub fields: Vec<(&'static str, V)>,
}

pub struct Ser {
    buf: Vec<u8>,
    next: u32,
    classes: HashMap<String, u32>,
    strings: HashMap<String, u32>,
}

fn modified_utf8(s: &str) -> Vec<u8> {
    let mut out = vec![];
    for u in s.encode_utf16() {
        match u {
            0x0001..=0x007F => out.push(u as u8),
            0x0000 | 0x0080..=0x07FF => {
                out.push(0xC0 | (u >> 6) as u8);
                out.push(0x80 | (u & 0x3F) as u8);
            }
            _ => {
                out.push(0xE0 | (u >> 12) as u8);
                out.push(0x80 | ((u >> 6) & 0x3F) as u8);
                out.push(0x80 | (u & 0x3F) as u8);
            }
        }
    }
    out
}

pub fn serialize(root: &V) -> Vec<u8> {
    let mut s = Ser { buf: vec![0xAC, 0xED, 0x00, 0x05], next: 0, classes: HashMap::new(), strings: HashMap::new() };
    s.value(root);
    s.buf
}

fn tcode(v: &V) -> char {
    match v {
        V::Bool(_) => 'Z',
        V::Int(_) => 'I',
        _ => 'L',
    }
}

impl Ser {
    fn handle(&mut self) -> u32 {
        let h = self.next;
        self.next += 1;
        h
    }
    fn utf(&mut self, s: &str) {
        let b = modified_utf8(s);
        self.buf.extend((b.len() as u16).to_be_bytes());
        self.buf.extend(b);
    }
    fn reference(&mut self, h: u32) {
        self.buf.push(0x71);
        self.buf.extend((0x7E_0000 + h as i32).to_be_bytes());
    }
    fn string(&mut self, s: &str) {
        if let Some(&h) = self.strings.get(s) {
            return self.reference(h);
        }
        self.buf.push(0x74);
        self.utf(s);
        let h = self.handle();
        self.strings.insert(s.to_string(), h);
    }
    fn class_desc(&mut self, name: &str, flags: u8, fields: &[(char, &str)]) {
        if let Some(&h) = self.classes.get(name) {
            return self.reference(h);
        }
        self.buf.push(0x72);
        self.utf(name);
        self.buf.extend(0i64.to_be_bytes());
        let h = self.handle();
        self.classes.insert(name.to_string(), h);
        self.buf.push(flags);
        self.buf.extend((fields.len() as u16).to_be_bytes());
        for (t, n) in fields {
            self.buf.push(*t as u8);
            self.utf(n);
            if *t == 'L' {
                self.string("Ljava/lang/Object;");
            }
        }
        self.buf.push(0x78); // fim das anotações da classe
        self.buf.push(0x70); // sem superclasse
    }
    fn value(&mut self, v: &V) {
        match v {
            V::Null => self.buf.push(0x70),
            V::Str(s) => self.string(s),
            V::Bool(b) => self.buf.push(*b as u8),
            V::Int(i) => self.buf.extend(i.to_be_bytes()),
            V::Obj(o) => {
                self.buf.push(0x73);
                let fields: Vec<(char, &str)> = o.fields.iter().map(|(n, v)| (tcode(v), *n)).collect();
                self.class_desc(o.class, 0x02, &fields);
                self.handle();
                for (_, fv) in &o.fields {
                    self.value(fv);
                }
            }
            V::List(items) => {
                self.buf.push(0x73);
                self.class_desc("java.util.ArrayList", 0x03, &[('I', "size")]);
                self.handle();
                self.buf.extend((items.len() as i32).to_be_bytes());
                self.buf.extend([0x77, 0x04]);
                self.buf.extend((items.len() as i32).to_be_bytes()); // capacidade
                for it in items {
                    self.value(it);
                }
                self.buf.push(0x78);
            }
        }
    }
}

// ---------- fábricas no formato do Brasfoot (nomes de campos reais, valores de teste) ----------

#[derive(Clone)]
pub struct TestPlayer {
    pub name: &'static str,
    pub nationality: i32,
    pub age: i32,
    pub pos: i32,
    pub tier_f: bool,
    pub left: bool,
    pub trait1: i32,
    pub trait2: i32,
    pub potential: i32,
    pub star_local: bool,
}

pub fn tp(name: &'static str, age: i32, pos: i32) -> TestPlayer {
    TestPlayer { name, nationality: 29, age, pos, tier_f: false, left: false, trait1: 3, trait2: 5, potential: 4, star_local: false }
}

pub struct TestTeam {
    pub slug: &'static str,
    pub name: &'static str,
    pub country: i32,
    pub level: i32,
    pub reputation: i32,
    pub players: Vec<TestPlayer>,
}

pub fn ban_bytes(t: &TestTeam) -> Vec<u8> {
    let players: Vec<V> = t
        .players
        .iter()
        .map(|p| {
            V::Obj(O {
                class: "e.g",
                fields: vec![
                    ("aid", V::Int(0)), ("b", V::Bool(p.star_local)), ("c", V::Int(p.nationality)), ("d", V::Int(p.age)),
                    ("e", V::Int(p.pos)), ("f", V::Int(p.tier_f as i32)), ("g", V::Int(p.trait1)), ("h", V::Int(p.trait2)),
                    ("hash", V::Int(p.potential)), ("i", V::Int(p.left as i32)), ("j", V::Bool(false)), ("sid", V::Int(0)),
                    ("tid", V::Int(0)), ("a", V::Str(p.name.to_string())),
                ],
            })
        })
        .collect();
    serialize(&V::Obj(O {
        class: "e.t",
        fields: vec![
            ("a", V::Int(t.country)), ("aid", V::Int(0)), ("b", V::Int(10)), ("c", V::Int(t.level)), ("g", V::Int(40_000)),
            ("i", V::Int(t.country)), ("id", V::Int(0)), ("n", V::Int(t.reputation)), ("o", V::Int(0)), ("sid", V::Int(0)),
            ("tid", V::Int(0)), ("valid", V::Bool(true)), ("vid", V::Int(185)), ("cor1", V::Str("#0000ff".into())),
            ("cor2", V::Str("#ffffff".into())), ("d", V::Str(t.slug.into())), ("e", V::Str(t.name.into())),
            ("f", V::Str(format!("Estádio {}", t.name))), ("h", V::Str("Técnico Teste".into())),
            ("l", V::List(players)), ("m", V::List(vec![])),
        ],
    }))
}

/// `.cfg` de um país com `n` divisões de `teams` times cada.
pub fn cfg_bytes(country_id: i32, divisions: &[(&'static str, &'static str, i32)]) -> Vec<u8> {
    let items: Vec<V> = divisions
        .iter()
        .enumerate()
        .map(|(i, (liga, divisao, n))| {
            V::Obj(O {
                class: "est.ConfigLigaType",
                fields: vec![
                    ("classificaPeloGeral", V::Bool(false)), ("desempate", V::Int(1)), ("divisao", V::Int(i as i32 + 1)),
                    ("doisTurnos", V::Bool(i % 2 == 1)), ("formula", V::Int(0)), ("jogosDentroGrupo", V::Bool(true)),
                    ("melhoresTerceiros", V::Bool(false)), ("nGrupos", V::Int(0)), ("nRebaixados", V::Int(4)),
                    ("nTimes", V::Int(*n)), ("numeroTimesMataMata", V::Int(0)), ("pais", V::Int(country_id)),
                    ("valido", V::Bool(false)), ("versaoArquivo", V::Int(22)),
                    ("nome", V::Str((*liga).into())), ("nomeDivisao", V::Str((*divisao).into())),
                ],
            })
        })
        .collect();
    serialize(&V::Obj(O { class: "est.ArrayLigaType", fields: vec![("a", V::List(items))] }))
}
