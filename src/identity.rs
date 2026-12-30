//! Who this PC is for the TVs: a certificate, whose private key Windows keeps and never hands out.
use crate::settings;
use schannel::cert_context::CertContext;
use std::io;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Security::Cryptography::*;
use windows::core::{PCWSTR, PSTR, PWSTR, w};

const KEY: PCWSTR = w!("tvwell");

pub fn load() -> io::Result<CertContext> {
    let file = settings::folder().join("identity.cer");
    let cert = match std::fs::read(&file) {
        Ok(cert) => cert,
        Err(_) => {
            let cert = create()?;
            std::fs::create_dir_all(settings::folder())?;
            std::fs::write(&file, &cert)?;
            cert
        }
    };
    let cert = CertContext::new(&cert)?;
    cert.set_key_prov_info().container("tvwell").provider("Microsoft Software Key Storage Provider").set()?;
    Ok(cert)
}

fn create() -> io::Result<Vec<u8>> {
    unsafe {
        let mut provider = NCRYPT_PROV_HANDLE::default();
        NCryptOpenStorageProvider(&mut provider, MS_KEY_STORAGE_PROVIDER, 0)?;
        let mut key = NCRYPT_KEY_HANDLE::default();
        let made = NCryptCreatePersistedKey(provider, &mut key, NCRYPT_RSA_ALGORITHM, KEY, CERT_KEY_SPEC(0), NCRYPT_OVERWRITE_KEY_FLAG)
            // left alone it would have 1024 bits, which TVs may refuse
            .and_then(|_| NCryptSetProperty(NCRYPT_HANDLE(key.0), NCRYPT_LENGTH_PROPERTY, &2048u32.to_le_bytes(), NCRYPT_SILENT_FLAG))
            .and_then(|_| NCryptFinalizeKey(key, NCRYPT_SILENT_FLAG))
            .map_err(io::Error::from)
            .and_then(|_| certificate(key));
        let _ = NCryptFreeObject(NCRYPT_HANDLE(key.0));
        let _ = NCryptFreeObject(NCRYPT_HANDLE(provider.0));
        made
    }
}

unsafe fn certificate(key: NCRYPT_KEY_HANDLE) -> io::Result<Vec<u8>> {
    unsafe {
        let mut name = [0u8; 64];
        let mut length = name.len() as u32;
        CertStrToNameW(X509_ASN_ENCODING, w!("CN=TVWell"), CERT_X500_NAME_STR, None, Some(name.as_mut_ptr()), &mut length, None)?;
        let subject = CRYPT_INTEGER_BLOB { cbData: length, pbData: name.as_mut_ptr() };
        let holder = CRYPT_KEY_PROV_INFO {
            pwszContainerName: PWSTR(KEY.0.cast_mut()),
            pwszProvName: PWSTR(MS_KEY_STORAGE_PROVIDER.0.cast_mut()),
            ..Default::default()
        };
        let algorithm = CRYPT_ALGORITHM_IDENTIFIER { pszObjId: PSTR(szOID_RSA_SHA256RSA.0.cast_mut()), ..Default::default() };
        let end = SYSTEMTIME { wYear: 2049, wMonth: 1, wDay: 1, ..Default::default() };
        let cert = CertCreateSelfSignCertificate(
            Some(HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0)),
            &subject,
            CERT_CREATE_SELFSIGN_FLAGS(0),
            Some(&holder),
            Some(&algorithm),
            None,
            Some(&end),
            None,
        );
        if cert.is_null() {
            return Err(io::Error::last_os_error());
        }
        let der = std::slice::from_raw_parts((*cert).pbCertEncoded, (*cert).cbCertEncoded as usize).to_vec();
        let _ = CertFreeCertificateContext(Some(cert));
        Ok(der)
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    hash
}

/// The name a TV is known by here: the hash of its certificate.
pub fn fingerprint(cert: &CertContext) -> String {
    sha256(cert.to_der()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The answer to the code on the TV: it proves that both ends see the same two certificates. None for a wrong code.
pub fn secret(client: &CertContext, server: &CertContext, code: &str) -> Option<[u8; 32]> {
    let code = u32::from_str_radix(code, 16).ok().filter(|_| code.len() == 6)?;
    let [_, check, rest @ ..] = code.to_be_bytes();
    let mut data = Vec::new();
    for cert in [client, server] {
        let (modulus, exponent) = numbers(&cert.subject_public_key_info_der().ok()?)?;
        data.extend(modulus);
        data.extend(exponent);
    }
    data.extend(rest);
    let hash = sha256(&data);
    (hash[0] == check).then_some(hash)
}

/// The modulus and the exponent in a SubjectPublicKeyInfo, without leading zeros.
fn numbers(info: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (info, _) = der(info, 0x30)?;
    let (_, rest) = der(info, 0x30)?; // the algorithm
    let (bits, _) = der(rest, 0x03)?;
    let (key, _) = der(bits.get(1..)?, 0x30)?;
    let (modulus, rest) = der(key, 0x02)?;
    let (exponent, _) = der(rest, 0x02)?;
    let plain = |number: &[u8]| number.iter().copied().skip_while(|b| *b == 0).collect();
    Some((plain(modulus), plain(exponent)))
}

/// The contents of the first element of `data`, which must have this tag, and what comes after it.
fn der(data: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&[found, first], rest) = data.split_first_chunk::<2>()?;
    let (length, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let (size, rest) = rest.split_at_checked((first & 0x7f) as usize).filter(|(size, _)| size.len() <= 4)?;
        (size.iter().fold(0, |sum, b| sum << 8 | *b as usize), rest)
    };
    (found == tag).then(|| rest.split_at_checked(length))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_rsa_key() {
        // SEQUENCE { SEQUENCE {}, BIT STRING { SEQUENCE { INTEGER 0x00c5.., INTEGER 65537 } } }
        let info = [0x30, 0x10, 0x30, 0x00, 0x03, 0x0c, 0x00, 0x30, 0x09, 0x02, 0x02, 0x00, 0xc5, 0x02, 0x03, 0x01, 0x00, 0x01];
        assert_eq!(numbers(&info), Some((vec![0xc5], vec![1, 0, 1])));
        assert_eq!(numbers(&info[..12]), None);
    }

    #[test]
    fn hashes() {
        assert_eq!(sha256(b"abc")[..4], [0xba, 0x78, 0x16, 0xbf]);
    }
}
