//! Leitor de Java Object Serialization (protocolo 5), o suficiente para os arquivos do Brasfoot.
//! Referência: "Java Object Serialization Specification", cap. 6 (formato do fluxo).
//!
//! Segurança: a entrada é não confiável. Há limites de profundidade e de tamanho de alocação,
//! referências circulares são recusadas e nunca se executa nada da entrada (só se lê dados).
use std::rc::Rc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum JavaSerError {
    #[error("fluxo Java inválido: {0}")]
    Invalid(String),
    #[error("fluxo Java truncado (esperava {wanted} bytes, restam {left})")]
    Truncated { wanted: usize, left: usize },
    #[error("recurso do formato Java não suportado: {0}")]
    Unsupported(String),
}
type Res<T> = Result<T, JavaSerError>;

const MAGIC: u16 = 0xACED;
const VERSION: u16 = 5;
const BASE_HANDLE: i32 = 0x7E_0000;
const MAX_DEPTH: usize = 128;

const TC_NULL: u8 = 0x70;
const TC_REFERENCE: u8 = 0x71;
const TC_CLASSDESC: u8 = 0x72;
const TC_OBJECT: u8 = 0x73;
const TC_STRING: u8 = 0x74;
const TC_ARRAY: u8 = 0x75;
const TC_CLASS: u8 = 0x76;
const TC_BLOCKDATA: u8 = 0x77;
const TC_ENDBLOCKDATA: u8 = 0x78;
const TC_RESET: u8 = 0x79;
const TC_BLOCKDATALONG: u8 = 0x7A;
const TC_LONGSTRING: u8 = 0x7C;
const TC_PROXYCLASSDESC: u8 = 0x7D;
const TC_ENUM: u8 = 0x7E;

const SC_WRITE_METHOD: u8 = 0x01;
const SC_SERIALIZABLE: u8 = 0x02;
const SC_EXTERNALIZABLE: u8 = 0x04;

#[derive(Debug)]
pub struct FieldDesc {
    pub name: String,
    pub type_code: char,
}

#[derive(Debug)]
pub struct ClassDesc {
    pub name: String,
    pub flags: u8,
    pub fields: Vec<FieldDesc>,
    pub superclass: Option<Rc<ClassDesc>>,
}

#[derive(Debug, Clone)]
pub enum JValue {
    Null,
    Bool(bool),
    Byte(i8),
    Char(u16),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(Rc<str>),
    Obj(Rc<JObject>),
    Array(Rc<Vec<JValue>>),
}

#[derive(Debug)]
pub enum Annotation {
    Block(Vec<u8>),
    Value(JValue),
}

#[derive(Debug)]
pub struct JObject {
    pub class: Rc<ClassDesc>,
    /// Campos de toda a hierarquia, na ordem em que aparecem no fluxo.
    pub fields: Vec<(String, JValue)>,
    /// Dados extras gravados por `writeObject` (ex.: os elementos de um `ArrayList`).
    pub annotations: Vec<Annotation>,
}

impl JObject {
    pub fn class_name(&self) -> &str {
        &self.class.name
    }
    pub fn field(&self, name: &str) -> Option<&JValue> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
    /// Elementos de uma coleção Java (ArrayList etc.): os objetos das anotações.
    pub fn list_items(&self) -> Vec<&JValue> {
        self.annotations
            .iter()
            .filter_map(|a| match a {
                Annotation::Value(v) => Some(v),
                Annotation::Block(_) => None,
            })
            .collect()
    }
}

impl JValue {
    pub fn as_obj(&self) -> Option<&Rc<JObject>> {
        if let JValue::Obj(o) = self { Some(o) } else { None }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let JValue::Str(s) = self { Some(s) } else { None }
    }
    /// Inteiros de qualquer largura (o Brasfoot às vezes troca int por short/byte entre versões).
    pub fn as_i64(&self) -> Option<i64> {
        Some(match self {
            JValue::Byte(v) => *v as i64,
            JValue::Short(v) => *v as i64,
            JValue::Int(v) => *v as i64,
            JValue::Long(v) => *v,
            _ => return None,
        })
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let JValue::Bool(b) = self { Some(*b) } else { None }
    }
}

enum Handle {
    Class(Rc<ClassDesc>),
    Value(JValue),
    Pending,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    handles: Vec<Handle>,
}

