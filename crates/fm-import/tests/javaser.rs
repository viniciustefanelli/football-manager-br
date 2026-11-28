use fm_import::javaser::{parse, JValue};
use fm_import::testutil::*;

fn sample() -> V {
    V::Obj(O {
        class: "t.Raiz",
        fields: vec![
            ("n", V::Int(-7)),
            ("ok", V::Bool(true)),
            ("a", V::Str("Jânio e Ünïcode ☃ 😀".into())),
            ("b", V::Str("repetida".into())),
            ("c", V::Str("repetida".into())), // vira TC_REFERENCE
            ("nulo", V::Null),
            ("filhos", V::List(vec![
                V::Obj(O { class: "t.Filho", fields: vec![("id", V::Int(1)), ("nome", V::Str("um".into()))] }),
                V::Obj(O { class: "t.Filho", fields: vec![("id", V::Int(2)), ("nome", V::Str("repetida".into()))] }),
            ])),
        ],
    })
}

#[test]
fn le_objetos_listas_strings_e_referencias() {
    let v = parse(&serialize(&sample())).unwrap();
    let r = v.as_obj().unwrap();
    assert_eq!(r.class_name(), "t.Raiz");
    assert_eq!(r.field("n").and_then(JValue::as_i64), Some(-7));
    assert_eq!(r.field("ok").and_then(JValue::as_bool), Some(true));
    assert_eq!(r.field("a").and_then(JValue::as_str), Some("Jânio e Ünïcode ☃ 😀")); // inclui par substituto
    assert_eq!(r.field("b").and_then(JValue::as_str), Some("repetida"));
    assert_eq!(r.field("c").and_then(JValue::as_str), Some("repetida"));
    assert!(matches!(r.field("nulo"), Some(JValue::Null)));
    let filhos = r.field("filhos").unwrap().as_obj().unwrap().list_items();
    assert_eq!(filhos.len(), 2);
    let f2 = filhos[1].as_obj().unwrap();
    assert_eq!(f2.class_name(), "t.Filho");
    assert_eq!(f2.field("id").and_then(JValue::as_i64), Some(2));
    assert_eq!(f2.field("nome").and_then(JValue::as_str), Some("repetida"));
}

#[test]
fn recusa_cabecalho_errado() {
    let mut b = serialize(&sample());
    b[0] = 0x00;
    assert!(parse(&b).is_err());
    let mut b = serialize(&sample());
    b[3] = 0x04; // versão 4
    assert!(parse(&b).is_err());
    assert!(parse(&[]).is_err());
    assert!(parse(b"isto nao e java").is_err());
}

#[test]
fn todo_prefixo_truncado_e_erro_e_nunca_panico() {
    let b = serialize(&sample());
    for n in 0..b.len() {
        assert!(parse(&b[..n]).is_err(), "prefixo de {n} bytes deveria falhar");
    }
    assert!(parse(&b).is_ok());
}

#[test]
fn corrupcao_byte_a_byte_nunca_causa_panico() {
    let b = serialize(&sample());
    for pos in 0..b.len() {
        for val in [0x00u8, 0xFF, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x78, 0x7E, 0x80] {
            let mut m = b.clone();
            m[pos] = val;
            let _ = parse(&m); // pode dar Ok ou Err; o que não pode é entrar em pânico ou travar
        }
    }
}

#[test]
fn array_gigante_e_recusado_sem_alocar() {
    // objeto -> array de int com 0x7FFFFFFF elementos declarados em um arquivo minúsculo
    let mut b = vec![0xAC, 0xED, 0x00, 0x05, 0x75]; // TC_ARRAY
    b.extend([0x72, 0x00, 0x02, b'[', b'I']); // classdesc "[I"
    b.extend(0i64.to_be_bytes());
    b.extend([0x02, 0x00, 0x00, 0x78, 0x70]); // flags, 0 campos, fim anotações, sem superclasse
    b.extend(0x7FFF_FFFFi32.to_be_bytes());
    let t = std::time::Instant::now();
    assert!(parse(&b).is_err());
    assert!(t.elapsed().as_millis() < 500);
}

#[test]
fn aninhamento_profundo_e_recusado_sem_estourar_a_pilha() {
    let mut v = V::List(vec![]);
    for _ in 0..400 {
        v = V::List(vec![v]);
    }
    assert!(parse(&serialize(&v)).is_err());
}

#[test]
fn referencia_circular_e_recusada() {
    // objeto X cujo campo 'a' aponta para o próprio objeto
    let mut b = vec![0xAC, 0xED, 0x00, 0x05, 0x73, 0x72, 0x00, 0x01, b'X'];
    b.extend(0i64.to_be_bytes()); // classdesc recebe o handle 0
    b.extend([0x02, 0x00, 0x01, b'L', 0x00, 0x01, b'a']);
    b.push(0x74); // nome da classe do campo: string, handle 1
    let nome = b"Ljava/lang/Object;";
    b.extend((nome.len() as u16).to_be_bytes());
    b.extend(nome);
    b.extend([0x78, 0x70]);
    // o objeto recebe o handle 2; o campo 'a' referencia o handle 2
    b.push(0x71);
    b.extend((0x7E_0000i32 + 2).to_be_bytes());
    let e = parse(&b).unwrap_err().to_string();
    assert!(e.contains("circular"), "{e}");
}

#[test]
fn referencia_para_handle_inexistente_e_recusada() {
    let mut b = vec![0xAC, 0xED, 0x00, 0x05, 0x71];
    b.extend((0x7E_0000i32 + 99).to_be_bytes());
    assert!(parse(&b).is_err());
    let mut b = vec![0xAC, 0xED, 0x00, 0x05, 0x71];
    b.extend((-5i32).to_be_bytes());
    assert!(parse(&b).is_err());
}
