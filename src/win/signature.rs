//! Whether Windows trusts a program's or installer's signature, for the program card. Asked of
//! WinVerifyTrust offline: no revocation checks and no downloads (`WTD_CACHE_ONLY_URL_RETRIEVAL`),
//! and no UI. A file without a signature of its own is looked up in the system's catalogs,
//! which is how Windows vouches for its own files.

use std::{
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::Path,
};

use qlite::documents::program::Trust;
use windows::{
    core::{w, GUID, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HWND},
        Security::{
            Cryptography::Catalog::{
                CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2, CryptCATAdminEnumCatalogFromHash,
                CryptCATAdminReleaseCatalogContext, CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext, CATALOG_INFO,
            },
            WinTrust::*,
        },
        System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    },
};

const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100_u32 as i32;
const TRUST_E_SUBJECT_FORM_UNKNOWN: i32 = 0x800B_0003_u32 as i32;
const TRUST_E_PROVIDER_UNKNOWN: i32 = 0x800B_0001_u32 as i32;

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// What an HRESULT from WinVerifyTrust means, for the card.
fn verdict(hr: i32) -> Trust {
    match hr as u32 {
        0 => Trust::Valid,
        0x800B_0100 => Trust::NotSigned,
        0x8009_6010 => Trust::Bad("the file was changed after it was signed".into()),
        0x800B_0109 => Trust::Bad("it chains to a root certificate this PC doesn't trust".into()),
        0x800B_010A => Trust::Bad("its certificate chain is incomplete".into()),
        0x800B_0101 => Trust::Bad("its certificate had expired when it was signed".into()),
        0x800B_0111 => Trust::Bad("its certificate is explicitly distrusted on this PC".into()),
        0x800B_010C => Trust::Bad("its certificate was revoked".into()),
        0x800B_0004 => Trust::Bad("this PC's policy doesn't trust the signer".into()),
        0x8009_6004 | 0x8009_6005 => Trust::Bad("the signature is damaged".into()),
        0x800B_010E | 0x8009_2013 => Trust::Unchecked("revocation can't be checked offline".into()),
        h => Trust::Unchecked(format!("Windows answered 0x{h:08X}")),
    }
}

fn verify(data: &mut WINTRUST_DATA) -> i32 {
    let mut action: GUID = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE | WTD_DISABLE_MD2_MD4;
    unsafe {
        let hr = WinVerifyTrust(HWND(-1isize as *mut _), &mut action, std::ptr::from_mut(data).cast());
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND(-1isize as *mut _), &mut action, std::ptr::from_mut(data).cast());
        hr
    }
}

pub fn check(path: &Path) -> Trust {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let file = wide(path);
    // Read through a handle of its own (WinVerifyTrust moves its position), which a Viewer in an
    // AppContainer gets from the Helper; Windows still takes the path for the file's name.
    let Ok(own) = qlite::documents::file_access::open_own(path) else { return Trust::Unchecked("the file can't be read".into()) };
    let handle = HANDLE(own.as_raw_handle());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(file.as_ptr()),
        hFile: handle,
        ..Default::default()
    };
    let mut data = WINTRUST_DATA { dwUnionChoice: WTD_CHOICE_FILE, Anonymous: WINTRUST_DATA_0 { pFile: &mut info }, ..Default::default() };
    let hr = verify(&mut data);
    match hr {
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN => {
            // From the start again, as a fresh handle would be.
            let _ = std::io::Seek::seek(&mut &own, std::io::SeekFrom::Start(0));
            catalog(&file, handle).unwrap_or(Trust::NotSigned)
        }
        hr => verdict(hr),
    }
}

