//! 시험이 서명한 응답으로 확인 규칙을 하나씩 본다(서명 자체는 `saml_xml_tests.rs`가 xmlsec1의 자료로 본다).

use super::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};

const ACS: &str = "https://node.example/api/v1/auth/saml/corp/acs";
const IDP: &str = "https://idp.example/saml";
const REQUEST: &str = "_abc";
const NOW: i64 = 1_800_000_000;

/// 시험용 IdP: 키와 그 인증서
struct Idp {
    key: EcdsaKeyPair,
    pem: String,
}

fn idp() -> Idp {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["idp".to_string()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let pkcs8 = key.serialize_der();
    Idp {
        key: EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &pkcs8,
            &SystemRandom::new(),
        )
        .unwrap(),
        pem: cert.pem(),
    }
}

/// `element`(이미 정규화된 꼴로 쓴 글)에 서명을 넣는다. 자리는 첫 `</saml:Issuer>` 뒤다.
fn sign(idp: &Idp, element: &str, id: &str) -> String {
    let digest = STANDARD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        element.as_bytes(),
    ));
    let info = format!(
        "<ds:SignedInfo xmlns:ds=\"{DS}\"><ds:CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"></ds:CanonicalizationMethod>\
         <ds:SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256\"></ds:SignatureMethod>\
         <ds:Reference URI=\"#{id}\"><ds:Transforms><ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"></ds:Transform>\
         <ds:Transform Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"></ds:Transform></ds:Transforms>\
         <ds:DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"></ds:DigestMethod><ds:DigestValue>{digest}</ds:DigestValue></ds:Reference></ds:SignedInfo>"
    );
    let value = STANDARD.encode(idp.key.sign(&SystemRandom::new(), info.as_bytes()).unwrap());
    let signature = format!(
        "<ds:Signature xmlns:ds=\"{DS}\">{info}<ds:SignatureValue>{value}</ds:SignatureValue></ds:Signature>"
    );
    element.replacen("</saml:Issuer>", &format!("</saml:Issuer>{signature}"), 1)
}

fn time(at: i64) -> String {
    OffsetDateTime::from_unix_timestamp(at)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}

fn saml_with(pem: &str) -> SamlRealm {
    SamlRealm {
        idp_entity_id: IDP.into(),
        sso_url: "https://idp.example/sso?idpid=1".into(),
        certificates: vec![pem.to_string()],
        sp_entity_id: None,
        username_attribute: None,
        groups_attribute: "groups".into(),
        metadata_xml: None,
    }
}

const REALM: Uuid = Uuid::from_u128(7);

/// 정규화된 꼴의 Assertion. 시험마다 조각을 바꾼다.
fn assertion() -> String {
    format!(
        "<saml:Assertion xmlns:saml=\"{ASSERTION}\" ID=\"a1\" IssueInstant=\"{now}\" Version=\"2.0\"><saml:Issuer>{IDP}</saml:Issuer>\
         <saml:Subject><saml:NameID>Alice@corp.example</saml:NameID><saml:SubjectConfirmation Method=\"{BEARER}\">\
         <saml:SubjectConfirmationData InResponseTo=\"{REQUEST}\" NotOnOrAfter=\"{until}\" Recipient=\"{ACS}\"></saml:SubjectConfirmationData></saml:SubjectConfirmation></saml:Subject>\
         <saml:Conditions NotBefore=\"{now}\" NotOnOrAfter=\"{until}\"><saml:AudienceRestriction><saml:Audience>urn:orbivisor:{REALM}</saml:Audience></saml:AudienceRestriction></saml:Conditions>\
         <saml:AuthnStatement AuthnInstant=\"{now}\"></saml:AuthnStatement>\
         <saml:AttributeStatement><saml:Attribute Name=\"groups\"><saml:AttributeValue>ops</saml:AttributeValue><saml:AttributeValue> admins </saml:AttributeValue></saml:Attribute>\
         <saml:Attribute FriendlyName=\"uid\" Name=\"urn:oid:0.9.2342.19200300.100.1.1\"><saml:AttributeValue>alice</saml:AttributeValue></saml:Attribute></saml:AttributeStatement></saml:Assertion>",
        now = time(NOW),
        until = time(NOW + 300),
    )
}

