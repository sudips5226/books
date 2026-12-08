//! Digital signatures: checking the signatures of a PDF and signing one.
//!
//! [`verify_signatures`] reads each signature field's signature (CMS, the
//! `adbe.pkcs7.detached` and `ETSI.CAdES.detached` kinds nearly every signer
//! writes) and checks that the signed bytes still hash to the digest the
//! signature holds, that the signature over it was made with the key of the
//! certificate it names (RSA PKCS #1 v1.5 or ECDSA P-256/P-384, SHA-1/2),
//! whether the signature covers the whole file or the file was changed
//! after it, and the certificate's subject, issuer and dates. Whether the
//! certificate is trusted (issued by an authority the reader trusts, not
//! revoked) is not checked: that needs a trust list.
//!
//! [`sign_pdf`] signs with a key and certificate from a PKCS #12 file
//! (.p12/.pfx): a new signature field, invisible or drawn in a box on a
//! page, and a PAdES baseline (B-B) signature over the whole file, written
//! as an incremental update so earlier signatures stay valid.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use lopdf::{Dictionary, Object, ObjectId, Stream, StringFormat};
use sha2::Digest;

use super::annots::{decode_text, text_string};
use super::fonts::deref;
use super::links::Geometry;
use super::{conform, load_lopdf};

// ---------------------------------------------------------------------------
// DER
// ---------------------------------------------------------------------------

mod der {
    /// A DER element: its tag, its content and all of its bytes.
    #[derive(Clone, Copy, Debug)]
    pub struct Tlv<'a> {
        pub tag: u8,
        pub content: &'a [u8],
        pub raw: &'a [u8],
    }

    /// The element at the start of `b` and what follows it.
    pub fn read(b: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
        let tag = *b.first()?;
        let first = *b.get(1)? as usize;
        let (len, head) = if first < 0x80 {
            (first, 2)
        } else {
            let n = first & 0x7f;
            if n == 0 || n > 4 || b.len() < 2 + n {
                return None;
            }
            (b[2..2 + n].iter().fold(0usize, |a, x| (a << 8) | *x as usize), 2 + n)
        };
        let end = head.checked_add(len)?;
        if end > b.len() {
            return None;
        }
        Some((Tlv { tag, content: &b[head..end], raw: &b[..end] }, &b[end..]))
    }

    /// The elements inside a constructed element.
    pub fn children(content: &[u8]) -> Vec<Tlv<'_>> {
        let mut out = Vec::new();
        let mut rest = content;
        while !rest.is_empty() {
            let Some((t, r)) = read(rest) else { break };
            out.push(t);
            rest = r;
        }
        out
    }

    pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        let n = content.len();
        if n < 0x80 {
            v.push(n as u8);
        } else {
            let bytes: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
            v.push(0x80 | bytes.len() as u8);
            v.extend(bytes);
        }
        v.extend_from_slice(content);
        v
    }

    pub fn seq(parts: &[&[u8]]) -> Vec<u8> {
        tlv(0x30, &parts.concat())
    }

    /// A SET OF: DER sorts its elements by their encoding.
    pub fn set_of(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
        parts.sort();
        tlv(0x31, &parts.concat())
    }

    pub fn oid(dotted: &str) -> Vec<u8> {
        let n: Vec<u64> = dotted.split('.').filter_map(|p| p.parse().ok()).collect();
        let mut body = vec![(n[0] * 40 + n[1]) as u8];
        for &x in &n[2..] {
            let mut chunk = vec![(x & 0x7f) as u8];
            let mut y = x >> 7;
            while y > 0 {
                chunk.push(0x80 | (y & 0x7f) as u8);
                y >>= 7;
            }
            chunk.reverse();
            body.extend(chunk);
        }
        tlv(0x06, &body)
    }

    /// An OID's content as dotted text.
    pub fn oid_text(content: &[u8]) -> String {
        let Some(&first) = content.first() else { return String::new() };
        let mut parts = vec![(first / 40).min(2) as u64, (first as u64).saturating_sub(40 * (first / 40).min(2) as u64)];
        let mut v = 0u64;
        for &b in &content[1..] {
            v = (v << 7) | (b & 0x7f) as u64;
            if b & 0x80 == 0 {
                parts.push(v);
                v = 0;
            }
        }
        parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(".")
    }

    pub fn octets(b: &[u8]) -> Vec<u8> {
        tlv(0x04, b)
    }

    pub fn int(v: u64) -> Vec<u8> {
        let mut b: Vec<u8> = v.to_be_bytes().into_iter().skip_while(|x| *x == 0).collect();
        if b.is_empty() || b[0] & 0x80 != 0 {
            b.insert(0, 0);
        }
        tlv(0x02, &b)
    }
}

const OID_DATA: &str = "1.2.840.113549.1.7.1";
const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
const OID_CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const OID_MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const OID_SIGNING_TIME: &str = "1.2.840.113549.1.9.5";
const OID_SIGNING_CERT_V2: &str = "1.2.840.113549.1.9.16.2.47";
const OID_SIGNING_CERT: &str = "1.2.840.113549.1.9.16.2.12";
const OID_TIMESTAMP_TOKEN: &str = "1.2.840.113549.1.9.16.2.14";
const OID_SHA256: &str = "2.16.840.1.101.3.4.2.1";
const OID_RSA: &str = "1.2.840.113549.1.1.1";
const OID_EC: &str = "1.2.840.10045.2.1";
const OID_P256: &str = "1.2.840.10045.3.1.7";
const OID_P384: &str = "1.3.132.0.34";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn of_oid(oid: &str) -> Option<Hash> {
        Some(match oid {
            "1.3.14.3.2.26" | "1.2.840.113549.1.1.5" | "1.2.840.10045.4.1" => Hash::Sha1,
            "2.16.840.1.101.3.4.2.1" | "1.2.840.113549.1.1.11" | "1.2.840.10045.4.3.2" => Hash::Sha256,
            "2.16.840.1.101.3.4.2.2" | "1.2.840.113549.1.1.12" | "1.2.840.10045.4.3.3" => Hash::Sha384,
            "2.16.840.1.101.3.4.2.3" | "1.2.840.113549.1.1.13" | "1.2.840.10045.4.3.4" => Hash::Sha512,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Hash::Sha1 => "SHA-1",
            Hash::Sha256 => "SHA-256",
            Hash::Sha384 => "SHA-384",
            Hash::Sha512 => "SHA-512",
        }
    }

    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut h = D::new();
            for p in parts {
                h.update(p);
            }
            h.finalize().to_vec()
        }
        match self {
            Hash::Sha1 => run::<sha1::Sha1>(parts),
            Hash::Sha256 => run::<sha2::Sha256>(parts),
            Hash::Sha384 => run::<sha2::Sha384>(parts),
            Hash::Sha512 => run::<sha2::Sha512>(parts),
        }
    }

    fn verify_rsa(self, key: &rsa::PublicKey, hashed: &[u8], sig: &[u8]) -> bool {
        use rsa::Pkcs1v15Sign;
        let scheme = match self {
            Hash::Sha1 => Pkcs1v15Sign::new::<sha1::Sha1>(),
            Hash::Sha256 => Pkcs1v15Sign::new::<sha2::Sha256>(),
            Hash::Sha384 => Pkcs1v15Sign::new::<sha2::Sha384>(),
            Hash::Sha512 => Pkcs1v15Sign::new::<sha2::Sha512>(),
        };
        key.verify(scheme, hashed, sig).is_ok()
    }
}

