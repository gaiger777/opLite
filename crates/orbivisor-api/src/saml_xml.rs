//! SAML 응답의 XML 서명 확인(계획 193 설계 §4). 전체 XML 서명 규격이 아니라 로그인에 쓰이는 한 꼴만 받는다: 서명은 확인할 요소의
//! 바로 아래에 있고(enveloped), `Reference`는 그 요소의 `ID` 하나, 정규화는 주석 없는 exclusive C14N, 해시와 서명은 SHA-256 이상.
//! 나머지는 모두 거절한다.
//!
//! [`verified`]는 확인한 **정규화 바이트**를 돌려준다. 부르는 쪽은 그것을 다시 파싱해 읽는다 — 서명 밖의 조각(서명 감싸기)이나 주석으로
//! 나뉜 글(이름 자르기)을 읽을 길이 없다. 응답이 들고 온 키(`KeyInfo`)는 보지 않는다.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::{digest, signature};
use roxmltree::{Document, Node, NodeType, ParsingOptions};

pub(crate) const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const EXC_C14N: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// 받는 XML의 노드 수와 깊이의 한도
const MAX_NODES: u32 = 10_000;
const MAX_DEPTH: usize = 64;
/// 문서에 나오는 이름공간 접두사의 가짓수와 길이, 한 요소의 속성 수의 한도. 파서와 정규화는 요소마다 접두사끼리·속성끼리 견주므로
/// 이것이 없으면 256 KiB로 CPU를 몇 분씩 묶을 수 있다(응답은 로그인하지 않은 누구나 보낸다).
const MAX_PREFIXES: usize = 64;
const MAX_PREFIX_LEN: usize = 64;
const MAX_ATTRIBUTES: usize = 128;
/// 서명을 확인하기 전에 정규화하는 `SignedInfo`의 노드 수의 한도(보통 서른 안팎)
const MAX_SIGNED_INFO_NODES: usize = 100;

/// 거절한 까닭(로그와 감사에만 남긴다)
pub(crate) type Reason = String;

/// XML을 읽는다. DTD(엔티티 정의)가 있거나 노드가 너무 많거나 깊으면 거절한다.
pub(crate) fn parse(xml: &str) -> Result<Document<'_>, Reason> {
    check_names(xml)?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..ParsingOptions::default()
    };
    let doc =
        Document::parse_with_options(xml, options).map_err(|e| format!("not valid XML: {e}"))?;
    // 뒤의 재귀(정규화)가 스택을 넘지 않게 깊이를 먼저 센다. 부모가 늘 자식보다 앞이라 한 번 훑으면 된다.
    let mut depth = vec![0usize];
    for node in doc.descendants().skip(1) {
        let d = node
            .parent()
            .map_or(0, |p| depth[p.id().get_usize()])
            .saturating_add(1);
        if d > MAX_DEPTH {
            return Err(format!(
                "the XML is nested deeper than {MAX_DEPTH} elements"
            ));
        }
        depth.push(d);
    }
    Ok(doc)
}

/// 파싱하기 전에 원본 글에서 접두사와 속성을 센다. 글이나 주석에 든 것도 세므로 넘치게 셀 수는 있어도 모자라게 세지는 않는다.
fn check_names(xml: &str) -> Result<(), Reason> {
    let mut prefixes = BTreeSet::new();
    for (at, xmlns) in xml.match_indices("xmlns") {
        let rest = &xml[at + xmlns.len()..];
        let end = rest
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        prefixes.insert(&rest[..end]);
        // 앞의 `:`까지 센다.
        if end > MAX_PREFIX_LEN + 1 || prefixes.len() > MAX_PREFIXES {
            return Err(format!(
                "the XML declares more than {MAX_PREFIXES} namespace prefixes, or one longer than {MAX_PREFIX_LEN} bytes"
            ));
        }
    }
    // 속성 값에는 `<`가 올 수 없으므로 한 요소의 속성은 모두 한 조각 안에 있다. 속성 하나에 따옴표가 둘이다.
    if xml
        .split('<')
        .any(|tag| tag.matches(['"', '\'']).count() > 2 * MAX_ATTRIBUTES)
    {
        return Err(format!(
            "an XML element has more than {MAX_ATTRIBUTES} attributes"
        ));
    }
    Ok(())
}

/// 이 이름공간과 이름의 바로 아래 요소들
pub(crate) fn children<'a, 'i>(
    node: Node<'a, 'i>,
    ns: &'static str,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |n| n.has_tag_name((ns, name)))
}