fn response(assertion: &str) -> String {
    format!(
        "<samlp:Response xmlns:samlp=\"{PROTOCOL}\" Destination=\"{ACS}\" ID=\"r1\" InResponseTo=\"{REQUEST}\" Version=\"2.0\">\
         <samlp:Status><samlp:StatusCode Value=\"{SUCCESS}\"></samlp:StatusCode></samlp:Status>{assertion}</samlp:Response>"
    )
}

fn check_at(xml: &str, saml: &SamlRealm, now: i64) -> Result<Login, Reason> {
    check(
        xml,
        &Expect {
            saml,
            realm: REALM,
            acs: ACS,
            request_id: REQUEST,
            now,
        },
    )
}

#[test]
fn reads_the_user_from_a_signed_assertion() {
    let idp = idp();
    let mut saml = saml_with(&idp.pem);
    let xml = response(&sign(&idp, &assertion(), "a1"));
    let login = check_at(&xml, &saml, NOW).unwrap();
    assert_eq!(login.username, "Alice@corp.example");
    assert_eq!(login.name_id, "Alice@corp.example");
    assert_eq!(login.groups, ["ops", "admins"]);
    assert_eq!((login.session_until, login.groups_omitted), (None, false));
    assert_eq!(in_response_to(&xml).unwrap().as_deref(), Some(REQUEST));

    // 이름을 다른 속성(FriendlyName도)에서
    saml.username_attribute = Some("uid".into());
    let login = check_at(&xml, &saml, NOW).unwrap();
    assert_eq!(
        (login.username.as_str(), login.name_id.as_str()),
        ("alice", "Alice@corp.example")
    );
    saml.username_attribute = Some("mail".into());
    let e = check_at(&xml, &saml, NOW).unwrap_err();
    assert!(e.contains("\"mail\"") && e.contains("groups"), "{e}");
    saml.username_attribute = Some("groups".into());
    assert!(
        check_at(&xml, &saml, NOW)
            .unwrap_err()
            .contains("more than one")
    );

    // Response에만 서명해도 된다.
    saml.username_attribute = None;
    let plain = response(&assertion()).replacen(
        "<samlp:Status>",
        &format!("<saml:Issuer xmlns:saml=\"{ASSERTION}\">{IDP}</saml:Issuer><samlp:Status>"),
        1,
    );
    assert!(check_at(&sign(&idp, &plain, "r1"), &saml, NOW).is_ok());
}