// ---------------------------------------------------------------------------
// Certificates
// ---------------------------------------------------------------------------

/// What a signature's certificate says.
#[derive(Clone, Debug, Default)]
pub struct CertInfo {
    /// The subject's common name (or the whole subject when it has none).
    pub subject: String,
    pub organization: String,
    pub issuer: String,
    /// Validity, as written ("2025-01-31 12:00:00 UTC").
    pub not_before: String,
    pub not_after: String,
    /// Issued by itself (no authority vouches for it).
    pub self_signed: bool,
}

/// The parts of an X.509 certificate a signature needs.
struct Cert<'a> {
    raw: &'a [u8],
    serial: Tlv<'a>,
    issuer: Tlv<'a>,
    subject: Tlv<'a>,
    spki: Tlv<'a>,
    validity: (String, String),
}

use der::Tlv;

fn parse_cert(raw: &[u8]) -> Option<Cert<'_>> {
    let (cert, _) = der::read(raw)?;
    let tbs = *der::children(cert.content).first()?;
    let mut f = der::children(tbs.content);
    if f.first()?.tag == 0xa0 {
        f.remove(0);
    }
    let validity = der::children(f.get(3)?.content);
    let time = |t: Option<&Tlv>| t.map(|t| asn1_time(t.tag, t.content)).unwrap_or_default();
    Some(Cert { raw: cert.raw, serial: *f.first()?, issuer: *f.get(2)?, subject: *f.get(4)?, spki: *f.get(5)?, validity: (time(validity.first()), time(validity.get(1))) })
}

/// UTCTime / GeneralizedTime → "YYYY-MM-DD HH:MM:SS UTC".
fn asn1_time(tag: u8, content: &[u8]) -> String {
    let s = String::from_utf8_lossy(content);
    let s = s.trim_end_matches('Z');
    let full = if tag == 0x17 {
        let yy: u32 = s.get(..2).and_then(|y| y.parse().ok()).unwrap_or(0);
        format!("{}{s}", if yy >= 50 { "19" } else { "20" })
    } else {
        s.to_string()
    };
    let g = |a: usize, b: usize| full.get(a..b).unwrap_or("00");
    format!("{}-{}-{} {}:{}:{} UTC", g(0, 4), g(4, 6), g(6, 8), g(8, 10), g(10, 12), g(12, 14))
}

/// The value of attribute `oid` in a Name (e.g. 2.5.4.3, the common name).
fn name_part(name: &Tlv, oid: &str) -> Option<String> {
    for rdn in der::children(name.content) {
        for atv in der::children(rdn.content) {
            let kids = der::children(atv.content);
            if kids.len() == 2 && kids[0].tag == 0x06 && der::oid_text(kids[0].content) == oid {
                let v = kids[1];
                return Some(if v.tag == 0x1e {
                    // BMPString: UTF-16.
                    let u: Vec<u16> = v.content.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                    String::from_utf16_lossy(&u)
                } else {
                    String::from_utf8_lossy(v.content).into_owned()
                });
            }
        }
    }
    None
}

fn name_text(name: &Tlv) -> String {
    let parts: Vec<String> = [("CN", "2.5.4.3"), ("O", "2.5.4.10"), ("OU", "2.5.4.11"), ("C", "2.5.4.6")]
        .iter()
        .filter_map(|(k, oid)| name_part(name, oid).map(|v| format!("{k}={v}")))
        .collect();
    parts.join(", ")
}

fn cert_info(c: &Cert) -> CertInfo {
    CertInfo {
        subject: name_part(&c.subject, "2.5.4.3").unwrap_or_else(|| name_text(&c.subject)),
        organization: name_part(&c.subject, "2.5.4.10").unwrap_or_default(),
        issuer: name_text(&c.issuer),
        not_before: c.validity.0.clone(),
        not_after: c.validity.1.clone(),
        self_signed: c.issuer.raw == c.subject.raw,
    }
}

/// The public key of a certificate, checking `sig` (made with `hash`) over `hashed`.
fn verify_with(c: &Cert, hash: Hash, hashed: &[u8], sig: &[u8]) -> Result<bool, String> {
    let alg = der::children(c.spki.content);
    let ids = alg.first().map(|a| der::children(a.content)).unwrap_or_default();
    let key_oid = ids.first().map(|o| der::oid_text(o.content)).unwrap_or_default();
    match key_oid.as_str() {
        OID_RSA => {
            use rsa::pkcs8::DecodePublicKey;
            let key = rsa::PublicKey::from_public_key_der(c.spki.raw).map_err(|e| format!("unreadable RSA key ({e})"))?;
            Ok(hash.verify_rsa(&key, hashed, sig))
        }
        OID_EC => {
            use p256::ecdsa::signature::hazmat::PrehashVerifier;
            let curve = ids.get(1).map(|o| der::oid_text(o.content)).unwrap_or_default();
            match curve.as_str() {
                OID_P256 => {
                    use p256::pkcs8::DecodePublicKey;
                    let key = p256::ecdsa::VerifyingKey::from_public_key_der(c.spki.raw).map_err(|e| format!("unreadable key ({e})"))?;
                    let s = p256::ecdsa::Signature::from_der(sig).map_err(|_| "unreadable ECDSA signature".to_string())?;
                    Ok(key.verify_prehash(hashed, &s).is_ok())
                }
                OID_P384 => {
                    use p384::pkcs8::DecodePublicKey;
                    let key = p384::ecdsa::VerifyingKey::from_public_key_der(c.spki.raw).map_err(|e| format!("unreadable key ({e})"))?;
                    let s = p384::ecdsa::Signature::from_der(sig).map_err(|_| "unreadable ECDSA signature".to_string())?;
                    Ok(key.verify_prehash(hashed, &s).is_ok())
                }
                other => Err(format!("elliptic curve {other} is not supported")),
            }
        }
        other => Err(format!("key type {other} is not supported")),
    }
}