/// Lê o primeiro objeto de um fluxo serializado.
pub fn parse(bytes: &[u8]) -> Res<JValue> {
    let mut r = Reader { buf: bytes, pos: 0, handles: Vec::new() };
    if r.u16()? != MAGIC {
        return Err(JavaSerError::Invalid("não começa com 0xACED".into()));
    }
    let v = r.u16()?;
    if v != VERSION {
        return Err(JavaSerError::Unsupported(format!("versão de fluxo {v}")));
    }
    r.content(0)
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let left = self.buf.len() - self.pos;
        if n > left {
            return Err(JavaSerError::Truncated { wanted: n, left });
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Res<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Res<i64> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn peek(&self) -> Res<u8> {
        self.buf.get(self.pos).copied().ok_or(JavaSerError::Truncated { wanted: 1, left: 0 })
    }
    fn utf(&mut self) -> Res<String> {
        let n = self.u16()? as usize;
        decode_modified_utf8(self.take(n)?)
    }
    fn new_handle(&mut self, h: Handle) -> usize {
        self.handles.push(h);
        self.handles.len() - 1
    }

    fn content(&mut self, depth: usize) -> Res<JValue> {
        if depth > MAX_DEPTH {
            return Err(JavaSerError::Invalid("aninhamento profundo demais".into()));
        }
        let tc = self.u8()?;
        match tc {
            TC_NULL => Ok(JValue::Null),
            TC_REFERENCE => {
                let h = self.i32()?;
                let idx = usize::try_from(h - BASE_HANDLE)
                    .map_err(|_| JavaSerError::Invalid(format!("referência inválida {h:#x}")))?;
                match self.handles.get(idx) {
                    Some(Handle::Value(v)) => Ok(v.clone()),
                    Some(Handle::Pending) => Err(JavaSerError::Unsupported("referência circular".into())),
                    Some(Handle::Class(_)) => Err(JavaSerError::Invalid("referência a classe onde se esperava valor".into())),
                    None => Err(JavaSerError::Invalid(format!("referência a handle inexistente {idx}"))),
                }
            }
            TC_STRING => {
                let n = self.u16()? as usize;
                let s: Rc<str> = decode_modified_utf8(self.take(n)?)?.into();
                self.new_handle(Handle::Value(JValue::Str(s.clone())));
                Ok(JValue::Str(s))
            }
            TC_LONGSTRING => {
                let n = usize::try_from(self.i64()?).map_err(|_| JavaSerError::Invalid("string longa negativa".into()))?;
                let s: Rc<str> = decode_modified_utf8(self.take(n)?)?.into();
                self.new_handle(Handle::Value(JValue::Str(s.clone())));
                Ok(JValue::Str(s))
            }
            TC_OBJECT => {
                let class = self.class_desc(depth + 1)?.ok_or_else(|| JavaSerError::Invalid("objeto sem classe".into()))?;
                let slot = self.new_handle(Handle::Pending);
                let obj = self.object_data(class, depth + 1)?;
                let v = JValue::Obj(Rc::new(obj));
                self.handles[slot] = Handle::Value(v.clone());
                Ok(v)
            }
            TC_ARRAY => {
                let class = self.class_desc(depth + 1)?.ok_or_else(|| JavaSerError::Invalid("array sem classe".into()))?;
                let slot = self.new_handle(Handle::Pending);
                let size = self.i32()?;
                let size = usize::try_from(size).map_err(|_| JavaSerError::Invalid("tamanho de array negativo".into()))?;
                // todo elemento ocupa ao menos 1 byte: recusa tamanhos absurdos antes de alocar
                if size > self.buf.len() - self.pos {
                    return Err(JavaSerError::Invalid(format!("array de {size} elementos maior que o arquivo")));
                }
                let comp = class.name.strip_prefix('[').and_then(|s| s.chars().next())
                    .ok_or_else(|| JavaSerError::Invalid(format!("nome de classe de array inválido: {}", class.name)))?;
                let mut items = Vec::with_capacity(size);
                for _ in 0..size {
                    items.push(if comp == 'L' || comp == '[' { self.content(depth + 1)? } else { self.primitive(comp)? });
                }
                let v = JValue::Array(Rc::new(items));
                self.handles[slot] = Handle::Value(v.clone());
                Ok(v)
            }
            TC_ENUM => {
                self.class_desc(depth + 1)?;
                let slot = self.new_handle(Handle::Pending);
                let name = self.content(depth + 1)?;
                self.handles[slot] = Handle::Value(name.clone());
                Ok(name)
            }
            TC_RESET => {
                self.handles.clear();
                self.content(depth + 1)
            }
            TC_CLASS => Err(JavaSerError::Unsupported("TC_CLASS como valor".into())),
            TC_PROXYCLASSDESC => Err(JavaSerError::Unsupported("classe proxy".into())),
            other => Err(JavaSerError::Invalid(format!("tipo de conteúdo inesperado {other:#04x} na posição {}", self.pos - 1))),
        }
    }

    /// `Ok(None)` para TC_NULL.
    fn class_desc(&mut self, depth: usize) -> Res<Option<Rc<ClassDesc>>> {
        if depth > MAX_DEPTH {
            return Err(JavaSerError::Invalid("aninhamento profundo demais".into()));
        }
        match self.u8()? {
            TC_NULL => Ok(None),
            TC_REFERENCE => {
                let h = self.i32()?;
                let idx = usize::try_from(h - BASE_HANDLE).map_err(|_| JavaSerError::Invalid("handle inválido".into()))?;
                match self.handles.get(idx) {
                    Some(Handle::Class(c)) => Ok(Some(c.clone())),
                    _ => Err(JavaSerError::Invalid("referência não aponta para uma classe".into())),
                }
            }
            TC_CLASSDESC => {
                let name = self.utf()?;
                let _uid = self.i64()?;
                let slot = self.new_handle(Handle::Pending);
                let flags = self.u8()?;
                if flags & SC_EXTERNALIZABLE != 0 {
                    return Err(JavaSerError::Unsupported(format!("classe externalizável {name}")));
                }
                let nfields = self.u16()? as usize;
                let mut fields = Vec::with_capacity(nfields);
                for _ in 0..nfields {
                    let tcode = self.u8()? as char;
                    let fname = self.utf()?;
                    if !"BCDFIJSZL[".contains(tcode) {
                        return Err(JavaSerError::Invalid(format!("tipo de campo inválido {tcode:?}")));
                    }
                    if tcode == 'L' || tcode == '[' {
                        self.content(depth + 1)?; // nome da classe do campo (String), só consumido
                    }
                    fields.push(FieldDesc { name: fname, type_code: tcode });
                }
                // anotações da classe até TC_ENDBLOCKDATA
                self.annotations(depth + 1)?;
                let superclass = self.class_desc(depth + 1)?;
                let desc = Rc::new(ClassDesc { name, flags, fields, superclass });
                self.handles[slot] = Handle::Class(desc.clone());
                Ok(Some(desc))
            }
            other => Err(JavaSerError::Invalid(format!("descritor de classe inesperado {other:#04x}"))),
        }
    }

    fn primitive(&mut self, code: char) -> Res<JValue> {
        Ok(match code {
            'B' => JValue::Byte(self.u8()? as i8),
            'C' => JValue::Char(self.u16()?),
            'S' => JValue::Short(self.u16()? as i16),
            'I' => JValue::Int(self.i32()?),
            'J' => JValue::Long(self.i64()?),
            'F' => JValue::Float(f32::from_bits(self.i32()? as u32)),
            'D' => JValue::Double(f64::from_bits(self.i64()? as u64)),
            'Z' => JValue::Bool(self.u8()? != 0),
            c => return Err(JavaSerError::Invalid(format!("primitivo desconhecido {c:?}"))),
        })
    }

    fn annotations(&mut self, depth: usize) -> Res<Vec<Annotation>> {
        let mut out = vec![];
        loop {
            match self.peek()? {
                TC_ENDBLOCKDATA => {
                    self.pos += 1;
                    return Ok(out);
                }
                TC_BLOCKDATA => {
                    self.pos += 1;
                    let n = self.u8()? as usize;
                    out.push(Annotation::Block(self.take(n)?.to_vec()));
                }
                TC_BLOCKDATALONG => {
                    self.pos += 1;
                    let n = usize::try_from(self.i32()?).map_err(|_| JavaSerError::Invalid("bloco negativo".into()))?;
                    out.push(Annotation::Block(self.take(n)?.to_vec()));
                }
                _ => out.push(Annotation::Value(self.content(depth + 1)?)),
            }
        }
    }

    fn object_data(&mut self, class: Rc<ClassDesc>, depth: usize) -> Res<JObject> {
        // dados vêm da superclasse mais alta até a própria classe
        let mut chain = vec![class.clone()];
        while let Some(s) = chain.last().unwrap().superclass.clone() {
            chain.push(s);
            if chain.len() > MAX_DEPTH {
                return Err(JavaSerError::Invalid("hierarquia de classes profunda demais".into()));
            }
        }
        let mut fields = vec![];
        let mut annotations = vec![];
        for c in chain.iter().rev() {
            if c.flags & SC_SERIALIZABLE == 0 {
                continue;
            }
            for f in &c.fields {
                let v = if f.type_code == 'L' || f.type_code == '[' {
                    self.content(depth + 1)?
                } else {
                    self.primitive(f.type_code)?
                };
                fields.push((f.name.clone(), v));
            }
            if c.flags & SC_WRITE_METHOD != 0 {
                annotations.extend(self.annotations(depth + 1)?);
            }
        }
        Ok(JObject { class, fields, annotations })
    }
}

/// UTF-8 "modificado" do Java: NUL como C0 80 e pares substitutos codificados em 2x3 bytes.
fn decode_modified_utf8(b: &[u8]) -> Res<String> {
    let bad = || JavaSerError::Invalid("UTF-8 modificado inválido".into());
    let mut units: Vec<u16> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c >> 4 {
            0..=7 => { units.push(c as u16); i += 1; }
            0xC | 0xD => {
                let c2 = *b.get(i + 1).ok_or_else(bad)?;
                if c2 & 0xC0 != 0x80 { return Err(bad()); }
                units.push((((c & 0x1F) as u16) << 6) | (c2 & 0x3F) as u16);
                i += 2;
            }
            0xE => {
                let (c2, c3) = (*b.get(i + 1).ok_or_else(bad)?, *b.get(i + 2).ok_or_else(bad)?);
                if c2 & 0xC0 != 0x80 || c3 & 0xC0 != 0x80 { return Err(bad()); }
                units.push((((c & 0x0F) as u16) << 12) | (((c2 & 0x3F) as u16) << 6) | (c3 & 0x3F) as u16);
                i += 3;
            }
            _ => return Err(bad()),
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

