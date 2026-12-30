//! 자료(`tests/fixtures/saml`)는 xmlsec1로 만들었다(`make.sh`) — 우리 정규화가 다른 구현과 같은지 본다.

use super::*;

const P: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const A: &str = "urn:oasis:names:tc:SAML:2.0:assertion";

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../tests/fixtures/saml/", $name))
    };
}

fn key(pem: &str) -> Vec<VerifyKey> {
    vec![VerifyKey::from_pem(pem).unwrap()]
}

fn rsa() -> Vec<VerifyKey> {
    key(fixture!("rsa.pem"))
}

/// Response 아래 첫 Assertion을 확인한다.
fn assertion(xml: &str, keys: &[VerifyKey]) -> Result<Option<String>, Reason> {
    let doc = parse(xml)?;
    let element = children(doc.root_element(), A, "Assertion")
        .next()
        .ok_or("no assertion")?;
    verified(&doc, element, keys)
}

fn refused(xml: &str, why: &str) {
    let e = assertion(xml, &rsa()).unwrap_err();
    assert!(e.contains(why), "{e}");
}

#[test]
fn accepts_what_xmlsec1_signed() {
    let signed = assertion(fixture!("assertion-rsa.xml"), &rsa())
        .unwrap()
        .unwrap();
    // 서명은 빠지고, 주석으로 나뉜 이름은 하나로 이어진다.
    let doc = parse(&signed).unwrap();
    assert!(!signed.contains("Signature") && !signed.contains("cut"));
    let subject = only(doc.root_element(), A, "Subject").unwrap();
    assert_eq!(
        text(only(subject, A, "NameID").unwrap()).unwrap(),
        "admin@corp.example.com"
    );
    // 정규화한 것을 다시 정규화해도 같다.
    assert_eq!(canonicalize(doc.root_element(), None, &[]).len(), {
        let again = canonicalize(doc.root_element(), None, &[]);
        let doc = parse(&again).unwrap();
        canonicalize(doc.root_element(), None, &[]).len()
    });

    for (xml, pem) in [
        (fixture!("assertion-p256.xml"), fixture!("p256.pem")),
        (fixture!("assertion-p384.xml"), fixture!("p384.pem")),
    ] {
        assert!(assertion(xml, &key(pem)).unwrap().is_some());
        // 다른 인증서로는 안 된다.
        assert!(assertion(xml, &rsa()).is_err());
    }

    let xml = fixture!("response-rsa512.xml");
    let doc = parse(xml).unwrap();
    let signed = verified(&doc, doc.root_element(), &rsa()).unwrap().unwrap();
    assert!(signed.starts_with("<samlp:Response") && signed.contains(">alice<"));
    // Assertion에는 서명이 없다.
    assert!(assertion(xml, &rsa()).unwrap().is_none());
}

/// 인증서를 바꾸는 동안 둘을 함께 둔다.
#[test]
fn any_registered_certificate_will_do() {
    let mut keys = key(fixture!("p256.pem"));
    assert!(assertion(fixture!("assertion-rsa.xml"), &keys).is_err());
    keys.extend(rsa());
    assert!(
        assertion(fixture!("assertion-rsa.xml"), &keys)
            .unwrap()
            .is_some()
    );
}

#[test]
fn refuses_weak_algorithms_and_keys() {
    refused(fixture!("assertion-sha1.xml"), "is not accepted");
    let e = VerifyKey::from_pem(fixture!("weak.pem")).unwrap_err();
    assert!(e.contains("1024 bits"), "{e}");
    assert!(VerifyKey::from_pem("hello").is_err());
}