// ---------------------------------------------------------------------------
// Checking signatures
// ---------------------------------------------------------------------------

/// A signature of a PDF, checked.
#[derive(Clone, Debug, Default)]
pub struct SignatureCheck {
    /// The signature field's full name.
    pub field: String,
    /// The page its widget is on (0-based), if it is visible.
    pub page: Option<usize>,
    /// Who signed, as the signature dictionary says (/Name) or else the certificate.
    pub signer: String,
    pub certificate: Option<CertInfo>,
    /// When, as the signature says (/M or the signing-time attribute).
    pub time: String,
    pub reason: String,
    pub location: String,
    pub sub_filter: String,
    /// The hash of the signed bytes is the one the signature holds.
    pub digest_ok: bool,
    /// The signature over it was made with the certificate's key.
    pub signature_ok: bool,
    /// The signature covers the whole file: nothing was added after it.
    pub covers_whole: bool,
    /// Updates written after this signature.
    pub later_updates: usize,
    pub hash: String,
    /// It carries a timestamp from a timestamp authority (not checked).
    pub timestamped: bool,
    /// Why it could not be checked, if it could not.
    pub problem: Option<String>,
}

impl SignatureCheck {
    /// The document is as it was signed (or only had updates after).
    pub fn valid(&self) -> bool {
        self.digest_ok && self.signature_ok && self.problem.is_none()
    }

    /// One line about it.
    pub fn summary(&self) -> String {
        let state = if let Some(p) = &self.problem {
            format!("cannot be checked: {p}")
        } else if !self.valid() {
            if self.digest_ok { "INVALID: the signature does not match the certificate" } else { "INVALID: the signed content was changed" }.to_string()
        } else if self.covers_whole {
            "valid, covers the whole document".to_string()
        } else {
            format!("valid for the document as signed; {} later update{} not covered", self.later_updates, if self.later_updates == 1 { " is" } else { "s are" })
        };
        let mut s = format!("{}: signed by {}", self.field, if self.signer.is_empty() { "(unknown)" } else { &self.signer });
        if !self.time.is_empty() {
            s.push_str(&format!(" on {}", self.time));
        }
        s.push_str(&format!(" — {state}"));
        s
    }
}

/// "D:20250131120000+01'00'" → "2025-01-31 12:00:00 +01:00".
fn pdf_date(d: &str) -> String {
    let d = d.trim().trim_start_matches("D:");
    let g = |a: usize, b: usize| d.get(a..b).filter(|s| !s.is_empty());
    let Some(y) = g(0, 4) else { return d.to_string() };
    let mut s = format!("{y}-{}-{} {}:{}:{}", g(4, 6).unwrap_or("01"), g(6, 8).unwrap_or("01"), g(8, 10).unwrap_or("00"), g(10, 12).unwrap_or("00"), g(12, 14).unwrap_or("00"));
    match d.get(14..15) {
        Some("Z") => s.push_str(" UTC"),
        Some(sign @ ("+" | "-")) => {
            let tz = d[15..].replace('\'', "");
            s.push_str(&format!(" {sign}{}:{}", tz.get(..2).unwrap_or("00"), tz.get(2..4).unwrap_or("00")));
        }
        _ => {}
    }
    s
}

/// The signature fields: (full name, field dictionary, its widget's page).
fn signature_fields(doc: &lopdf::Document) -> Vec<(String, Dictionary, Option<usize>)> {
    let mut out = Vec::new();
    let Some(form) = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok()).map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) else { return out };
    let Some(fields) = form.get(b"Fields").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) else { return out };
    let pages: std::collections::HashMap<ObjectId, usize> = doc.get_pages().into_iter().map(|(n, id)| (id, n as usize - 1)).collect();
    let mut stack: Vec<(Object, String, Option<Vec<u8>>)> = fields.iter().rev().map(|f| (f.clone(), String::new(), None)).collect();
    let mut guard = 0;
    while let Some((f, parent, ft_parent)) = stack.pop() {
        guard += 1;
        if guard > 10_000 {
            break;
        }
        let Ok(d) = deref(doc, &f).as_dict() else { continue };
        let name = d.get(b"T").ok().and_then(|t| t.as_str().ok()).map(decode_text).unwrap_or_default();
        let full = match (parent.is_empty(), name.is_empty()) {
            (true, _) => name.clone(),
            (false, true) => parent.clone(),
            (false, false) => format!("{parent}.{name}"),
        };
        let ft = d.get(b"FT").ok().and_then(|o| o.as_name().ok()).map(|n| n.to_vec()).or(ft_parent);
        if ft.as_deref() == Some(b"Sig") && d.has(b"V") {
            let mut page = d.get(b"P").ok().and_then(|o| o.as_reference().ok()).and_then(|p| pages.get(&p).copied());
            if page.is_none() {
                // The page whose /Annots holds the widget (the field itself, or a kid).
                let me = f.as_reference().ok();
                page = pages.iter().find(|(pid, _)| doc.get_dictionary(**pid).ok().and_then(|p| p.get(b"Annots").ok()).map(|a| deref(doc, a)).and_then(|a| a.as_array().ok()).is_some_and(|a| a.iter().any(|x| x.as_reference().ok() == me && me.is_some()))).map(|(_, n)| *n);
            }
            out.push((if full.is_empty() { "Signature".into() } else { full.clone() }, d.clone(), page));
        }
        if let Ok(kids) = d.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
            stack.extend(kids.iter().rev().map(|k| (k.clone(), full.clone(), ft.clone())));
        }
    }
    out
}

/// Checks the signatures of `input`.
pub fn verify_signatures(input: &Path, password: Option<&str>) -> anyhow::Result<Vec<SignatureCheck>> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = load_lopdf(&bytes, password)?;
    let mut out = Vec::new();
    for (field, d, page) in signature_fields(&doc) {
        let Some(v) = d.get(b"V").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()) else { continue };
        let text = |k: &[u8]| v.get(k).ok().map(|o| deref(&doc, o)).and_then(|o| o.as_str().ok()).map(decode_text).unwrap_or_default();
        let mut c = SignatureCheck {
            field,
            page,
            signer: text(b"Name"),
            time: {
                let m = text(b"M");
                if m.is_empty() { m } else { pdf_date(&m) }
            },
            reason: text(b"Reason"),
            location: text(b"Location"),
            sub_filter: v.get(b"SubFilter").ok().and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default(),
            ..Default::default()
        };
        check_one(&bytes, v, &doc, &mut c);
        out.push(c);
    }
    Ok(out)
}

