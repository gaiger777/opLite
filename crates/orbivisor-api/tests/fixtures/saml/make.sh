#!/bin/sh
# SAML 시험 자료(계획 193)를 xmlsec1로 만든다 — 우리 정규화·서명 확인을 다른 구현과 견준다. 이 폴더에서:
#   docker run --rm -v "$PWD":/w -w /w debian:trixie-slim sh make.sh
# 개인 키는 버린다(시험에는 인증서와 서명한 응답만 쓴다).
set -eu
apt-get -qq update >/dev/null && apt-get -qq install -y xmlsec1 openssl >/dev/null 2>&1
t=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -keyout $t/rsa.key -out rsa.pem -days 36500 -subj "/CN=idp rsa" 2>/dev/null
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout $t/p256.key -out p256.pem -days 36500 -subj "/CN=idp p256" 2>/dev/null
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes -keyout $t/p384.key -out p384.pem -days 36500 -subj "/CN=idp p384" 2>/dev/null
openssl req -x509 -newkey rsa:1024 -nodes -keyout $t/weak.key -out weak.pem -days 36500 -subj "/CN=idp weak" 2>/dev/null
# signature <ID> <서명 알고리즘> <해시 URI> [InclusiveNamespaces]
signature() {
  cat <<X
<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="$2"/><ds:Reference URI="#$1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#">${4:-}</ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="$3"/><ds:DigestValue/></ds:Reference></ds:SignedInfo><ds:SignatureValue/><ds:KeyInfo><ds:X509Data/></ds:KeyInfo></ds:Signature>
X
}
# sign <이름> <키> <서명한 요소>: $t/<이름>.xml → <이름>.xml
sign() { xmlsec1 --sign --privkey-pem "$t/$2.key,$2.pem" --id-attr:ID "$3" --output "$1.xml" "$t/$1.xml"; }
RSA=http://www.w3.org/2001/04/xmldsig-more#rsa-sha256; S256=http://www.w3.org/2001/04/xmlenc#sha256
P=urn:oasis:names:tc:SAML:2.0:protocol A=urn:oasis:names:tc:SAML:2.0:assertion
# Assertion 서명, 접두사와 줄바꿈이 많은 꼴(Okta처럼 PrefixList="xs"). 정규화가 다뤄야 하는 것을 모았다.
cat > $t/assertion-rsa.xml <<X
<?xml version="1.0" encoding="UTF-8"?>
<saml2p:Response xmlns:saml2p="$P" xmlns:xs="http://www.w3.org/2001/XMLSchema" ID="r1" Version="2.0" unused="1">
  <saml2:Issuer xmlns:saml2="$A">https://idp.example.com</saml2:Issuer>
  <saml2:Assertion xmlns:saml2="$A" Version="2.0" ID="a1" IssueInstant='2026-12-30T00:00:00Z'>
    <saml2:Issuer Format="z" xml:lang="en" a="tab&#9;quote&quot;lt&lt;nl&#10;cr&#13;">https://idp.example.com</saml2:Issuer>$(signature a1 $RSA $S256 '<ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs #default"/>')
    <saml2:Subject><saml2:NameID>admin<!-- cut -->@corp.example.com</saml2:NameID></saml2:Subject>
    <?note keep this?>
    <saml2:AttributeStatement
        xmlns:unusedns="urn:unused"><saml2:Attribute Name="groups"><saml2:AttributeValue
        xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="xs:string">R&amp;D &gt; <![CDATA[<ops> & "co"]]> 한글</saml2:AttributeValue></saml2:Attribute>
      <empty xmlns="urn:other"/><x xmlns=""><y b="2" a="1"/></x>
    </saml2:AttributeStatement>
  </saml2:Assertion>
</saml2p:Response>
X
sign assertion-rsa rsa "$A:Assertion"
# Response 서명(Keycloak 꼴), 기본 이름공간으로 적은 Assertion(Entra 꼴), SHA-512
cat > $t/response-rsa512.xml <<X
<samlp:Response xmlns:samlp="$P" xmlns:saml="$A" ID="r2" Version="2.0"><saml:Issuer>https://idp.example.com</saml:Issuer>$(signature r2 http://www.w3.org/2001/04/xmldsig-more#rsa-sha512 http://www.w3.org/2001/04/xmlenc#sha512)<Assertion xmlns="$A" ID="a2" Version="2.0"><Issuer>https://idp.example.com</Issuer><Subject><NameID>alice</NameID></Subject></Assertion></samlp:Response>
X
sign response-rsa512 rsa "$P:Response"
for c in 256 384; do
  h=$S256; [ $c = 384 ] && h=http://www.w3.org/2001/04/xmldsig-more#sha384
  cat > $t/assertion-p$c.xml <<X
<samlp:Response xmlns:samlp="$P" ID="r3" Version="2.0"><Assertion xmlns="$A" ID="a3" Version="2.0"><Issuer>https://idp.example.com</Issuer>$(signature a3 http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha$c $h)<Subject><NameID>bob</NameID></Subject></Assertion></samlp:Response>
X
  sign assertion-p$c p$c "$A:Assertion"
done
# 거절해야 하는 것: SHA-1, 1024비트 키
cat > $t/assertion-sha1.xml <<X
<samlp:Response xmlns:samlp="$P" ID="r4" Version="2.0"><Assertion xmlns="$A" ID="a4" Version="2.0"><Issuer>https://idp.example.com</Issuer>$(signature a4 http://www.w3.org/2000/09/xmldsig#rsa-sha1 http://www.w3.org/2000/09/xmldsig#sha1)<Subject><NameID>bob</NameID></Subject></Assertion></samlp:Response>
X
sign assertion-sha1 rsa "$A:Assertion"
rm -rf $t; ls -la
