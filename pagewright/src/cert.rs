//! Digital signatures (PKCS#7 detached, RSA with SHA-256), added as an incremental update so
//! that the original bytes, and any earlier signatures, stay intact.
use crate::structure::{catalog_part, text};
use anyhow::{anyhow, bail, Context, Result};
use lopdf::{dictionary, Document, IncrementalDocument, Object, StringFormat};
use p12_keystore::{Certificate, EncryptionAlgorithm, KeyStore, KeyStoreEntry, PrivateKeyChain};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey};
use rsa::{Pkcs1v15Sign, RsaPrivateKey};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

// ---- just enough DER
fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let n = body.len();
    let mut v = vec![tag];
    if n < 128 {
        v.push(n as u8);
    } else {
        let b: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        v.push(0x80 | b.len() as u8);
        v.extend(b);
    }
    v.extend(body);
    v
}
fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    der(0x30, &parts.concat())
}
fn set(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort();
    der(0x31, &parts.concat())
}
fn oid(s: &str) -> Vec<u8> {
    let n: Vec<u32> = s.split('.').map(|x| x.parse().unwrap()).collect();
    let mut b = vec![(n[0] * 40 + n[1]) as u8];
    for v in &n[2..] {
        let mut t = vec![(v & 127) as u8];
        let mut v = v >> 7;
        while v > 0 {
            t.push((v & 127) as u8 | 128);
            v >>= 7;
        }
        b.extend(t.iter().rev());
    }
    der(6, &b)
}
/// (tag, header length, total length) of the element at the start of `d`
fn head(d: &[u8]) -> Option<(u8, usize, usize)> {
    let l = *d.get(1)? as usize;
    let (h, n) = if l < 128 { (2, l) } else { (2 + (l & 127), d.get(2..2 + (l & 127))?.iter().fold(0usize, |a, b| (a << 8) | *b as usize)) };
    (d.len() >= h + n).then_some((d[0], h, h + n))
}
fn kids(d: &[u8]) -> Option<Vec<&[u8]>> {
    let (_, h, t) = head(d)?;
    let (mut k, mut v) = (h, vec![]);
    while k < t {
        let n = head(&d[k..t])?.2;
        v.push(&d[k..k + n]);
        k += n;
    }
    Some(v)
}
/// (year, month, day, hour, minute, second) in UTC
pub fn civil(t: u64) -> (i64, u64, u64, u64, u64, u64) {
    let days = (t / 86400) as i64 + 719468;
    let era = days / 146097;
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m as u64, (doy - (153 * mp + 2) / 5 + 1) as u64, t % 86400 / 3600, t % 3600 / 60, t % 60)
}
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
/// Minutes between UTC and this computer's clock
pub fn offset() -> i64 {
    static O: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    #[cfg(windows)]
    fn find() -> Option<i64> {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTimeZoneInformation(t: *mut i32) -> u32;
        }
        // TIME_ZONE_INFORMATION: Bias, name and date, StandardBias, name and date, DaylightBias
        let mut t = [0i32; 43];
        let k = unsafe { GetTimeZoneInformation(t.as_mut_ptr()) };
        Some(-(t[0] + match k { 1 => t[21], 2 => t[42], _ => 0 }) as i64)
    }
    #[cfg(not(windows))]
    fn find() -> Option<i64> {
        let o = std::process::Command::new("date").arg("+%z").output().ok()?;
        let n: i64 = String::from_utf8(o.stdout).ok()?.trim().parse().ok()?;
        Some(n / 100 * 60 + n % 100)
    }
    *O.get_or_init(|| find().unwrap_or(0))
}
/// The date and time on this computer's clock
pub fn local() -> (i64, u64, u64, u64, u64, u64) {
    civil(now().saturating_add_signed(offset() * 60))
}
fn time(t: u64) -> Vec<u8> {
    let c = civil(t);
    if c.0 < 2050 { der(0x17, format!("{:02}{:02}{:02}{:02}{:02}{:02}Z", c.0 % 100, c.1, c.2, c.3, c.4, c.5).as_bytes()) } else { der(0x18, format!("{:04}{:02}{:02}{:02}{:02}{:02}Z", c.0, c.1, c.2, c.3, c.4, c.5).as_bytes()) }
}
const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const RSA_SHA256: &str = "1.2.840.113549.1.1.11";
fn alg(o: &str) -> Vec<u8> {
    seq(&[oid(o), der(5, &[])])
}