fn check_one(bytes: &[u8], v: &Dictionary, doc: &lopdf::Document, c: &mut SignatureCheck) {
    let range: Vec<usize> = v.get(b"ByteRange").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).map(|a| a.iter().filter_map(|x| x.as_i64().ok()).map(|x| x.max(0) as usize).collect()).unwrap_or_default();
    let Some(contents) = v.get(b"Contents").ok().map(|o| deref(doc, o)).and_then(|o| o.as_str().ok()) else {
        c.problem = Some("it holds no signature".into());
        return;
    };
    if range.len() != 4 || range[0] != 0 || range[1] > range[2] || range[2].checked_add(range[3]).is_none_or(|e| e > bytes.len()) {
        c.problem = Some("its byte range does not fit the file".into());
        return;
    }
    // The gap is exactly the hex string of /Contents.
    if bytes.get(range[1]) != Some(&b'<') || bytes.get(range[2] - 1) != Some(&b'>') {
        c.problem = Some("its byte range does not leave out just the signature".into());
        return;
    }
    let end = range[2] + range[3];
    c.covers_whole = end == bytes.len() || bytes[end..].iter().all(|b| b.is_ascii_whitespace());
    if !c.covers_whole {
        let rest = &bytes[end..];
        c.later_updates = rest.windows(5).filter(|w| w == b"%%EOF").count().max(1);
    }
    if !matches!(c.sub_filter.as_str(), "adbe.pkcs7.detached" | "ETSI.CAdES.detached") {
        c.problem = Some(format!("signatures of kind {} are not supported", c.sub_filter));
        return;
    }
    let parts = [&bytes[..range[1]], &bytes[range[2]..end]];
    match check_cms(contents, &parts, c) {
        Ok(()) => {}
        Err(e) => c.problem = Some(e),
    }
}

/// Checks a detached CMS signature over `parts`.
fn check_cms(cms: &[u8], parts: &[&[u8]], c: &mut SignatureCheck) -> Result<(), String> {
    let bad = || "the signature cannot be read".to_string();
    let (ci, _) = der::read(cms).ok_or_else(bad)?;
    let ci = der::children(ci.content);
    if ci.len() < 2 || der::oid_text(ci[0].content) != OID_SIGNED_DATA {
        return Err("it is not a CMS signature".into());
    }
    let sd = der::children(ci[1].content);
    let sd = der::children(sd.first().ok_or_else(bad)?.content);
    let certs: Vec<Cert> = sd.iter().find(|t| t.tag == 0xa0).map(|t| der::children(t.content).iter().filter_map(|x| parse_cert(x.raw)).collect()).unwrap_or_default();
    let infos = sd.iter().rev().find(|t| t.tag == 0x31).ok_or_else(bad)?;
    let si = *der::children(infos.content).first().ok_or_else(|| "the signature has no signer".to_string())?;
    let f = der::children(si.content);
    // version, sid, digestAlgorithm, [0] signedAttrs?, signatureAlgorithm, signature, [1]?
    let sid = *f.get(1).ok_or_else(bad)?;
    let digest_alg = der::children(f.get(2).ok_or_else(bad)?.content).first().map(|o| der::oid_text(o.content)).unwrap_or_default();
    let hash = Hash::of_oid(&digest_alg).ok_or_else(|| format!("digest {digest_alg} is not supported"))?;
    c.hash = hash.name().into();
    let mut i = 3;
    let attrs = f.get(i).filter(|t| t.tag == 0xa0).copied();
    if attrs.is_some() {
        i += 1;
    }
    let sig_alg = der::children(f.get(i).ok_or_else(bad)?.content).first().map(|o| der::oid_text(o.content)).unwrap_or_default();
    if sig_alg == "1.2.840.113549.1.1.10" {
        return Err("RSA-PSS signatures are not supported".into());
    }
    let signature = f.get(i + 1).filter(|t| t.tag == 0x04).ok_or_else(bad)?.content;
    if let Some(u) = f.get(i + 2).filter(|t| t.tag == 0xa1) {
        c.timestamped = der::children(u.content).iter().any(|a| der::children(a.content).first().is_some_and(|o| der::oid_text(o.content) == OID_TIMESTAMP_TOKEN));
    }
    // The signer's certificate: by issuer and serial number, else by key id, else the first.
    let signer = if sid.tag == 0x30 {
        let s = der::children(sid.content);
        certs.iter().find(|ce| s.len() == 2 && ce.issuer.raw == s[0].raw && ce.serial.raw == s[1].raw)
    } else {
        None
    }
    .or(certs.first())
    .ok_or_else(|| "the signature holds no certificate".to_string())?;
    let info = cert_info(signer);
    if c.signer.is_empty() {
        c.signer = info.subject.clone();
    }
    c.certificate = Some(info);

    let data_hash = hash.digest(parts);
    let signed: Vec<u8> = match attrs {
        Some(a) => {
            let mut digest = None;
            let mut cert_bound = true;
            for attr in der::children(a.content) {
                let k = der::children(attr.content);
                let (Some(oid), Some(vals)) = (k.first(), k.get(1)) else { continue };
                let first = der::children(vals.content).first().copied();
                match der::oid_text(oid.content).as_str() {
                    OID_MESSAGE_DIGEST => digest = first.map(|v| v.content.to_vec()),
                    OID_SIGNING_TIME if c.time.is_empty() => c.time = first.map(|v| asn1_time(v.tag, v.content)).unwrap_or_default(),
                    // The certificate the signer meant: its hash is signed.
                    o @ (OID_SIGNING_CERT | OID_SIGNING_CERT_V2) => cert_bound = first.is_some_and(|v| cert_id_matches(v, signer, o == OID_SIGNING_CERT)),
                    _ => {}
                }
            }
            if !cert_bound {
                return Err("the certificate is not the one the signer named".into());
            }
            c.digest_ok = digest.as_deref() == Some(data_hash.as_slice());
            // Signed as a SET OF, not as the [0] it is stored with.
            let mut s = a.raw.to_vec();
            s[0] = 0x31;
            s
        }
        None => {
            c.digest_ok = true;
            Vec::new()
        }
    };
    let hashed = if attrs.is_some() { hash.digest(&[&signed]) } else { data_hash };
    c.signature_ok = verify_with(signer, hash, &hashed, signature)?;
    if attrs.is_none() && !c.signature_ok {
        c.digest_ok = false;
    }
    Ok(())
}