/// 로그인하지 않은 요청이 CPU를 묶지 못하게, 견주는 수가 제곱으로 느는 것은 파싱하거나 정규화하기 전에 막는다.
#[test]
fn refuses_what_would_take_minutes() {
    let refused = |xml: String, why: &str| {
        assert!(xml.len() < 256 * 1024);
        let began = std::time::Instant::now();
        let e = parse(&xml).map(|_| ()).unwrap_err();
        assert!(e.contains(why), "{e}");
        assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
    };
    let many = |n: usize, one: &dyn Fn(usize) -> String| (0..n).map(one).collect::<String>();
    // 부모의 접두사 × 접두사를 새로 선언한 자식
    let prefixes = many(9_000, &|i| format!(" xmlns:a{i}=\"u\""));
    let children = many(4_000, &|_| "<b xmlns:b=\"u\"/>".into());
    refused(format!("<a{prefixes}>{children}</a>"), "namespace prefixes");
    refused(
        format!("<a xmlns:{}=\"u\"/>", "p".repeat(65)),
        "namespace prefixes",
    );
    refused(
        format!("<a{}/>", many(20_000, &|i| format!(" a{i}=''"))),
        "attributes",
    );
    // 많은 그룹은 괜찮다: IdP는 값마다 같은 접두사를 다시 선언한다.
    let groups = many(1_000, &|i| {
        format!("<v xmlns:xs=\"x\" xmlns:xsi=\"i\" xsi:type=\"xs:string\">g{i}</v>")
    });
    assert!(parse(&format!("<a>{groups}</a>")).is_ok());

    // SignedInfo는 서명을 확인하기 전에 정규화한다.
    let xml = fixture!("assertion-rsa.xml");
    let at = xml.find("</ds:SignedInfo>").unwrap();
    let big = format!("{}{}{}", &xml[..at], "<x/>".repeat(100), &xml[at..]);
    let e = assertion(&big, &rsa()).unwrap_err();
    assert!(e.contains("SignedInfo is too large"), "{e}");
    let list = many(65, &|i| format!("p{i} "));
    let method =
        format!("<m><InclusiveNamespaces xmlns=\"{EXC_C14N}\" PrefixList=\"{list}\"/></m>");
    let e = inclusive_prefixes(parse(&method).unwrap().root_element()).unwrap_err();
    assert!(e.contains("PrefixList"), "{e}");
}

/// 받는 한도 안에서 가장 비싼 꼴도 파싱과 정규화가 금방 끝난다.
#[test]
fn the_worst_accepted_xml_is_cheap() {
    let prefixes: String = (0..63)
        .map(|i| format!(" xmlns:{:p>64}=\"u\"", format!("a{i}")))
        .collect();
    let xml = format!("<a{prefixes}>{}</a>", "<b xmlns=\"u\"/>".repeat(9_000));
    let began = std::time::Instant::now();
    let doc = parse(&xml).unwrap();
    let inclusive: Vec<String> = (0..63)
        .map(|i| format!("{:p>64}", format!("a{i}")))
        .collect();
    let parsed = began.elapsed();
    canonicalize(doc.root_element(), None, &inclusive);
    println!(
        "parse {parsed:?}, canonicalize {:?}",
        began.elapsed() - parsed
    );
    assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
}

/// roxmltree의 이름 범위는 65,535바이트에서 잘린다. 글자 가운데를 자르지 않고 이름 그대로 적는다.
#[test]
fn a_very_long_attribute_name_does_not_panic() {
    let name = "가".repeat(30_000);
    let xml = format!("<a {name}=\"1\" b = '2'/>");
    let doc = parse(&xml).unwrap();
    assert_eq!(
        canonicalize(doc.root_element(), None, &[]),
        format!("<a b=\"2\" {name}=\"1\"></a>")
    );
}

#[test]
fn refuses_changed_content() {
    let xml = fixture!("assertion-rsa.xml");
    refused(&xml.replace("admin<!--", "root<!--"), "digest mismatch");
    // 알고리즘·해시·대상을 바꾸면 SignedInfo의 서명이 깨진다.
    refused(
        &xml.replacen("xmlenc#sha256", "xmlenc#sha512", 1),
        "does not match any registered",
    );
    refused(
        &xml.replace("URI=\"#a1\"", "URI=\"#r1\""),
        "does not match any registered",
    );
    // 다른 정규화는 이름만 바꿔도 거절한다.
    refused(
        &xml.replacen(
            "2001/10/xml-exc-c14n#\"/>",
            "TR/2001/REC-xml-c14n-20010315\"/>",
            1,
        ),
        "canonicalization",
    );
    // 주석을 더해도 정규화한 글은 같다 — 읽는 글도 이어진 것이라 이름이 잘리지 않는다.
    let same = assertion(&xml.replace("admin<!-- cut -->", "ad<!--x-->min"), &rsa())
        .unwrap()
        .unwrap();
    assert!(same.contains(">admin@corp.example.com<"));
}