/// A self-made ID. Other people see it as "not verified" until they choose to trust it.
pub fn create(name: &str, email: &str, password: &str) -> Result<Vec<u8>> {
    if name.trim().is_empty() {
        bail!("Enter your name.");
    }
    if password.chars().count() < 6 {
        bail!("Choose a password of at least 6 characters.");
    }
    let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048)?;
    let spki = key.to_public_key().to_public_key_der()?.as_bytes().to_vec();
    let mut serial: [u8; 16] = rand::random();
    serial[0] = serial[0] & 0x7f | 1;
    let mut dn = vec![set(vec![seq(&[oid("2.5.4.3"), der(12, name.trim().as_bytes())])])];
    if !email.trim().is_empty() {
        if !email.is_ascii() {
            bail!("That email address has characters that are not allowed.");
        }
        dn.push(set(vec![seq(&[oid("1.2.840.113549.1.9.1"), der(0x16, email.trim().as_bytes())])]));
    }
    let dn = seq(&dn);
    // digital signature, non-repudiation, and receiving locked files
    let usage = seq(&[oid("2.5.29.15"), der(1, &[255]), der(4, &der(3, &[5, 0xE0]))]);
    let t = now();
    let tbs = seq(&[der(0xA0, &der(2, &[2])), der(2, &serial), alg(RSA_SHA256), dn.clone(), seq(&[time(t - 86400), time(t + 5 * 365 * 86400)]), dn, spki, der(0xA3, &seq(&[usage]))]);
    let sig = key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&tbs))?;
    let cert = seq(&[tbs, alg(RSA_SHA256), der(3, &[vec![0], sig].concat())]);
    let chain = PrivateKeyChain::new(key.to_pkcs8_der()?.as_bytes().to_vec(), serial.to_vec(), vec![Certificate::from_der(&cert).map_err(|e| anyhow!("{e}"))?]);
    let mut ks = KeyStore::new();
    ks.add_entry(name.trim(), KeyStoreEntry::PrivateKeyChain(chain));
    ks.writer(password).encryption_algorithm(EncryptionAlgorithm::PbeWithHmacSha256AndAes256).write().map_err(|e| anyhow!("{e}"))
}

struct Id {
    key: RsaPrivateKey,
    certs: Vec<Vec<u8>>,
    name: String,
}
fn open(p12: &[u8], password: &str) -> Result<Id> {
    let ks = KeyStore::from_pkcs12(p12, password).map_err(|_| anyhow!("That digital ID could not be opened. Check the password."))?;
    let (alias, c) = ks.private_key_chain().ok_or_else(|| anyhow!("That file has no signing key in it."))?;
    let key = RsaPrivateKey::from_pkcs8_der(c.key()).map_err(|_| anyhow!("Only RSA digital IDs are supported."))?;
    let certs: Vec<Vec<u8>> = c.chain().iter().map(|c| c.as_der().to_vec()).collect();
    if certs.is_empty() {
        bail!("That file has no certificate in it.");
    }
    let subject = c.chain()[0].subject().to_string();
    let name = subject.split(',').find_map(|p| p.trim().strip_prefix("CN=")).unwrap_or(alias).to_string();
    Ok(Id { key, certs, name })
}
fn cms(id: &Id, digest: &[u8]) -> Result<Vec<u8>> {
    let bad = || anyhow!("The certificate could not be read.");
    let tbs = kids(&id.certs[0]).and_then(|k| k.first().and_then(|t| kids(t))).ok_or_else(bad)?;
    let o = (tbs.first().ok_or_else(bad)?[0] == 0xA0) as usize;
    let (serial, issuer) = (tbs.get(o).ok_or_else(bad)?.to_vec(), tbs.get(o + 2).ok_or_else(bad)?.to_vec());
    let attr = |o: &str, v: Vec<u8>| seq(&[oid(o), set(vec![v])]);
    let v2 = seq(&[seq(&[seq(&[der(4, &Sha256::digest(&id.certs[0]))])])]);
    let attrs = set(vec![attr("1.2.840.113549.1.9.3", oid("1.2.840.113549.1.7.1")), attr("1.2.840.113549.1.9.4", der(4, digest)), attr("1.2.840.113549.1.9.16.2.47", v2)]);
    let sig = id.key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&attrs))?;
    let mut inner = attrs.clone();
    inner[0] = 0xA0;
    let signer = seq(&[der(2, &[1]), seq(&[issuer, serial]), alg(SHA256), inner, alg("1.2.840.113549.1.1.1"), der(4, &sig)]);
    let sd = seq(&[der(2, &[1]), der(0x31, &alg(SHA256)), seq(&[oid("1.2.840.113549.1.7.1")]), der(0xA0, &id.certs.concat()), der(0x31, &signer)]);
    Ok(seq(&[oid("1.2.840.113549.1.7.2"), der(0xA0, &sd)]))
}