/// Whether a SigningCertificate(V2) value names `cert` (by the hash of its
/// first ESSCertID).
fn cert_id_matches(value: Tlv, cert: &Cert, v1: bool) -> bool {
    let Some(ids) = der::children(value.content).first().copied() else { return false };
    let Some(id) = der::children(ids.content).first().copied() else { return false };
    let f = der::children(id.content);
    let (hash, digest) = if v1 {
        (Hash::Sha1, f.first())
    } else if f.first().is_some_and(|t| t.tag == 0x30) {
        // hashAlgorithm given (the default is SHA-256).
        let alg = der::children(f[0].content).first().map(|o| der::oid_text(o.content)).unwrap_or_default();
        match Hash::of_oid(&alg) {
            Some(h) => (h, f.get(1)),
            None => return false,
        }
    } else {
        (Hash::Sha256, f.first())
    };
    digest.is_some_and(|d| d.tag == 0x04 && d.content == hash.digest(&[cert.raw]).as_slice())
}

// ---------------------------------------------------------------------------
// Signing
// ---------------------------------------------------------------------------

/// How to sign.
#[derive(Clone, Debug, Default)]
pub struct SignOptions {
    /// The key and certificate: a PKCS #12 file (.p12 or .pfx).
    pub certificate: PathBuf,
    pub certificate_password: String,
    /// The new signature field's name (default "Signature1", "Signature2" …).
    pub field: Option<String>,
    pub reason: String,
    pub location: String,
    pub contact: String,
    /// Where to show it: page (0-based) and box (x, y, w, h as fractions
    /// of the displayed page, from the top left). None: invisible.
    pub visible: Option<(usize, [f32; 4])>,
}

enum Key {
    Rsa(Box<rsa::PrivateKey>),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
}

impl Key {
    fn from_pkcs8(der: &[u8]) -> anyhow::Result<Key> {
        use p256::pkcs8::DecodePrivateKey;
        if let Ok(k) = <rsa::PrivateKey as rsa::pkcs8::DecodePrivateKey>::from_pkcs8_der(der) {
            return Ok(Key::Rsa(Box::new(k)));
        }
        if let Ok(k) = p256::ecdsa::SigningKey::from_pkcs8_der(der) {
            return Ok(Key::P256(k));
        }
        if let Ok(k) = <p384::ecdsa::SigningKey as p384::pkcs8::DecodePrivateKey>::from_pkcs8_der(der) {
            return Ok(Key::P384(k));
        }
        bail!("the key is not RSA or ECDSA P-256/P-384")
    }

    /// The signature algorithm's identifier and the signature over a SHA-256 hash.
    fn sign(&self, hashed: &[u8]) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
        use p256::ecdsa::signature::hazmat::PrehashSigner;
        Ok(match self {
            Key::Rsa(k) => (der::seq(&[&der::oid(OID_RSA), &[0x05, 0x00]]), k.sign(rsa::Pkcs1v15Sign::new::<sha2::Sha256>(), hashed).map_err(|e| anyhow!("RSA signing failed: {e}"))?),
            Key::P256(k) => {
                let s: p256::ecdsa::Signature = k.sign_prehash(hashed).map_err(|e| anyhow!("ECDSA signing failed: {e}"))?;
                (der::seq(&[&der::oid("1.2.840.10045.4.3.2")]), s.to_der().as_bytes().to_vec())
            }
            Key::P384(k) => {
                let s: p384::ecdsa::Signature = k.sign_prehash(hashed).map_err(|e| anyhow!("ECDSA signing failed: {e}"))?;
                (der::seq(&[&der::oid("1.2.840.10045.4.3.2")]), s.to_der().as_bytes().to_vec())
            }
        })
    }
}

/// The signer's key and certificates (the signer's first) from a PKCS #12 file.
fn load_identity(path: &Path, password: &str) -> anyhow::Result<(Key, Vec<Vec<u8>>)> {
    let data = std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    let store = p12_keystore::KeyStore::from_pkcs12(&data, password, p12_keystore::Pkcs12ImportPolicy::Relaxed).map_err(|e| anyhow!("could not open {} (wrong password?): {e}", path.display()))?;
    for (_, entry) in store.entries() {
        if let p12_keystore::KeyStoreEntry::PrivateKeyChain(chain) = entry {
            let key = Key::from_pkcs8(chain.key().as_der())?;
            let certs: Vec<Vec<u8>> = chain.certs().iter().map(|c| c.as_der().to_vec()).collect();
            if certs.is_empty() {
                bail!("{} has a key but no certificate", path.display());
            }
            return Ok((key, certs));
        }
    }
    bail!("{} holds no key with its certificate", path.display())
}

/// A detached CMS SignedData (PAdES B-B) over a SHA-256 hash.
fn build_cms(key: &Key, certs: &[Vec<u8>], data_hash: &[u8]) -> anyhow::Result<Vec<u8>> {
    let cert = parse_cert(&certs[0]).ok_or_else(|| anyhow!("the certificate cannot be read"))?;
    let sha256 = der::seq(&[&der::oid(OID_SHA256)]);
    let attr = |oid: &str, value: Vec<u8>| der::seq(&[&der::oid(oid), &der::set_of(vec![value])]);
    let cert_hash = Hash::Sha256.digest(&[cert.raw]);
    // ESSCertIDv2 with SHA-256 (the default, so left out) and the issuer and serial.
    let issuer_serial = der::seq(&[&der::seq(&[&der::tlv(0xa4, cert.issuer.raw)]), cert.serial.raw]);
    let ess = der::seq(&[&der::seq(&[&der::seq(&[&der::octets(&cert_hash), &issuer_serial])])]);
    let attrs = vec![attr(OID_CONTENT_TYPE, der::oid(OID_DATA)), attr(OID_MESSAGE_DIGEST, der::octets(data_hash)), attr(OID_SIGNING_CERT_V2, ess)];
    let signed_set = der::set_of(attrs);
    let (sig_alg, signature) = key.sign(&Hash::Sha256.digest(&[&signed_set]))?;
    let mut signed_attrs = signed_set.clone();
    signed_attrs[0] = 0xa0;
    let signer_info = der::seq(&[&der::int(1), &der::seq(&[cert.issuer.raw, cert.serial.raw]), &sha256, &signed_attrs, &sig_alg, &der::octets(&signature)]);
    let certs_field = der::tlv(0xa0, &certs.concat());
    let signed_data = der::seq(&[&der::int(1), &der::set_of(vec![sha256.clone()]), &der::seq(&[&der::oid(OID_DATA)]), &certs_field, &der::set_of(vec![signer_info])]);
    Ok(der::seq(&[&der::oid(OID_SIGNED_DATA), &der::tlv(0xa0, &signed_data)]))
}