/// 서명 감싸기(XSW): 서명한 Assertion을 다른 데로 옮기고 꾸민 것을 그 자리에 둔다. 읽는 자리의 요소가 스스로 서명되어야 하고
/// 그 서명은 자기 ID를 가리켜야 하므로 모두 막힌다.
#[test]
fn refuses_signature_wrapping() {
    let xml = fixture!("assertion-p256.xml");
    let keys = key(fixture!("p256.pem"));
    let start = xml.find("<Assertion").unwrap();
    let end = xml.find("</Assertion>").unwrap() + "</Assertion>".len();
    let original = &xml[start..end];
    let sig_start = original.find("<ds:Signature ").unwrap();
    let sig_end = original.find("</ds:Signature>").unwrap() + "</ds:Signature>".len();
    let signature = &original[sig_start..sig_end];
    let bare = original.replace(signature, "");
    let evil = |id: &str, inner: &str| {
        format!(
            "<Assertion xmlns=\"{A}\" ID=\"{id}\" Version=\"2.0\"><Issuer>x</Issuer>{inner}<Subject><NameID>root</NameID></Subject></Assertion>"
        )
    };
    let response = |body: &str| {
        format!(
            "<samlp:Response xmlns:samlp=\"{P}\" ID=\"r3\" Version=\"2.0\">{body}</samlp:Response>"
        )
    };
    let object = |inner: &str| {
        signature.replace(
            "</ds:Signature>",
            &format!("<ds:Object>{inner}</ds:Object></ds:Signature>"),
        )
    };
    let attacks = [
        // 꾸민 것이 먼저, 원본은 형제로
        response(&format!("{}{original}", evil("evil", ""))),
        // 꾸민 것이 원본의 서명을 들고, 원본은 서명 없이 형제로
        response(&format!("{}{bare}", evil("evil", signature))),
        // 같은 ID 둘
        response(&format!("{}{bare}", evil("a3", signature))),
        // 원본을 꾸민 것 안에
        response(&evil("evil", original)),
        response(&evil("a3", &format!("{signature}{bare}"))),
        // 원본을 서명의 Object 안에
        response(&evil("evil", &object(&bare))),
        response(&evil("a3", &object(&bare))),
        // 원본을 확장 요소 안에
        response(&format!(
            "<Extensions>{bare}</Extensions>{}",
            evil("a3", signature)
        )),
        response(&format!(
            "<Extensions>{original}</Extensions>{}",
            evil("evil", "")
        )),
    ];
    for (i, attack) in attacks.iter().enumerate() {
        // 서명이 없다고 보거나(부르는 쪽이 거절) 오류다. 꾸민 내용이 확인된 것으로 나오면 안 된다.
        match assertion(attack, &keys) {
            Ok(None) | Err(_) => {}
            Ok(Some(content)) => panic!("attack {i} passed: {content}"),
        }
    }
    // 시험이 쓰는 조각은 맞다: 원본만이면 통과한다.
    assert!(assertion(&response(original), &keys).unwrap().is_some());
}

#[test]
fn refuses_dtds_and_huge_documents() {
    let dtd = "<!DOCTYPE r [<!ENTITY a \"x\">]><r>&a;</r>";
    assert!(parse(dtd).is_err());
    let deep = format!("{}{}", "<a>".repeat(9_000), "</a>".repeat(9_000));
    assert!(parse(&deep).unwrap_err().contains("deeper"));
    let wide = format!("<a>{}</a>", "<b/>".repeat(20_000));
    assert!(parse(&wide).is_err());
}

/// 규격 문서의 보기와 자리마다의 규칙: 쓰지 않는 선언은 빼고, 쓰는 자리에서 다시 적고, 기본 이름공간을 지우면 `xmlns=""`.
#[test]
fn canonical_form() {
    let of = |xml: &str, name: &str, inclusive: &[&str]| {
        let doc = parse(xml).unwrap();
        let node = doc
            .descendants()
            .find(|n| n.tag_name().name() == name)
            .unwrap();
        let inclusive: Vec<String> = inclusive.iter().map(|s| s.to_string()).collect();
        canonicalize(node, None, &inclusive)
    };
    let xml = "<n0:p xmlns:n0='foo:bar' xmlns:n3='ftp://x'><n1:e xmlns:n1='http://e'><n3:s b='1' n3:a='2' a='3'/></n1:e></n0:p>";
    assert_eq!(
        of(xml, "e", &[]),
        "<n1:e xmlns:n1=\"http://e\"><n3:s xmlns:n3=\"ftp://x\" a=\"3\" b=\"1\" n3:a=\"2\"></n3:s></n1:e>"
    );
    assert_eq!(
        of(xml, "e", &["n0"]),
        "<n1:e xmlns:n0=\"foo:bar\" xmlns:n1=\"http://e\"><n3:s xmlns:n3=\"ftp://x\" a=\"3\" b=\"1\" n3:a=\"2\"></n3:s></n1:e>"
    );
    assert_eq!(
        of("<a xmlns='u'><b xmlns=''><c xmlns='u'/></b></a>", "a", &[]),
        "<a xmlns=\"u\"><b xmlns=\"\"><c xmlns=\"u\"></c></b></a>"
    );
}