/// 바로 아래의 그 요소. 정확히 하나여야 한다.
pub(crate) fn only<'a, 'i>(
    node: Node<'a, 'i>,
    ns: &'static str,
    name: &'static str,
) -> Result<Node<'a, 'i>, Reason> {
    let mut found = children(node, ns, name);
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(format!("{} has no {name}", node.tag_name().name())),
        _ => Err(format!(
            "{} has more than one {name}",
            node.tag_name().name()
        )),
    }
}

/// 요소 안의 글(자식 요소가 있으면 거절). 주석으로 나뉜 조각도 모두 잇는다.
pub(crate) fn text(node: Node<'_, '_>) -> Result<String, Reason> {
    if node.children().any(|c| c.is_element()) {
        return Err(format!("{} must be plain text", node.tag_name().name()));
    }
    Ok(node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect())
}

fn base64_text(node: Node<'_, '_>) -> Result<Vec<u8>, Reason> {
    let compact: String = text(node)?.split_ascii_whitespace().collect();
    STANDARD
        .decode(compact)
        .map_err(|_| format!("{} is not base64", node.tag_name().name()))
}

/// IdP 인증서의 공개 키
#[derive(Debug, Clone)]
pub(crate) enum VerifyKey {
    /// PKCS#1 DER
    Rsa(Vec<u8>),
    /// 비압축 점
    P256(Vec<u8>),
    P384(Vec<u8>),
}

impl VerifyKey {
    /// PEM 인증서 하나의 키. RSA 2048비트 이상, ECDSA P-256·P-384만
    pub(crate) fn from_pem(pem: &str) -> Result<Self, Reason> {
        use x509_parser::public_key::PublicKey;
        let (_, block) = x509_parser::pem::parse_x509_pem(pem.as_bytes())
            .map_err(|_| "not a PEM certificate".to_string())?;
        let cert = block
            .parse_x509()
            .map_err(|e| format!("not a certificate: {e}"))?;
        let spki = cert.public_key();
        let bits = spki.subject_public_key.data.to_vec();
        match spki
            .parsed()
            .map_err(|e| format!("cannot read the public key: {e}"))?
        {
            PublicKey::RSA(rsa) if rsa.key_size() >= 2048 => Ok(Self::Rsa(bits)),
            PublicKey::RSA(rsa) => Err(format!(
                "the RSA key has {} bits; at least 2048 are needed",
                rsa.key_size()
            )),
            PublicKey::EC(_) if bits.len() == 65 => Ok(Self::P256(bits)),
            PublicKey::EC(_) if bits.len() == 97 => Ok(Self::P384(bits)),
            _ => Err("the key must be RSA, ECDSA P-256 or ECDSA P-384".into()),
        }
    }