/// "D:YYYYMMDDHHmmSSZ" for now (or SOURCE_DATE_EPOCH).
fn pdf_now() -> String {
    conform::now().0
}

/// Text in the PDF encoding of a WinAnsi font (unknown letters as "?").
fn winansi(doc: &lopdf::Document, font: &Dictionary, text: &str) -> Vec<u8> {
    let Ok(enc) = font.get_font_encoding(doc) else { return text.bytes().collect() };
    text.chars()
        .map(|c| {
            let b = enc.string_to_bytes(&c.to_string());
            if b.len() == 1 && enc.bytes_to_string(&b).ok().as_deref() == Some(c.to_string().as_str()) { b[0] } else { b'?' }
        })
        .collect()
}

fn pdf_literal(b: &[u8]) -> String {
    let mut s = String::from("(");
    for &c in b {
        match c {
            b'(' | b')' | b'\\' => {
                s.push('\\');
                s.push(c as char);
            }
            0x20..=0x7e => s.push(c as char),
            _ => s.push_str(&format!("\\{c:03o}")),
        }
    }
    s.push(')');
    s
}

/// The visible signature's appearance: who signed, when and why, fitted
/// into a w × h box (as shown, upright).
fn appearance(doc: &mut lopdf::Document, lines: &[String], w: f64, h: f64, rot: i64) -> anyhow::Result<ObjectId> {
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    font.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    let encoded: Vec<Vec<u8>> = lines.iter().map(|l| winansi(doc, &font, l)).collect();
    // Measured with the font that stands in for Helvetica.
    let measure = super::fonts::fallback_font("Helvetica", "Helvetica", false, false, false, false, "", None).map(|(_, f)| f);
    let width = |l: &str| -> f64 { l.chars().map(|c| measure.as_ref().and_then(|f| f.advance(c)).unwrap_or(0.55) as f64).sum() };
    let widest = lines.iter().map(|l| width(l)).fold(0.0, f64::max).max(1.0);
    let pad = (h.min(w) * 0.06).clamp(1.0, 6.0);
    let size = ((h - 2.0 * pad) / (lines.len().max(1) as f64 * 1.2)).min((w - 2.0 * pad) / widest).clamp(2.0, 11.0);
    let font_id = doc.add_object(font);
    // Embedded where an installed font can stand in (PDF/A and PDF/UA need it).
    let _ = super::fonts::embed_simple_font(doc, font_id);
    let mut ops = format!("q 0.2 0.3 0.6 RG 0.75 w {:.2} {:.2} {:.2} {:.2} re S Q\nBT /F1 {size:.2} Tf 0.1 0.15 0.35 rg\n", 0.375, 0.375, w - 0.75, h - 0.75);
    let block = lines.len() as f64 * size * 1.2;
    let mut y = h - (h - block) / 2.0 - size;
    for l in &encoded {
        ops.push_str(&format!("1 0 0 1 {pad:.2} {y:.2} Tm {} Tj\n", pdf_literal(l)));
        y -= size * 1.2;
    }
    ops.push_str("ET\n");
    let mut res = Dictionary::new();
    let mut fonts = Dictionary::new();
    fonts.set("F1", font_id);
    res.set("Font", fonts);
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"XObject".to_vec()));
    d.set("Subtype", Object::Name(b"Form".to_vec()));
    d.set("BBox", Object::Array(vec![0.into(), 0.into(), Object::Real(w as f32), Object::Real(h as f32)]));
    d.set("Resources", res);
    // Drawn upright on a turned page.
    let m: [i64; 4] = match rot {
        90 => [0, 1, -1, 0],
        180 => [-1, 0, 0, -1],
        270 => [0, -1, 1, 0],
        _ => [1, 0, 0, 1],
    };
    if rot != 0 {
        d.set("Matrix", Object::Array(m.iter().map(|v| Object::Integer(*v)).chain([0.into(), 0.into()]).collect()));
    }
    let mut s = Stream::new(d, ops.into_bytes());
    let _ = s.compress();
    Ok(doc.add_object(s))
}

/// Room for the signature: the certificates and the signature with margin.
fn contents_size(certs: &[Vec<u8>]) -> usize {
    (certs.iter().map(Vec::len).sum::<usize>() + 4096).next_multiple_of(1024)
}

const RANGE_PLACEHOLDER: i64 = 9_999_999_999;