/// 하나라도 어긋나면 거절한다. 조각을 바꾼 뒤 다시 서명하므로 서명은 늘 맞다.
#[test]
fn refuses_what_does_not_match() {
    let idp = idp();
    let saml = saml_with(&idp.pem);
    let until = time(NOW + 300);
    let audience = format!(
        "<saml:AudienceRestriction><saml:Audience>urn:orbivisor:{REALM}</saml:Audience></saml:AudienceRestriction>"
    );
    let statement = format!(
        "<saml:AuthnStatement AuthnInstant=\"{}\"></saml:AuthnStatement>",
        time(NOW)
    );
    let cases: Vec<(&str, String, String)> = vec![
        (
            "the response is from",
            format!("<saml:Issuer>{IDP}<"),
            "<saml:Issuer>https://evil<".into(),
        ),
        (
            "not for",
            format!("urn:orbivisor:{REALM}"),
            "urn:orbivisor:other".into(),
        ),
        ("no audience", audience, String::new()),
        (
            "recipient",
            format!("Recipient=\"{ACS}\""),
            "Recipient=\"https://other/acs\"".into(),
        ),
        ("recipient", format!(" Recipient=\"{ACS}\""), String::new()),
        (
            "another sign-in request",
            format!("InResponseTo=\"{REQUEST}\""),
            "InResponseTo=\"_other\"".into(),
        ),
        (
            "another sign-in request",
            format!("InResponseTo=\"{REQUEST}\" "),
            String::new(),
        ),
        (
            "no expiry",
            format!("NotOnOrAfter=\"{until}\" Recipient"),
            "Recipient".into(),
        ),
        (
            "no bearer",
            BEARER.into(),
            "urn:oasis:names:tc:SAML:2.0:cm:sender-vouches".into(),
        ),
        ("AuthnStatement", statement.clone(), String::new()),
        (
            "has ended",
            statement.clone(),
            statement.replace(
                "></saml:Authn",
                &format!(" SessionNotOnOrAfter=\"{}\"></saml:Authn", time(NOW - 1)),
            ),
        ),
        (
            "transient",
            "<saml:NameID>".into(),
            format!("<saml:NameID Format=\"{TRANSIENT}\">"),
        ),
        ("NameID is empty", "Alice@corp.example".into(), " ".into()),
        (
            "plain text",
            "Alice@corp.example".into(),
            "a<saml:b></saml:b>".into(),
        ),
        (
            "is not supported",
            "<saml:AudienceRestriction>".into(),
            "<saml:Other></saml:Other><saml:AudienceRestriction>".into(),
        ),
        (
            "not a SAML 2.0 Assertion",
            "Version=\"2.0\"".into(),
            "Version=\"1.1\"".into(),
        ),
    ];
    for (why, from, to) in cases {
        let changed = assertion().replacen(&from, &to, 1);
        assert_ne!(changed, assertion(), "{why}: nothing changed");
        let e = check_at(&response(&sign(&idp, &changed, "a1")), &saml, NOW).unwrap_err();
        assert!(e.contains(why), "expected {why:?}: {e}");
    }

    let signed = sign(&idp, &assertion(), "a1");
    // 시각: 앞뒤 3분까지는 시계 차로 본다.
    let xml = response(&signed);
    assert!(check_at(&xml, &saml, NOW - CLOCK_SKEW).is_ok());
    assert!(
        check_at(&xml, &saml, NOW - CLOCK_SKEW - 1)
            .unwrap_err()
            .contains("not valid yet")
    );
    assert!(check_at(&xml, &saml, NOW + 300 + CLOCK_SKEW - 1).is_ok());
    assert!(
        check_at(&xml, &saml, NOW + 300 + CLOCK_SKEW)
            .unwrap_err()
            .contains("expired")
    );

    // 서명 밖의 칸도 어긋나면 거절한다.
    let e = check_at(
        &xml.replace(
            &format!("Destination=\"{ACS}\""),
            "Destination=\"https://x\"",
        ),
        &saml,
        NOW,
    );
    assert!(e.unwrap_err().contains("is for"));
    // 서명 없음, 다른 키, Assertion 둘, 암호화, IdP의 거절
    assert!(
        check_at(&response(&assertion()), &saml, NOW)
            .unwrap_err()
            .contains("signed")
    );
    let other = saml_with(&super::tests::idp().pem);
    assert!(
        check_at(&xml, &other, NOW)
            .unwrap_err()
            .contains("registered certificate")
    );
    assert!(
        check_at(&response(&format!("{signed}{}", assertion())), &saml, NOW)
            .unwrap_err()
            .contains("more than one")
    );
    let encrypted = format!(
        "<saml:EncryptedAssertion xmlns:saml=\"{ASSERTION}\"></saml:EncryptedAssertion>{signed}"
    );
    assert!(
        check_at(&response(&encrypted), &saml, NOW)
            .unwrap_err()
            .contains("encrypted")
    );
    let denied = xml.replace(SUCCESS, "urn:oasis:names:tc:SAML:2.0:status:Responder");
    assert!(
        check_at(&denied, &saml, NOW)
            .unwrap_err()
            .contains("refused the sign-in")
    );
}

/// 이른 쪽의 세션 끝을 따르고, 그룹이 너무 많아 주소만 온 것을 안다.
#[test]
fn session_end_and_omitted_groups() {
    let idp = idp();
    let saml = saml_with(&idp.pem);
    let changed = assertion()
        .replace(
            "<saml:AuthnStatement ",
            &format!(
                "<saml:AuthnStatement SessionNotOnOrAfter=\"{}\" ",
                time(NOW + 900)
            ),
        )
        .replace(
            &format!(
                "SessionNotOnOrAfter=\"{t}\" AuthnInstant=\"{n}\"",
                t = time(NOW + 900),
                n = time(NOW)
            ),
            &format!(
                "AuthnInstant=\"{n}\" SessionNotOnOrAfter=\"{t}\"",
                t = time(NOW + 900),
                n = time(NOW)
            ),
        )
        .replace(
            "Name=\"groups\"",
            "Name=\"http://schemas.microsoft.com/claims/groups.link\"",
        );
    let login = check_at(&response(&sign(&idp, &changed, "a1")), &saml, NOW).unwrap();
    assert_eq!(login.session_until, Some(NOW + 900));
    assert!(login.groups.is_empty() && login.groups_omitted);
}