/// Looks the file's hash (read through `handle`) up in the system catalogs. `None` if no
/// catalog lists it.
fn catalog(file: &[u16], handle: HANDLE) -> Option<Trust> {
    unsafe {
        let handle = Borrowed(handle);
        for alg in [w!("SHA256"), w!("SHA1")] {
            let mut admin = 0isize;
            if CryptCATAdminAcquireContext2(&mut admin, None, alg, None, 0).is_err() {
                continue;
            }
            let found = (|| {
                let mut len = 0u32;
                let _ = CryptCATAdminCalcHashFromFileHandle2(admin, handle.0, &mut len, None, 0);
                if len == 0 || len > 64 {
                    return None;
                }
                let mut hash = vec![0u8; len as usize];
                CryptCATAdminCalcHashFromFileHandle2(admin, handle.0, &mut len, Some(hash.as_mut_ptr()), 0).ok()?;
                let cat = CryptCATAdminEnumCatalogFromHash(admin, &hash, 0, None);
                if cat == 0 {
                    return None;
                }
                let mut ci = CATALOG_INFO { cbStruct: std::mem::size_of::<CATALOG_INFO>() as u32, ..Default::default() };
                let ok = CryptCATCatalogInfoFromContext(cat, &mut ci, 0);
                let tag: Vec<u16> = hash.iter().map(|b| format!("{b:02X}")).collect::<String>().encode_utf16().chain([0]).collect();
                let result = ok.ok().map(|()| {
                    let mut cinfo = WINTRUST_CATALOG_INFO {
                        cbStruct: std::mem::size_of::<WINTRUST_CATALOG_INFO>() as u32,
                        pcwszCatalogFilePath: PCWSTR(ci.wszCatalogFile.as_ptr()),
                        pcwszMemberTag: PCWSTR(tag.as_ptr()),
                        pcwszMemberFilePath: PCWSTR(file.as_ptr()),
                        hMemberFile: handle.0,
                        pbCalculatedFileHash: hash.as_mut_ptr(),
                        cbCalculatedFileHash: len,
                        hCatAdmin: admin,
                        ..Default::default()
                    };
                    let mut data = WINTRUST_DATA { dwUnionChoice: WTD_CHOICE_CATALOG, Anonymous: WINTRUST_DATA_0 { pCatalog: &mut cinfo }, ..Default::default() };
                    match verify(&mut data) {
                        0 => Trust::Catalog,
                        hr => verdict(hr),
                    }
                });
                let _ = CryptCATAdminReleaseCatalogContext(admin, cat, 0);
                result
            })();
            let _ = CryptCATAdminReleaseContext(admin, 0);
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

/// A handle someone else closes.
struct Borrowed(HANDLE);

/// The certificates in a PKCS#12 store whose password is empty (or absent), which is how many
/// exported stores come. Windows opens it into a memory store, certificates only: no key is
/// imported or persisted, and nothing is added to any certificate store.
pub fn pfx_certificates(pfx: &[u8]) -> Option<Vec<Vec<u8>>> {
    use windows::Win32::Security::Cryptography::{
        CertCloseStore, CertEnumCertificatesInStore, PFXImportCertStore, PFXVerifyPassword, CRYPT_INTEGER_BLOB, CRYPT_KEY_FLAGS,
        PKCS12_NO_PERSIST_KEY, PKCS12_ONLY_CERTIFICATES,
    };
    let blob = CRYPT_INTEGER_BLOB { cbData: u32::try_from(pfx.len()).ok()?, pbData: pfx.as_ptr().cast_mut() };
    unsafe {
        let password = [w!(""), PCWSTR::null()].into_iter().find(|p| PFXVerifyPassword(&blob, *p, 0).as_bool())?;
        let store = PFXImportCertStore(&blob, password, PKCS12_NO_PERSIST_KEY | CRYPT_KEY_FLAGS(PKCS12_ONLY_CERTIFICATES)).ok()?;
        let mut out = Vec::new();
        let mut cert = CertEnumCertificatesInStore(store, None);
        while !cert.is_null() && out.len() < 200 {
            let c = &*cert;
            out.push(std::slice::from_raw_parts(c.pbCertEncoded, c.cbCertEncoded as usize).to_vec());
            cert = CertEnumCertificatesInStore(store, Some(cert));
        }
        let _ = CertCloseStore(store, 0);
        Some(out)
    }
}