/// Where the visible mark goes
#[derive(Clone, PartialEq)]
pub enum Spot {
    Hidden,
    /// Bottom right of the last page
    Corner,
    /// This page, this area as displayed
    Area(usize, crate::geom::Rect),
    /// An empty signature field made for the purpose
    Field(String),
}
pub fn sign(pdf: &[u8], p12: &[u8], password: &str, reason: &str, place: &str, spot: Spot) -> Result<(Vec<u8>, String)> {
    let id = open(p12, password)?;
    let prev = Document::load_mem(pdf).context("This PDF’s structure could not be read.")?;
    if prev.is_encrypted() {
        bail!("Unlock the PDF first; password-protected files can’t be signed.");
    }
    let pages = prev.get_pages();
    let visible = spot != Spot::Hidden;
    let ready = match &spot {
        Spot::Field(n) => Some(crate::structure::fields(&prev).into_iter().find(|f| f.name == *n && f.kind == b"Sig").ok_or_else(|| anyhow!("That signature field is gone."))?.id),
        _ => None,
    };
    // Some apps keep the field and its box apart: the signature then belongs to the field.
    let owner = ready.and_then(|id| prev.get_dictionary(id).ok().filter(|d| !d.has(b"T"))?.get(b"Parent").ok()?.as_reference().ok());
    if [ready, owner].into_iter().flatten().any(|id| prev.get_dictionary(id).is_ok_and(|d| d.has(b"V"))) {
        bail!("That field is already signed.");
    }
    let on = match (&spot, ready) {
        (Spot::Area(p, _), _) => *p,
        (_, Some(id)) => pages.values().position(|p| prev.get_dictionary(*p).and_then(|d| d.get(b"Annots")).and_then(|a| prev.dereference(a)).and_then(|a| a.1.as_array()).is_ok_and(|a| a.contains(&Object::Reference(id)))).ok_or_else(|| anyhow!("That signature field is not on a page."))?,
        _ => pages.len().saturating_sub(1),
    };
    let pid = *pages.values().nth(on).ok_or_else(|| anyhow!("This PDF has no pages."))?;
    let root = prev.trailer.get(b"Root")?.as_reference()?;
    let media = crate::engine::Pdf::load(std::sync::Arc::new(pdf.to_vec()), None)?;
    let (w, h) = media.page_size(on);
    let area = match &spot { Spot::Area(_, r) => *r, _ => crate::geom::Rect::new(w - 226., h - 86., w - 36., h - 36.) };
    let mut box_ = media.view_matrix(on)?.inv().rect(&area);
    if let Some(r) = ready.and_then(|id| prev.get_dictionary(id).ok()?.get(b"Rect").ok()?.as_array().ok().map(|a| a.iter().filter_map(|n| n.as_float().ok().map(|n| n as f64)).collect::<Vec<_>>())).filter(|r| r.len() == 4) {
        box_ = crate::geom::Rect::new(r[0], r[1], r[2], r[3]);
    }
    drop(media);

    let mut inc = IncrementalDocument::create_from(pdf.to_vec(), prev);
    inc.opt_clone_object_to_new_document(root)?;
    inc.opt_clone_object_to_new_document(pid)?;
    let old = inc.get_prev_documents();
    let form_now = old.get_dictionary(root)?.get(b"AcroForm").and_then(|f| old.dereference(f)).and_then(|f| f.1.as_dict()).cloned().unwrap_or_default();
    let mut fields = form_now.get(b"Fields").and_then(|f| old.dereference(f)).and_then(|f| f.1.as_array()).cloned().unwrap_or_default();
    let mut annots = old.get_dictionary(pid)?.get(b"Annots").and_then(|f| old.dereference(f)).and_then(|f| f.1.as_array()).cloned().unwrap_or_default();
    let c = civil(now());
    const ROOM: usize = 16384;
    const RANGE: i64 = 9_999_999_999;
    let old_field = ready.and_then(|id| old.get_dictionary(id).ok().cloned()).unwrap_or_default();
    let old_owner = owner.and_then(|id| Some((id, old.get_dictionary(id).ok()?.clone())));
    let doc = &mut inc.new_document;
    let mut v = dictionary! { "Type" => "Sig", "Filter" => "Adobe.PPKLite", "SubFilter" => "adbe.pkcs7.detached", "Name" => text(&id.name),
        "M" => text(&format!("D:{:04}{:02}{:02}{:02}{:02}{:02}Z", c.0, c.1, c.2, c.3, c.4, c.5)),
        "ByteRange" => vec![0.into(), RANGE.into(), RANGE.into(), RANGE.into()], "Contents" => Object::String(vec![0; ROOM], StringFormat::Hexadecimal) };
    for (k, t) in [("Reason", reason), ("Location", place)] {
        if !t.trim().is_empty() {
            v.set(k, text(t.trim()));
        }
    }
    let v = doc.add_object(v);
    let mut f = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => text(&format!("Signature{}", fields.len() + 1)), "V" => v, "P" => pid, "F" => 132,
        "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()] };
    if visible {
        let helv = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
        let esc = |s: &str| s.chars().map(|c| match c { '(' | ')' | '\\' => format!("\\{c}"), ' '..='~' => c.to_string(), '\u{a1}'..='\u{ff}' => format!("\\{:03o}", c as u32), _ => "?".into() }).collect::<String>();
        let (bw, bh) = (box_.w(), box_.h());
        let mut lines = vec![format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", c.0, c.1, c.2, c.3, c.4)];
        if !reason.trim().is_empty() {
            lines.push(reason.trim().chars().take(44).collect());
        }
        // The words shrink to fit whatever box was drawn.
        let z = (bw / 190.).min(bh / 50.).clamp(0.2, 3.);
        let small: String = lines.iter().map(|l| format!("0 -11 Td ({}) Tj ", esc(l))).collect();
        let body = format!("0.05 0.49 0.45 RG 1 w 0.5 0.5 {:.1} {:.1} re S q {z:.3} 0 0 {z:.3} 0 0 cm BT /F 7 Tf 0.3 g 8 {:.1} Td (Digitally signed by) Tj /F 11 Tf 0 g 0 -13 Td ({}) Tj /F 7 Tf 0.3 g {small}ET Q", bw - 1., bh - 1., bh / z - 11., esc(&id.name.chars().take(32).collect::<String>()));
        let ap = doc.add_object(lopdf::Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), Object::Real(bw as f32), Object::Real(bh as f32)], "Resources" => dictionary! { "Font" => dictionary! { "F" => helv } } }, body.into_bytes()));
        f.set("Rect", [box_.x0, box_.y0, box_.x1, box_.y1].iter().map(|x| Object::Real(*x as f32)).collect::<Vec<_>>());
        f.set("AP", dictionary! { "N" => ap });
    }
    if let Some(id) = ready {
        let mut d = old_field;
        for (k, v) in f.iter() {
            if !matches!(k.as_slice(), b"T" | b"Rect") && !(old_owner.is_some() && matches!(k.as_slice(), b"V" | b"FT")) {
                d.set(k.clone(), v.clone());
            }
        }
        doc.set_object(id, d);
        if let Some((id, mut d)) = old_owner {
            d.set("V", v);
            doc.set_object(id, d);
        }
    } else {
        let f = doc.add_object(f);
        fields.push(f.into());
        annots.push(f.into());
    }
    let mut form = form_now;
    form.set("Fields", fields);
    form.set("SigFlags", 3);
    doc.get_object_mut(root)?.as_dict_mut()?.remove(b"AcroForm");
    let fid = doc.add_object(form);
    doc.get_object_mut(root)?.as_dict_mut()?.set("AcroForm", fid);
    doc.get_object_mut(pid)?.as_dict_mut()?.set("Annots", annots);
    let _ = catalog_part;

    let mut out = vec![];
    inc.save_to(&mut out)?;
    let start = pdf.len();
    let find = |hay: &[u8], n: &[u8]| hay.windows(n.len()).position(|w| w == n).map(|p| p + start);
    let zeros = [&b"<"[..], &vec![b'0'; ROOM * 2], b">"].concat();
    let a = find(&out[start..], &zeros).ok_or_else(|| anyhow!("Signing failed."))?;
    let b = a + zeros.len();
    let mark = format!("{RANGE} {RANGE} {RANGE}");
    let r = find(&out[start..], mark.as_bytes()).ok_or_else(|| anyhow!("Signing failed."))?;
    let real = format!("{a} {b} {}", out.len() - b);
    out[r..r + mark.len()].copy_from_slice(format!("{real:<w$}", w = mark.len()).as_bytes());
    let mut h = Sha256::new();
    h.update(&out[..a]);
    h.update(&out[b..]);
    let sig = cms(&id, &h.finalize())?;
    if sig.len() > ROOM {
        bail!("That certificate chain is too long.");
    }
    let hex: String = sig.iter().map(|b| format!("{b:02x}")).collect();
    out[a + 1..a + 1 + hex.len()].copy_from_slice(hex.as_bytes());
    Ok((out, id.name))
}