/// Signs `input` and writes it to `output` (an incremental update: earlier
/// signatures stay valid). Returns the check of the new signature.
pub fn sign_pdf(input: &Path, password: Option<&str>, output: &Path, opts: &SignOptions) -> anyhow::Result<SignatureCheck> {
    let (key, certs) = load_identity(&opts.certificate, &opts.certificate_password)?;
    let cert = parse_cert(&certs[0]).ok_or_else(|| anyhow!("the certificate cannot be read"))?;
    let info = cert_info(&cert);
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let prev = load_lopdf(&bytes, password)?;
    if prev.trailer.has(b"Encrypt") || password.is_some_and(|p| !p.is_empty()) {
        bail!("encrypted PDFs cannot be signed here; remove the password first");
    }
    let mut doc = prev.clone();
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();

    // An empty signature field named by the caller, or a new field.
    let all = super::fields::form_fields(&doc);
    let wanted = opts.field.as_deref().map(str::trim).filter(|f| !f.is_empty());
    let empty_field = match wanted.and_then(|f| all.iter().find(|e| e.0 == f)) {
        Some(e) if e.2 != b"Sig" => bail!("there is already a field named {} (not a signature field)", e.0),
        Some(e) if doc.get_dictionary(e.1).is_ok_and(|d| d.has(b"V")) => bail!("{} is already signed", e.0),
        Some(e) => Some(e.1),
        None => None,
    };
    let field = match wanted {
        Some(f) => f.to_string(),
        None => (1..).map(|n| format!("Signature{n}")).find(|n| !all.iter().any(|e| &e.0 == n)).unwrap_or_else(|| "Signature".into()),
    };

    // The signature dictionary, with room for the signature.
    let room = contents_size(&certs);
    let mut v = Dictionary::new();
    v.set("Type", Object::Name(b"Sig".to_vec()));
    v.set("Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    v.set("SubFilter", Object::Name(b"ETSI.CAdES.detached".to_vec()));
    v.set("ByteRange", Object::Array(vec![0.into(), RANGE_PLACEHOLDER.into(), RANGE_PLACEHOLDER.into(), RANGE_PLACEHOLDER.into()]));
    v.set("Contents", Object::String(vec![0; room], StringFormat::Hexadecimal));
    v.set("M", Object::string_literal(pdf_now()));
    v.set("Name", text_string(&info.subject));
    for (k, val) in [("Reason", &opts.reason), ("Location", &opts.location), ("ContactInfo", &opts.contact)] {
        if !val.trim().is_empty() {
            v.set(k, text_string(val.trim()));
        }
    }
    let v_id = doc.add_object(v);

    // What a visible signature says.
    let mut lines = vec![format!("Digitally signed by {}", info.subject)];
    if !info.organization.is_empty() && info.organization != info.subject {
        lines.push(info.organization.clone());
    }
    lines.push(format!("Date: {}", pdf_date(&pdf_now())));
    if !opts.reason.trim().is_empty() {
        lines.push(format!("Reason: {}", opts.reason.trim()));
    }
    if !opts.location.trim().is_empty() {
        lines.push(format!("Location: {}", opts.location.trim()));
    }
    let invisible = |doc: &mut lopdf::Document| {
        let mut empty = Stream::new(Dictionary::new(), Vec::new());
        empty.dict.set("Type", Object::Name(b"XObject".to_vec()));
        empty.dict.set("Subtype", Object::Name(b"Form".to_vec()));
        empty.dict.set("BBox", Object::Array(vec![0.into(), 0.into(), 0.into(), 0.into()]));
        doc.add_object(empty)
    };

    if let Some(fid) = empty_field {
        // Signed in place: its widget (the field itself or its first kid) keeps its box.
        let fd = doc.get_dictionary(fid)?.clone();
        let widget = if fd.has(b"Rect") { fid } else { fd.get(b"Kids").ok().map(|k| deref(&doc, k)).and_then(|k| k.as_array().ok()).and_then(|k| k.first()).and_then(|k| k.as_reference().ok()).ok_or_else(|| anyhow!("{field} has no place on a page"))? };
        let wd = doc.get_dictionary(widget)?.clone();
        let rect: Vec<f64> = wd.get(b"Rect").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_array().ok()).map(|a| a.iter().filter_map(|x| super::fonts::obj_num(&doc, x)).collect()).unwrap_or_default();
        let page_id = wd.get(b"P").ok().and_then(|o| o.as_reference().ok()).filter(|p| page_ids.contains(p)).or_else(|| {
            page_ids.iter().copied().find(|p| doc.get_dictionary(*p).ok().and_then(|d| d.get(b"Annots").ok()).map(|a| deref(&doc, a)).and_then(|a| a.as_array().ok()).is_some_and(|a| a.iter().any(|x| x.as_reference().ok() == Some(widget))))
        });
        let (w, h) = if rect.len() == 4 { ((rect[2] - rect[0]).abs(), (rect[3] - rect[1]).abs()) } else { (0.0, 0.0) };
        let ap = match page_id {
            Some(pid) if w >= 4.0 && h >= 4.0 => {
                let rot = Geometry::of(&doc, pid).rotation();
                let (bw, bh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
                appearance(&mut doc, &lines, bw, bh, rot)?
            }
            _ => invisible(&mut doc),
        };
        doc.get_dictionary_mut(fid)?.set("V", v_id);
        let wm = doc.get_dictionary_mut(widget)?;
        let mut apd = Dictionary::new();
        apd.set("N", ap);
        wm.set("AP", apd);
        let flags = wm.get(b"F").ok().and_then(|o| o.as_i64().ok()).unwrap_or(4);
        wm.set("F", flags | 128);
        if !fd.has(b"TU") {
            doc.get_dictionary_mut(fid)?.set("TU", text_string(&format!("Digital signature of {}", info.subject)));
        }
    } else {
        // A new field and its widget (one object), on the page.
        let (page, rect, ap) = match opts.visible {
            Some((p, r)) => {
                let pid = *page_ids.get(p).ok_or_else(|| anyhow!("there is no page {}", p + 1))?;
                let g = Geometry::of(&doc, pid);
                let u = g.to_user(r);
                let (w, h) = (u[2] - u[0], u[3] - u[1]);
                if w < 4.0 || h < 4.0 {
                    bail!("the signature box is too small");
                }
                let rot = g.rotation();
                let (bw, bh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
                (p, u, appearance(&mut doc, &lines, bw, bh, rot)?)
            }
            None => (0, [0.0; 4], invisible(&mut doc)),
        };
        let page_id = *page_ids.get(page).ok_or_else(|| anyhow!("the document has no pages"))?;
        let mut w = Dictionary::new();
        w.set("Type", Object::Name(b"Annot".to_vec()));
        w.set("Subtype", Object::Name(b"Widget".to_vec()));
        w.set("FT", Object::Name(b"Sig".to_vec()));
        w.set("T", text_string(&field));
        w.set("TU", text_string(&format!("Digital signature of {}", info.subject)));
        w.set("V", v_id);
        w.set("Rect", Object::Array(rect.iter().map(|x| Object::Real(*x as f32)).collect()));
        w.set("P", page_id);
        // Printed and locked; an invisible one is also hidden.
        w.set("F", if opts.visible.is_some() { 132i64 } else { 134i64 });
        let mut apd = Dictionary::new();
        apd.set("N", ap);
        w.set("AP", apd);
        let w_id = doc.add_object(w);
        super::fields::add_to_page(&mut doc, page_id, w_id)?;
        super::fields::with_form(&mut doc, |doc, form| super::fields::add_to_fields(doc, form, w_id))?;
    }
    // A signed document: appended to only.
    super::fields::with_form(&mut doc, |_, form| {
        let flags = form.get(b"SigFlags").ok().and_then(|o| o.as_i64().ok()).unwrap_or(0);
        form.set("SigFlags", flags | 3);
    })?;
    conform::touch(&mut doc);

    // Written as an update, then the byte range and the signature filled in.
    let mut out = incremental(bytes, prev, doc)?;
    let (range_at, range_len) = find_range(&out).ok_or_else(|| anyhow!("the signature's byte range could not be placed"))?;
    let hex_at = find_contents(&out, room).ok_or_else(|| anyhow!("the signature's place could not be found"))?;
    let hex_end = hex_at + 2 * room + 2;
    let range = format!("[0 {hex_at} {hex_end} {}]", out.len() - hex_end);
    if range.len() > range_len {
        bail!("the signature's byte range does not fit");
    }
    let padded = format!("{range}{}", " ".repeat(range_len - range.len()));
    out[range_at..range_at + range_len].copy_from_slice(padded.as_bytes());
    let data_hash = Hash::Sha256.digest(&[&out[..hex_at], &out[hex_end..]]);
    let cms = build_cms(&key, &certs, &data_hash)?;
    if cms.len() > room {
        bail!("the signature is larger than the room left for it");
    }
    let hex: String = cms.iter().map(|b| format!("{b:02X}")).collect();
    out[hex_at + 1..hex_at + 1 + hex.len()].copy_from_slice(hex.as_bytes());
    std::fs::write(output, &out).with_context(|| format!("could not write {}", output.display()))?;
    let checks = verify_signatures(output, password)?;
    checks.into_iter().find(|c| c.field == field).ok_or_else(|| anyhow!("the new signature cannot be read back"))
}

/// The update as bytes: only an incremental update keeps earlier signatures.
fn incremental(bytes: Vec<u8>, prev: lopdf::Document, doc: lopdf::Document) -> anyhow::Result<Vec<u8>> {
    let changed: Vec<(ObjectId, Object)> = doc.objects.iter().filter(|(id, o)| prev.objects.get(id) != Some(o)).map(|(id, o)| (*id, o.clone())).collect();
    let info = doc.trailer.get(b"Info").ok().filter(|i| prev.trailer.get(b"Info").ok() != Some(*i)).cloned();
    let max_id = doc.max_id;
    let mut inc = lopdf::IncrementalDocument::create_from(bytes, prev);
    for (id, o) in changed {
        inc.new_document.set_object(id, o);
    }
    if let Some(info) = info {
        inc.new_document.trailer.set("Info", info);
    }
    inc.new_document.max_id = inc.new_document.max_id.max(max_id);
    let mut out = Vec::new();
    inc.save_to(&mut out).map_err(|e| anyhow!("the signed update could not be written ({e})"))?;
    Ok(out)
}

/// Where the placeholder byte range is (from its "[" to its "]").
fn find_range(b: &[u8]) -> Option<(usize, usize)> {
    let key = b"/ByteRange";
    let mut from = 0;
    while let Some(i) = b[from..].windows(key.len()).position(|w| w == key).map(|i| i + from) {
        let open = i + key.len() + b[i + key.len()..].iter().position(|c| *c == b'[')?;
        let close = open + b[open..].iter().position(|c| *c == b']')?;
        let inner = String::from_utf8_lossy(&b[open + 1..close]);
        let nums: Vec<&str> = inner.split_whitespace().collect();
        if nums == ["0", "9999999999", "9999999999", "9999999999"] {
            return Some((open, close + 1 - open));
        }
        from = close;
    }
    None
}

/// Where the placeholder signature is (its "<").
fn find_contents(b: &[u8], room: usize) -> Option<usize> {
    let mut want = Vec::with_capacity(2 * room + 2);
    want.push(b'<');
    want.extend(std::iter::repeat_n(b'0', 2 * room));
    want.push(b'>');
    b.windows(want.len()).rposition(|w| w == want.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_round_trips() {
        let o = der::oid("1.2.840.113549.1.9.16.2.47");
        let (t, rest) = der::read(&o).unwrap();
        assert!(rest.is_empty() && t.tag == 0x06);
        assert_eq!(der::oid_text(t.content), "1.2.840.113549.1.9.16.2.47");
        let big = der::octets(&[7u8; 300]);
        let (t, _) = der::read(&big).unwrap();
        assert_eq!(t.content.len(), 300);
        assert_eq!(der::int(128), vec![0x02, 0x02, 0x00, 0x80]);
        // A SET OF is sorted.
        assert_eq!(der::set_of(vec![vec![0x04, 0x01, 0x02], vec![0x02, 0x01, 0x01]]), vec![0x31, 0x06, 0x02, 0x01, 0x01, 0x04, 0x01, 0x02]);
        assert_eq!(asn1_time(0x17, b"250131120000Z"), "2025-01-31 12:00:00 UTC");
        assert_eq!(pdf_date("D:20250131120000+01'00'"), "2025-01-31 12:00:00 +01:00");
    }

    /// A real signature, then damaged copies of it: checking gives an
    /// answer or an error, never a panic, and never "valid".
    #[test]
    fn damaged_signatures_are_not_valid() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for p12 in ["signer-rsa.p12", "signer-ec.p12"] {
            let (key, certs) = load_identity(&fixtures.join(p12), "test").unwrap();
            let data = b"the signed bytes";
            let cms = build_cms(&key, &certs, &Hash::Sha256.digest(&[data])).unwrap();
            let mut c = SignatureCheck::default();
            check_cms(&cms, &[data], &mut c).unwrap();
            assert!(c.digest_ok && c.signature_ok, "{p12}");
            let mut c = SignatureCheck::default();
            check_cms(&cms, &[b"other bytes"], &mut c).unwrap();
            assert!(!c.digest_ok, "{p12}");
            let mut rng = crate::robustness::Rng::new(7);
            for _ in 0..400 {
                let mut bad = cms.clone();
                for _ in 0..1 + rng.below(3) {
                    let i = rng.below(bad.len());
                    match rng.below(3) {
                        0 => bad[i] ^= 1 << rng.below(8),
                        1 => bad.truncate(i.max(1)),
                        _ => bad[i] = rng.below(256) as u8,
                    }
                }
                let mut c = SignatureCheck::default();
                let r = check_cms(&bad, &[data], &mut c);
                if bad != cms && r.is_ok() && c.digest_ok && c.signature_ok {
                    // Only what is not signed (the version, the list of
                    // digests) may change and still check: never the
                    // certificate or the signed attributes.
                    let has = |part: &[u8]| bad.windows(part.len()).any(|w| w == part);
                    assert!(has(&certs[0]), "{p12}: a changed certificate passed");
                }
            }
        }
    }
}
