//! Check the publisher of new Soloist builds with Windows Authenticode.
use std::{mem::size_of, os::windows::ffi::OsStrExt, path::Path};
use windows::{
    core::PCWSTR,
    Win32::{Foundation::HWND, Security::WinTrust::*},
};

// The leaf signing certificate used by Spotify AB for both verified x64 releases.
const SPOTIFY: &str = "519666eba21075ebb13e391c8d35a75e76ca69006b2cb8db8ec4e1bb4b9a9048";
pub(super) fn spotify(path: &Path) -> bool {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: wide and file live through VERIFY and CLOSE. The provider owns all
    // pointers below until CLOSE. Fail closed on missing signer or leaf.
    unsafe {
        let ok = WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast()) == 0;
        let verified = ok && !data.hWVTStateData.is_invalid() && {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            !provider.is_null() && {
                let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
                !signer.is_null()
                    && WTHelperGetProvCertFromChain(signer, 0)
                        .as_ref()
                        .and_then(|leaf| leaf.pCert.as_ref())
                        .is_some_and(|cert| {
                            !cert.pbCertEncoded.is_null()
                                && cert.cbCertEncoded > 0
                                && crate::install::hash(std::slice::from_raw_parts(
                                    cert.pbCertEncoded,
                                    cert.cbCertEncoded as usize,
                                )) == SPOTIFY
                        })
            }
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast());
        verified
    }
}
#[cfg(test)]
#[test]
fn does_not_trust_resonara_as_spotify() {
    assert!(!spotify(&std::env::current_exe().unwrap()));
}