// ---- checking

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The signed bytes are untouched and the signature fits them
    Good,
    Broken,
    /// Says why
    Unknown(String),
}
#[derive(Clone, Debug)]
pub struct Checked {
    pub signer: String,
    pub issuer: String,
    pub when: String,
    pub verdict: Verdict,
    /// Something was added to the file after this signature
    pub later: bool,
    pub self_made: bool,
    /// The certificate leads to an authority this computer trusts
    pub vouched: bool,
    /// Signed outside the certificate's valid dates
    pub expired: bool,
    /// Fingerprint of the signer's certificate
    pub print: String,
}
/// (does it fit, or None if this kind of key is unknown)
fn fits(spki: &[u8], how: &[u8], dig: &[u8], parts: &[&[u8]]) -> Option<bool> {
    use p256::ecdsa::signature::hazmat::PrehashVerifier;
    use rsa::pkcs8::DecodePublicKey;
    let k = kids(how)?;
    let o = k[0].to_vec();
    // Algorithms that name their own checksum win over the separate one.
    let own = [("1.2.840.113549.1.1.5", "1.3.14.3.2.26"), ("1.2.840.113549.1.1.11", SHA256), ("1.2.840.113549.1.1.12", "2.16.840.1.101.3.4.2.2"), ("1.2.840.113549.1.1.13", "2.16.840.1.101.3.4.2.3"), ("1.2.840.10045.4.3.2", SHA256), ("1.2.840.10045.4.3.3", "2.16.840.1.101.3.4.2.2"), ("1.2.840.10045.4.3.4", "2.16.840.1.101.3.4.2.3")]
        .iter().find(|x| o == oid(x.0)).map(|x| oid(x.1)).unwrap_or(dig.to_vec());
    let (sig, msg) = parts.split_first()?;
    let (digest, scheme) = hash(&own, msg)?;
    if o == oid("1.2.840.113549.1.1.10") {
        let salt = k.get(1).and_then(|p| kids(p)).and_then(|p| p.into_iter().find(|x| x[0] == 0xA2).and_then(|x| kids(x)?.first().map(|n| n[head(n).map(|h| h.1).unwrap_or(2)..].iter().fold(0usize, |a, b| a << 8 | *b as usize)))).unwrap_or(20);
        let key = rsa::RsaPublicKey::from_public_key_der(spki).ok()?;
        return Some(match digest.len() { 20 => key.verify(rsa::Pss::new_with_salt::<sha1::Sha1>(salt), &digest, sig), 32 => key.verify(rsa::Pss::new_with_salt::<Sha256>(salt), &digest, sig), 48 => key.verify(rsa::Pss::new_with_salt::<sha2::Sha384>(salt), &digest, sig), _ => key.verify(rsa::Pss::new_with_salt::<sha2::Sha512>(salt), &digest, sig) }.is_ok());
    }
    if let Ok(key) = rsa::RsaPublicKey::from_public_key_der(spki) {
        return Some(key.verify(scheme, &digest, sig).is_ok());
    }
    if let Ok(key) = p256::ecdsa::VerifyingKey::from_public_key_der(spki) {
        return Some(p256::ecdsa::DerSignature::try_from(*sig).is_ok_and(|s| key.verify_prehash(&digest, &s).is_ok()));
    }
    if let Ok(key) = p384::ecdsa::VerifyingKey::from_public_key_der(spki) {
        return Some(p384::ecdsa::DerSignature::try_from(*sig).is_ok_and(|s| key.verify_prehash(&digest, &s).is_ok()));
    }
    None
}
/// Did `up` really issue `cert`, and is it allowed to?
fn issued(cert: &[u8], up: &[u8]) -> Option<bool> {
    let (c, u) = (kids(cert)?, kids(up)?);
    let part = |t: &[u8], n: usize| { let k = kids(t)?; let o = (k.first()?[0] == 0xA0) as usize; k.get(o + n).map(|x| x.to_vec()) };
    if part(c[0], 2)? != part(u[0], 4)? {
        return Some(false);
    }
    let exts = kids(u[0])?.into_iter().find(|x| x[0] == 0xA3).and_then(|x| kids(x)?.first().and_then(|s| kids(s))).unwrap_or_default();
    let ca = exts.iter().any(|e| kids(e).is_some_and(|e| e[0] == oid("2.5.29.19") && e.last().is_some_and(|v| v.windows(3).any(|w| w == [1, 1, 255]))));
    let sig = c.get(2)?;
    let sig = &sig[head(sig)?.1 + 1..];
    Some(ca && fits(&part(u[0], 5)?, c.get(1)?, &[], &[sig, c[0]]) == Some(true))
}
fn vouched(cert: &[u8], others: &[&[u8]]) -> bool {
    static ROOTS: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    let roots = ROOTS.get_or_init(|| rustls_native_certs::load_native_certs().certs.into_iter().map(|c| c.to_vec()).collect());
    let mut cur = cert.to_vec();
    for _ in 0..8 {
        if roots.contains(&cur) || roots.iter().any(|r| issued(&cur, r) == Some(true)) {
            return true;
        }
        match others.iter().find(|o| **o != cur && issued(&cur, o) == Some(true)) {
            Some(o) => cur = o.to_vec(),
            None => return false,
        }
    }
    false
}
fn common_name(dn: &[u8]) -> Option<String> {
    let text = |want: Vec<u8>| {
        kids(dn)?.iter().flat_map(|s| kids(s).unwrap_or_default()).find_map(|a| {
            let k = kids(a)?;
            let v = k.get(1)?;
            let (tag, h, n) = head(v)?;
            (k[0] == want).then(|| if tag == 0x1e { String::from_utf16_lossy(&v[h..n].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()) } else { String::from_utf8_lossy(&v[h..n]).into_owned() })
        })
    };
    text(oid("2.5.4.3")).or_else(|| text(oid("2.5.4.10")))
}
fn hash(alg: &[u8], parts: &[&[u8]]) -> Option<(Vec<u8>, Pkcs1v15Sign)> {
    fn run<D: Digest + rsa::pkcs8::AssociatedOid>(parts: &[&[u8]]) -> (Vec<u8>, Pkcs1v15Sign) {
        let mut h = D::new();
        parts.iter().for_each(|p| h.update(p));
        (h.finalize().to_vec(), Pkcs1v15Sign::new::<D>())
    }
    Some(match alg {
        a if a == oid(SHA256) => run::<Sha256>(parts),
        a if a == oid("2.16.840.1.101.3.4.2.2") => run::<sha2::Sha384>(parts),
        a if a == oid("2.16.840.1.101.3.4.2.3") => run::<sha2::Sha512>(parts),
        a if a == oid("1.3.14.3.2.26") => run::<sha1::Sha1>(parts),
        _ => return None,
    })
}
struct Cms {
    subject: String,
    issuer: String,
    self_made: bool,
    time: Option<String>,
    verdict: Verdict,
    vouched: bool,
    print: String,
    dates: (String, String),
}
fn check_cms(der_: &[u8], parts: &[&[u8]]) -> Option<Cms> {
    let sd = kids(kids(kids(der_)?.get(1)?)?.first()?)?;
    let certs: Vec<&[u8]> = sd.iter().find(|k| k[0] == 0xA0).and_then(|c| kids(c)).unwrap_or_default();
    let signer = kids(kids(sd.last()?)?.first()?)?;
    let sid = kids(signer.get(1)?)?;
    // (serial, issuer, subject, public key)
    let open = |c: &[u8]| -> Option<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> {
        let t = kids(kids(c)?.first()?)?;
        let o = (t.first()?[0] == 0xA0) as usize;
        Some((t.get(o)?.to_vec(), t.get(o + 2)?.to_vec(), t.get(o + 4)?.to_vec(), t.get(o + 5)?.to_vec()))
    };
    let all: Vec<_> = certs.iter().filter_map(|c| Some((open(c)?, *c))).collect();
    let (c, whole) = all.iter().find(|(c, _)| sid.get(1).is_some_and(|s| *s == c.0) && sid[0] == c.1).or(if signer[1][0] == 0x30 { None } else { all.first() })?;
    let dig = kids(signer.get(2)?)?.first()?.to_vec();
    let attrs = signer.get(3).filter(|a| a[0] == 0xA0);
    let k = 3 + attrs.is_some() as usize;
    let how = signer.get(k)?.to_vec();
    let sig = signer.get(k + 1)?;
    let sig = &sig[head(sig)?.1..head(sig)?.2];
    let attr = |o: &str| attrs.and_then(|a| kids(a)?.into_iter().find_map(|x| { let k = kids(x)?; (k[0] == oid(o)).then(|| kids(k.get(1)?)?.first().map(|v| v.to_vec()))? }));
    let stamp = |t: &[u8]| {
        let s = String::from_utf8(t[head(t)?.1..].to_vec()).ok()?;
        Some(if t[0] == 0x17 { format!("{}{s}", if s.get(..2)? < "50" { "20" } else { "19" }) } else { s })
    };
    let time = attr("1.2.840.113549.1.9.5").and_then(|t| stamp(&t));
    let dates = (|| { let t = kids(kids(whole)?.first()?)?; let o = (t[0][0] == 0xA0) as usize; let d = kids(t.get(o + 3)?)?; Some((stamp(d.first()?)?, stamp(d.get(1)?)?)) })().unwrap_or_default();
    let verdict = (|| {
        let Some((doc, _)) = hash(&dig, parts) else { return Verdict::Unknown("it uses a checksum this app does not know".into()) };
        let r = match attrs {
            Some(a) => {
                if attr("1.2.840.113549.1.9.4").and_then(|d| Some(d[head(&d)?.1..].to_vec())) != Some(doc) {
                    return Verdict::Broken;
                }
                let mut a = a.to_vec();
                a[0] = 0x31;
                fits(&c.3, &how, &dig, &[sig, &a])
            }
            None => fits(&c.3, &how, &dig, &[&[sig], parts].concat()),
        };
        match r {
            Some(true) => Verdict::Good,
            Some(false) => Verdict::Broken,
            None => Verdict::Unknown("it uses a type of key this app can’t check".into()),
        }
    })();
    let print = Sha256::digest(whole).iter().map(|b| format!("{b:02x}")).collect();
    Some(Cms { subject: common_name(&c.2).unwrap_or_default(), issuer: common_name(&c.1).unwrap_or_default(), self_made: c.1 == c.2, time, verdict, vouched: vouched(whole, &certs), print, dates })
}
/// "D:20260307142530+01'00'" to "2026-03-07 14:25"
pub fn nice_date(s: &str) -> String {
    let d: String = s.trim_start_matches("D:").chars().take_while(|c| c.is_ascii_digit()).collect();
    match d.len() {
        12.. => format!("{}-{}-{} {}:{}", &d[..4], &d[4..6], &d[6..8], &d[8..10], &d[10..12]),
        8.. => format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8]),
        _ => String::new(),
    }
}
/// Check every signature in a file, exactly as it is on disk.
pub fn verify(file: &[u8]) -> Result<Vec<Checked>> {
    let doc = Document::load_mem(file).context("This PDF’s structure could not be read.")?;
    let mut out = vec![];
    for o in doc.objects.values() {
        let Ok(d) = o.as_dict() else { continue };
        let Some(r) = d.get(b"ByteRange").ok().and_then(|r| doc.dereference(r).ok()?.1.as_array().ok()).filter(|_| d.has(b"Contents")) else { continue };
        let r: Vec<usize> = r.iter().filter_map(|n| usize::try_from(n.as_i64().ok()?).ok()).collect();
        let s = |k: &[u8]| d.get(k).map(crate::structure::untext).unwrap_or_default();
        let kind = d.get(b"SubFilter").and_then(|k| k.as_name()).unwrap_or_default();
        let mut c = Checked { signer: s(b"Name"), issuer: String::new(), when: nice_date(&s(b"M")), verdict: Verdict::Broken, later: false, self_made: false, vouched: false, expired: false, print: String::new() };
        // The only gap allowed is the signature itself.
        let whole = |r: &[usize]| -> Option<(usize, usize, usize)> {
            let [0, a, b, n] = r[..] else { return None };
            let end = b.checked_add(n)?;
            (a < b && end <= file.len() && file[a] == b'<' && file[b - 1] == b'>' && file[a + 1..b - 1].iter().all(|c| c.is_ascii_hexdigit() || c.is_ascii_whitespace())).then_some((a, b, end))
        };
        if let Some((a, b, end)) = whole(&r) {
            c.later = file[end..].iter().any(|c| !c.is_ascii_whitespace());
            let hex: Vec<u8> = file[a + 1..b - 1].iter().filter_map(|c| (*c as char).to_digit(16).map(|d| d as u8)).collect();
            let sig: Vec<u8> = hex.chunks_exact(2).map(|p| p[0] << 4 | p[1]).collect();
            c.verdict = Verdict::Unknown("it is stored in a form this app can’t read".into());
            if kind == b"adbe.pkcs7.detached" || kind == b"ETSI.CAdES.detached" {
                if let Some(m) = check_cms(&sig, &[&file[..a], &file[b..end]]) {
                    if !m.subject.is_empty() {
                        c.signer = m.subject;
                    }
                    if c.when.is_empty() {
                        c.when = m.time.map(|t| nice_date(&t)).unwrap_or_default();
                    }
                    let day = |s: &str| s.trim_start_matches("D:").chars().filter(|c| c.is_ascii_digit()).take(8).collect::<String>();
                    let on = day(&c.when);
                    // Time zones can put the same moment on two dates.
                    let num = |s: &str| s.parse::<i64>().map(|n| n / 10000 * 372 + n / 100 % 100 * 31 + n % 100).unwrap_or(0);
                    c.expired = on.len() == 8 && !m.dates.1.is_empty() && (num(&on) + 1 < num(&day(&m.dates.0)) || num(&on) > num(&day(&m.dates.1)) + 1);
                    (c.issuer, c.self_made, c.verdict, c.vouched, c.print) = (m.issuer, m.self_made, m.verdict, m.vouched, m.print);
                }
            } else if kind == b"ETSI.RFC3161" {
                c.signer = "Time stamp".into();
                c.verdict = Verdict::Unknown("it is a time stamp, not a person’s signature".into());
            }
        }
        out.push((r.get(2..4).map(|x| x[0] + x[1]).unwrap_or(0), c));
    }
    out.sort_by_key(|c| c.0);
    Ok(out.into_iter().map(|c| c.1).collect())
}
impl Checked {
    /// (headline, details) for people
    pub fn explain(&self) -> (String, String) {
        let who = if self.signer.is_empty() { "Someone" } else { &self.signer };
        let head = match &self.verdict {
            Verdict::Good if self.later => format!("{who}: valid, but something was added to the file later"),
            Verdict::Good => format!("{who}: valid, nothing changed since signing"),
            Verdict::Broken => format!("{who}: BROKEN, the signed content was changed or damaged"),
            Verdict::Unknown(why) => format!("{who}: could not be checked, because {why}"),
        };
        let mut d = if self.when.is_empty() { String::new() } else { format!("Dated {} (by the signer’s own clock). ", self.when) };
        if self.expired {
            d += "The certificate was not valid on that date. ";
        }
        if self.vouched {
            d += &format!("The certificate comes from {}, which leads to an authority this computer trusts.", if self.issuer.is_empty() { "an issuer" } else { &self.issuer });
        } else if self.self_made {
            d += "The certificate is self-made, so anyone could have used that name.";
        } else if !self.issuer.is_empty() {
            d += &format!("The certificate says it comes from {}, but this computer has no way to confirm that.", self.issuer);
        }
        (head, d)
    }
}