    /// 이 서명 알고리즘(URI)으로 이 키가 한 서명인가. 알고리즘과 키 종류가 맞지 않으면 거짓
    fn verify(&self, algorithm: &str, message: &[u8], sig: &[u8]) -> bool {
        use signature::{UnparsedPublicKey, VerificationAlgorithm};
        let (key, alg): (&[u8], &'static dyn VerificationAlgorithm) = match (self, algorithm) {
            (Self::Rsa(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256") => {
                (k, &signature::RSA_PKCS1_2048_8192_SHA256)
            }
            (Self::Rsa(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384") => {
                (k, &signature::RSA_PKCS1_2048_8192_SHA384)
            }
            (Self::Rsa(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512") => {
                (k, &signature::RSA_PKCS1_2048_8192_SHA512)
            }
            (Self::P256(k), "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256") => {
                (k, &signature::ECDSA_P256_SHA256_FIXED)
            }
            (Self::P384(k), "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha384") => {
                (k, &signature::ECDSA_P384_SHA384_FIXED)
            }
            _ => return false,
        };
        UnparsedPublicKey::new(alg, key)
            .verify(message, sig)
            .is_ok()
    }
}

const SIGNATURE_ALGORITHMS: [&str; 5] = [
    "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256",
    "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384",
    "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512",
    "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256",
    "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha384",
];

fn digest_algorithm(uri: &str) -> Option<&'static digest::Algorithm> {
    match uri {
        "http://www.w3.org/2001/04/xmlenc#sha256" => Some(&digest::SHA256),
        "http://www.w3.org/2001/04/xmldsig-more#sha384" => Some(&digest::SHA384),
        "http://www.w3.org/2001/04/xmlenc#sha512" => Some(&digest::SHA512),
        _ => None,
    }
}

fn algorithm<'a>(node: Node<'a, '_>) -> &'a str {
    node.attribute("Algorithm").unwrap_or_default()
}

/// 서명한 요소 `element`를 확인하고 서명을 뺀 정규화 XML을 돌려준다. 서명이 없으면 `None`.
pub(crate) fn verified(
    doc: &Document<'_>,
    element: Node<'_, '_>,
    keys: &[VerifyKey],
) -> Result<Option<String>, Reason> {
    let mut signatures = children(element, DS, "Signature");
    let Some(sig) = signatures.next() else {
        return Ok(None);
    };
    if signatures.next().is_some() {
        return Err("more than one Signature in the same element".into());
    }

    // 1. SignedInfo의 서명. 정규화한 바이트를 확인하고, 뒤로는 그 바이트를 다시 파싱한 것만 읽는다.
    let info = only(sig, DS, "SignedInfo")?;
    if info.descendants().nth(MAX_SIGNED_INFO_NODES).is_some() {
        return Err("SignedInfo is too large".into());
    }
    let method = only(info, DS, "CanonicalizationMethod")?;
    if algorithm(method) != EXC_C14N {
        return Err(format!(
            "canonicalization {:?} is not supported (exclusive C14N without comments only)",
            algorithm(method)
        ));
    }
    let info = canonicalize(info, None, &inclusive_prefixes(method)?);
    let value = base64_text(only(sig, DS, "SignatureValue")?)?;
    let info = parse(&info)?;
    let info = info.root_element();
    let signature_method = algorithm(only(info, DS, "SignatureMethod")?);
    if !SIGNATURE_ALGORITHMS.contains(&signature_method) {
        return Err(format!(
            "signature algorithm {signature_method:?} is not accepted (RSA or ECDSA with SHA-256 or stronger)"
        ));
    }
    let signed = info.document().input_text().as_bytes();
    if !keys
        .iter()
        .any(|k| k.verify(signature_method, signed, &value))
    {
        return Err("the signature does not match any registered certificate".into());
    }

    // 2. 무엇을 서명했나: 이 요소의 ID 하나뿐이어야 한다.
    let id = element
        .attribute("ID")
        .filter(|id| !id.is_empty())
        .ok_or("the signed element has no ID")?;
    let same_id = doc
        .descendants()
        .flat_map(|n| n.attributes())
        .filter(|a| a.name().eq_ignore_ascii_case("id") && a.value() == id)
        .count();
    if same_id != 1 {
        return Err("the ID of the signed element is not unique".into());
    }
    let reference = only(info, DS, "Reference")?;
    if reference.attribute("URI").and_then(|u| u.strip_prefix('#')) != Some(id) {
        return Err("the signature is for another element".into());
    }

    // 3. 그 요소의 해시
    let mut prefixes = Vec::new();
    let (mut enveloped, mut canonical) = (false, false);
    for transform in children(only(reference, DS, "Transforms")?, DS, "Transform") {
        match algorithm(transform) {
            ENVELOPED if !enveloped && !canonical => enveloped = true,
            EXC_C14N if !canonical => {
                canonical = true;
                prefixes = inclusive_prefixes(transform)?;
            }
            other => return Err(format!("transform {other:?} is not accepted here")),
        }
    }
    if !enveloped || !canonical {
        return Err(
            "the signature must use the enveloped-signature and exclusive C14N transforms".into(),
        );
    }
    let method = algorithm(only(reference, DS, "DigestMethod")?);
    let hash = digest_algorithm(method).ok_or_else(|| {
        format!("digest algorithm {method:?} is not accepted (SHA-256 or stronger)")
    })?;
    let expected = base64_text(only(reference, DS, "DigestValue")?)?;
    let content = canonicalize(element, Some(sig), &prefixes);
    if digest::digest(hash, content.as_bytes()).as_ref() != expected {
        return Err("the signed content was changed (digest mismatch)".into());
    }
    Ok(Some(content))
}

/// exclusive C14N의 `InclusiveNamespaces PrefixList`(기본 이름공간 `#default`는 빈 글)
fn inclusive_prefixes(method: Node<'_, '_>) -> Result<Vec<String>, Reason> {
    let list = match children(method, EXC_C14N, "InclusiveNamespaces").next() {
        Some(n) => n.attribute("PrefixList").unwrap_or_default(),
        None => return Ok(Vec::new()),
    };
    let prefixes: BTreeSet<&str> = list
        .split_ascii_whitespace()
        .map(|p| if p == "#default" { "" } else { p })
        .collect();
    if prefixes.len() > MAX_PREFIXES {
        return Err(format!("PrefixList has more than {MAX_PREFIXES} prefixes"));
    }
    Ok(prefixes.into_iter().map(str::to_string).collect())
}

/// exclusive C14N(주석 없음, <https://www.w3.org/TR/xml-exc-c14n/>). `skip`(서명)은 뺀다.
fn canonicalize(node: Node<'_, '_>, skip: Option<Node<'_, '_>>, inclusive: &[String]) -> String {
    let mut out = String::new();
    write_node(&mut out, node, skip, inclusive, &BTreeMap::new());
    out
}

/// 원본에 적힌 접두사(없으면 빈 글). roxmltree는 이름공간 URI만 알려 주므로 원본 글에서 읽는다.
fn prefix(qname: &str) -> &str {
    qname.split_once(':').map_or("", |(p, _)| p)
}

/// 원본 `source`가 이름으로 시작할 때 그 이름(요소와 속성). roxmltree의 `range_qname`은 길이를 16비트에서 자르므로 쓰지 않는다.
fn qname(source: &str) -> &str {
    let end = source
        .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>' | '='))
        .unwrap_or(source.len());
    &source[..end]
}

fn write_node(
    out: &mut String,
    node: Node<'_, '_>,
    skip: Option<Node<'_, '_>>,
    inclusive: &[String],
    // 이미 쓴 이름공간 선언(접두사 → URI). 기본 이름공간은 빈 글
    rendered: &BTreeMap<String, String>,
) {
    if skip == Some(node) {
        return;
    }
    match node.node_type() {
        NodeType::Element => {}
        NodeType::Text => return escape_text(out, node.text().unwrap_or_default()),
        NodeType::PI => {
            let pi = node.pi().expect("a PI node");
            out.push_str("<?");
            out.push_str(pi.target);
            if let Some(value) = pi.value {
                out.push(' ');
                out.push_str(&value.replace('\r', "&#xD;"));
            }
            return out.push_str("?>");
        }
        NodeType::Comment | NodeType::Root => return,
    }
    let source = node.document().input_text();
    let name = qname(&source[node.range().start + 1..]);
    let mut attributes: Vec<(&str, &str, &str, &str)> = node
        .attributes()
        .map(|a| {
            let q = qname(&source[a.range().start..]);
            (a.namespace().unwrap_or_default(), a.name(), q, a.value())
        })
        .collect();
    attributes.sort_unstable_by_key(|(ns, name, ..)| (*ns, *name));

    // 이 요소가 눈에 띄게 쓰는 접두사와 PrefixList의 접두사
    let mut used: Vec<&str> = vec![prefix(name)];
    used.extend(
        attributes
            .iter()
            .map(|(_, _, q, _)| prefix(q))
            .filter(|p| !p.is_empty()),
    );
    let in_scope = |p: &str| {
        node.namespaces()
            .find(|n| n.name().unwrap_or_default() == p)
            .map(|n| n.uri())
    };
    used.extend(
        inclusive
            .iter()
            .map(String::as_str)
            .filter(|p| in_scope(p).is_some()),
    );
    let mut now = rendered.clone();
    let mut declare: BTreeMap<&str, &str> = BTreeMap::new();
    for p in used.into_iter().filter(|p| *p != "xml") {
        let uri = in_scope(p).unwrap_or_default();
        if now.get(p).map_or("", String::as_str) != uri {
            declare.insert(p, uri);
            now.insert(p.to_string(), uri.to_string());
        }
    }

    out.push('<');
    out.push_str(name);
    for (p, uri) in declare {
        out.push_str(if p.is_empty() { " xmlns" } else { " xmlns:" });
        out.push_str(p);
        out.push_str("=\"");
        escape_attribute(out, uri);
        out.push('"');
    }
    for (ns, local, q, value) in attributes {
        out.push(' ');
        if ns == XML_NS {
            out.push_str("xml:");
            out.push_str(local);
        } else {
            out.push_str(q);
        }
        out.push_str("=\"");
        escape_attribute(out, value);
        out.push('"');
    }
    out.push('>');
    for child in node.children() {
        write_node(out, child, skip, inclusive, &now);
    }
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

fn escape_text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

pub(crate) fn escape_attribute(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
#[path = "saml_xml_tests.rs"]
mod tests;