#[test]
fn unsolicited_responses_have_no_request() {
    let xml = response(&assertion())
        .replace(&format!(" InResponseTo=\"{REQUEST}\""), "")
        .replace(&format!("InResponseTo=\"{REQUEST}\" "), "");
    assert_eq!(in_response_to(&xml).unwrap(), None);
    assert!(in_response_to("<a/>").is_err());
    assert!(decode("***").is_err());
    assert!(decode(&"A".repeat(MAX_XML + 1)).is_err());
    assert_eq!(decode("PGEv\r\nPg==").unwrap(), "<a/>");
}

/// 요청은 DEFLATE한 XML이고, IdP 주소에 이미 있던 쿼리를 지키며, 값은 이스케이프한다.
#[test]
fn the_request_carries_our_addresses() {
    let saml = saml_with("");
    let url = redirect_url(&saml, "urn:a&b", ACS, REQUEST, NOW).unwrap();
    let url = reqwest::Url::parse(&url).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["idpid"], "1");
    let packed = STANDARD.decode(&query["SAMLRequest"]).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(
        &mut flate2::read::DeflateDecoder::new(&packed[..]),
        &mut xml,
    )
    .unwrap();
    let doc = parse(&xml).unwrap();
    let root = doc.root_element();
    assert!(root.has_tag_name((PROTOCOL, "AuthnRequest")));
    assert_eq!(root.attribute("ID"), Some(REQUEST));
    assert_eq!(root.attribute("AssertionConsumerServiceURL"), Some(ACS));
    assert_eq!(root.attribute("Destination"), Some(saml.sso_url.as_str()));
    assert_eq!(
        text(only(root, ASSERTION, "Issuer").unwrap()).unwrap(),
        "urn:a&b"
    );
    assert_eq!(state_of(&request_id("s")), "s");
    assert_eq!(state_of("other"), "");
}

fn metadata(certs: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><md:EntityDescriptor xmlns:md=\"{METADATA}\" entityID=\"{IDP}\"><md:IDPSSODescriptor protocolSupportEnumeration=\"{PROTOCOL}\">{certs}\
         <md:SingleSignOnService Binding=\"{POST}\" Location=\"https://idp/post\"/><md:SingleSignOnService Binding=\"{REDIRECT}\" Location=\"https://idp/redirect\"/>\
         </md:IDPSSODescriptor></md:EntityDescriptor>"
    )
}

#[test]
fn reads_idp_metadata() {
    let pem = idp().pem;
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let key = |usage: &str| {
        format!(
            "<md:KeyDescriptor{usage}><ds:KeyInfo xmlns:ds=\"{DS}\"><ds:X509Data><ds:X509Certificate>\n {body}\n</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor>"
        )
    };
    // 같은 인증서가 여러 번 나와도 하나, 암호화용은 뺀다. 앞의 BOM은 버린다.
    let xml = format!(
        "\u{feff}{}",
        metadata(&format!("{}{}", key(" use=\"signing\""), key("")))
    );
    let found = idp_metadata(&xml).unwrap();
    assert_eq!(found.entity_id, IDP);
    assert_eq!(found.sso_url, "https://idp/redirect");
    assert_eq!(found.certificates.len(), 1);
    assert!(VerifyKey::from_pem(&found.certificates[0]).is_ok());
    assert!(certificate_expiry(&found.certificates[0]).unwrap() > NOW);

    assert!(
        idp_metadata(&metadata(&key(" use=\"encryption\"")))
            .unwrap_err()
            .contains("0 signing certificates")
    );
    assert!(
        idp_metadata("<a/>")
            .unwrap_err()
            .contains("no identity provider")
    );
    // 우리 쪽 메타데이터를 잘못 붙여 넣은 것
    assert!(
        idp_metadata(&sp_metadata("urn:x", ACS))
            .unwrap_err()
            .contains("no identity provider")
    );
    let no_redirect = metadata(&key("")).replace(REDIRECT, "urn:other");
    assert!(
        idp_metadata(&no_redirect)
            .unwrap_err()
            .contains("HTTP-Redirect")
    );
}