// ---- locking a PDF to certain people's certificates

/// (issuer, serial, public key) of a certificate
fn who(cert: &[u8]) -> Option<(Vec<u8>, Vec<u8>, &[u8])> {
    let tbs = kids(kids(cert)?.first()?)?;
    let o = (tbs.first()?[0] == 0xA0) as usize;
    Some((tbs.get(o + 2)?.to_vec(), tbs.get(o)?.to_vec(), tbs.get(o + 5)?))
}
/// Reads .cer, .crt and .pem files. Returns the person's name and the certificate.
pub fn read_public(data: &[u8]) -> Result<(String, Vec<u8>)> {
    let bad = || anyhow!("That is not a certificate.");
    let d = match data.windows(27).position(|w| w == b"-----BEGIN CERTIFICATE-----") {
        Some(p) => {
            let (mut out, mut acc, mut n) = (vec![], 0u32, 0);
            for b in data[p + 27..].iter().take_while(|b| **b != b'-').filter_map(|b| b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|x| x == b)) {
                acc = acc << 6 | b as u32;
                n += 6;
                if n >= 8 {
                    n -= 8;
                    out.push((acc >> n) as u8);
                }
            }
            out
        }
        None => data.to_vec(),
    };
    let len = head(&d).filter(|h| h.0 == 0x30).ok_or_else(bad)?.2;
    let d = d[..len].to_vec();
    let tbs = kids(&d).and_then(|k| kids(k.first()?)).ok_or_else(bad)?;
    let o = (tbs.first().ok_or_else(bad)?[0] == 0xA0) as usize;
    let name = common_name(tbs.get(o + 4).ok_or_else(bad)?).unwrap_or_else(|| "Unnamed".into());
    use rsa::pkcs8::DecodePublicKey;
    rsa::RsaPublicKey::from_public_key_der(tbs.get(o + 5).ok_or_else(bad)?).map_err(|_| anyhow!("{name}: only RSA certificates can be used for this."))?;
    // Key usage, if given, has to include scrambling keys.
    let mark = oid("2.5.29.15");
    if let Some(p) = d.windows(mark.len()).position(|w| w == mark) {
        let rest = &d[p + mark.len()..];
        let rest = if rest.first() == Some(&1) { &rest[3..] } else { rest };
        if rest.get(2) == Some(&3) && rest.get(5).is_some_and(|b| b & 0x20 == 0) {
            bail!("{name}: this certificate is for signing only. One made with Create digital ID in Pagewright 0.5 or later works.");
        }
    }
    Ok((name, d))
}
/// The part of a digital ID that can be given to anyone
pub fn public_part(p12: &[u8], password: &str) -> Result<(String, Vec<u8>)> {
    let id = open(p12, password)?;
    read_public(&id.certs[0])
}
fn pubsec_key(seed: &[u8], blobs: &[Vec<u8>], meta: bool) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(seed);
    blobs.iter().for_each(|b| h.update(b));
    if !meta {
        h.update([255; 4]);
    }
    h.finalize().into()
}
/// Only the owners of these certificates will be able to open the result.
pub fn lock_to(pdf: &[u8], people: &[Vec<u8>]) -> Result<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
    use rsa::pkcs8::DecodePublicKey;
    if people.is_empty() {
        bail!("Add at least one person.");
    }
    let (seed, key, iv): ([u8; 20], [u8; 32], [u8; 16]) = (rand::random(), rand::random(), rand::random());
    let mut to = vec![];
    for p in people {
        let (issuer, serial, spki) = who(p).ok_or_else(|| anyhow!("A certificate could not be read."))?;
        let k = rsa::RsaPublicKey::from_public_key_der(spki)?.encrypt(&mut rsa::rand_core::OsRng, rsa::Pkcs1v15Encrypt, &key)?;
        to.push(seq(&[der(2, &[0]), seq(&[issuer, serial]), alg("1.2.840.113549.1.1.1"), der(4, &k)]));
    }
    let secret = cbc::Encryptor::<aes::Aes256>::new(&key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&[&seed[..], &[255; 4]].concat());
    let how = seq(&[oid("2.16.840.1.101.3.4.1.42"), der(4, &iv)]);
    let env = seq(&[der(2, &[0]), set(to), seq(&[oid("1.2.840.113549.1.7.1"), how, der(0x80, &secret)])]);
    let blob = seq(&[oid("1.2.840.113549.1.7.3"), der(0xA0, &env)]);
    let file = pubsec_key(&seed, std::slice::from_ref(&blob), true);
    crate::surgery::scramble(pdf, &file, dictionary! { "Filter" => "Adobe.PubSec", "SubFilter" => "adbe.pkcs7.s5", "V" => 5, "R" => 5, "Length" => 256, "StmF" => "DefaultCryptFilter", "StrF" => "DefaultCryptFilter", "EncryptMetadata" => true,
        "CF" => dictionary! { "DefaultCryptFilter" => dictionary! { "Type" => "CryptFilter", "CFM" => "AESV3", "AuthEvent" => "DocOpen", "Length" => 256, "EncryptMetadata" => true, "Recipients" => vec![Object::String(blob, StringFormat::Hexadecimal)] } } })
}
pub fn locked_to_people(pdf: &[u8]) -> bool {
    Document::load_mem(pdf).ok().and_then(|d| Some(d.dereference(d.trailer.get(b"Encrypt").ok()?).ok()?.1.as_dict().ok()?.get(b"Filter").ok()?.as_name().ok()? == b"Adobe.PubSec")).unwrap_or(false)
}
/// Open such a file with a digital ID. Returns it without the lock.
pub fn unlock(pdf: &[u8], p12: &[u8], password: &str) -> Result<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let id = open(p12, password)?;
    let doc = Document::load_mem(pdf)?;
    let e = doc.dereference(doc.trailer.get(b"Encrypt")?)?.1.as_dict()?;
    if e.get(b"V")?.as_i64()? != 5 {
        bail!("This PDF uses an older kind of lock that Pagewright can’t open.");
    }
    let name = e.get(b"StmF")?.as_name()?;
    let cf = crate::structure::dict(&doc, e, b"CF").and_then(|c| crate::structure::dict(&doc, c, name)).ok_or_else(|| anyhow!("The lock on this PDF is damaged."))?;
    let blobs: Vec<Vec<u8>> = match doc.dereference(cf.get(b"Recipients").or_else(|_| e.get(b"Recipients"))?)?.1 {
        Object::Array(a) => a.iter().filter_map(|b| doc.dereference(b).ok()?.1.as_str().ok().map(|s| s.to_vec())).collect(),
        o => vec![o.as_str()?.to_vec()],
    };
    let meta = [cf, e].iter().find_map(|d| d.get(b"EncryptMetadata").ok()?.as_bool().ok()).unwrap_or(true);
    let mine = who(&id.certs[0]).ok_or_else(|| anyhow!("The certificate could not be read."))?;
    let find = |b: &[u8]| -> Option<Vec<u8>> {
        let env = kids(kids(b)?.get(1)?)?;
        let env = kids(env.first()?)?;
        let at = env.iter().position(|x| x[0] == 0x31)?;
        let r = kids(env[at])?.into_iter().find_map(|r| { let k = kids(r)?; let w = kids(k.get(1)?)?; (w.first()? == &mine.0.as_slice() && w.get(1)? == &mine.1.as_slice()).then_some(k) })?;
        let body = |d: &[u8]| head(d).map(|h| d[h.1..h.2].to_vec());
        let key = id.key.decrypt(rsa::Pkcs1v15Encrypt, &body(r.get(3)?)?).ok()?;
        let c = kids(env.get(at + 1)?)?;
        let how = kids(c.get(1)?)?;
        let (o, iv, last) = (how.first()?.to_vec(), body(how.get(1)?)?, c.get(2)?);
        // The secret may come in one part or several.
        let data = if last[0] & 0x20 != 0 { kids(last)?.into_iter().filter_map(body).collect::<Vec<_>>().concat() } else { body(last)? };
        macro_rules! un { ($t:ty) => { cbc::Decryptor::<$t>::new_from_slices(&key, &iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(&data).ok() } }
        if o == oid("2.16.840.1.101.3.4.1.42") { un!(aes::Aes256) } else if o == oid("2.16.840.1.101.3.4.1.2") { un!(aes::Aes128) } else if o == oid("1.2.840.113549.3.7") { un!(des::TdesEde3) } else { None }
    };
    let seed = blobs.iter().find_map(|b| find(b)).filter(|s| s.len() >= 20).ok_or_else(|| anyhow!("This PDF was not locked for that digital ID."))?;
    crate::surgery::unscramble(pdf, &pubsec_key(&seed[..20], &blobs, meta), meta)
}
