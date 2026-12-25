//! Opt-in, per-user Start menu entry. Never edit pinned shortcuts or clear the system icon cache.
use crate::theme::{self, Palette};
use std::{
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};
use windows_sys::Win32::UI::Shell::{SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify};

pub fn notify_exe() {
    if let Ok(path) = std::env::current_exe() {
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: SHCNF_PATHW takes a terminated UTF-16 path for the duration of the call.
        unsafe {
            SHChangeNotify(
                SHCNE_UPDATEITEM as i32,
                SHCNF_PATHW,
                name.as_ptr().cast(),
                std::ptr::null(),
            )
        };
    }
}

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
            SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};
type LinkResult<T> = Result<T, Box<dyn std::error::Error>>;
struct ComThread;
impl Drop for ComThread {
    fn drop(&mut self) {
        // SAFETY: created only after a successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() }
    }
}

fn known_folder(id: &GUID) -> LinkResult<PathBuf> {
    // SAFETY: the shell returns a terminated wide string allocated by COM.
    unsafe {
        let ptr = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(OsString::from_wide(ptr.as_wide()));
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(path)
    }
}

fn path_from(buf: &[u16]) -> PathBuf {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len]).into()
}

fn target_and_icon(path: &Path) -> LinkResult<(PathBuf, PathBuf)> {
    // SAFETY: COM was initialized on this worker. Buffers remain valid during each call.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(&HSTRING::from(path), STGM_READ)?;
        let mut target = [0u16; 1024];
        let mut icon = [0u16; 1024];
        let mut args = [0u16; 1024];
        let mut index = 0;
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        link.GetArguments(&mut args)?;
        if args[0] != 0 {
            return Err("Shortcut has custom arguments".into());
        }
        link.GetIconLocation(&mut icon, &mut index)?;
        Ok((path_from(&target), path_from(&icon)))
    }
}

// Shell links can return a short DOS path, a long path, or a known folder alias.
// Compare the files after expanding the alias and resolving both spellings.
fn same_file(actual: &Path, expected: &Path) -> bool {
    let raw = actual.as_os_str().to_string_lossy();
    let mut expanded = PathBuf::from(raw.trim_matches('"'));
    if let Some(path) = raw.trim_matches('"').strip_prefix('%')
        && let Some((name, rest)) = path.split_once('%')
        && let Some(folder) = std::env::var_os(name)
    {
        expanded = PathBuf::from(folder).join(rest.trim_start_matches(['/', char::from(92)]));
    }
    let (Ok(found), Ok(wanted)) = (expanded.canonicalize(), expected.canonicalize()) else {
        return false;
    };
    found.as_os_str().eq_ignore_ascii_case(wanted.as_os_str())
}

fn write_link(path: &Path, exe: &Path, icon: &Path, create: bool) -> LinkResult<bool> {
    if path.try_exists()? {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Ok(false);
        }
        let Ok((previous, _)) = target_and_icon(path) else {
            return Ok(false);
        };
        if !previous
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("resonara.exe"))
        {
            return Ok(false);
        }
    } else if !create {
        return Ok(true);
    }
    let parent = exe.parent().ok_or("Missing EXE directory")?;
    // SAFETY: strings live through the calls. A new link never inherits arguments.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetWorkingDirectory(&HSTRING::from(parent))?;
        link.SetDescription(windows::core::w!("Resonara"))?;
        link.SetIconLocation(&HSTRING::from(icon), 0)?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(path), true)?;
    }
    let (target, location) = target_and_icon(path)?;
    let valid = same_file(&target, exe) && same_file(&location, icon);
    #[cfg(test)]
    assert!(
        valid,
        "Shortcut target {target:?} expected {exe:?}, icon {location:?} expected {icon:?}"
    );
    Ok(valid)
}

fn create_link(exe: &Path, icons: &Path, test_dir: Option<&Path>) -> LinkResult<bool> {
    // SAFETY: this is a dedicated worker, without an existing COM apartment.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _com = ComThread;
    let (start, desktop) = match test_dir {
        Some(root) => (root.to_owned(), root.join("Desktop")),
        None => (
            known_folder(&FOLDERID_Programs)?,
            known_folder(&FOLDERID_Desktop)?,
        ),
    };
    std::fs::create_dir_all(icons)?;
    let icon = icons.join(concat!("Resonara-", env!("CARGO_PKG_VERSION"), ".ico"));
    std::fs::write(&icon, include_bytes!("../packaging/windows/resonara.ico"))?;
    if !write_link(&start.join("Resonara.lnk"), exe, &icon, true)? {
        return Ok(false);
    }
    write_link(&desktop.join("Resonara.lnk"), exe, &icon, false)
}

pub fn button(ui: &mut egui::Ui, p: &Palette) {
    static STATE: AtomicU8 = AtomicU8::new(0);
    let state = STATE.load(Ordering::Relaxed);
    let text = match state {
        1 => "Создаю…",
        2 => "Ярлык готов",
        3 => "Повторить",
        _ => "Обновить ярлык",
    };
    let response = theme::soft_button(ui, p, None, text, false);
    let clicked = response.clicked();
    if state == 3 {
        response.on_hover_text(
            "Проверьте доступ к меню «Пуск» и наличие другого ярлыка с таким же именем.",
        );
    }
    if clicked && state != 1 {
        STATE.store(1, Ordering::Relaxed);
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let ok = std::env::current_exe()
                .ok()
                .zip(std::env::var_os("LOCALAPPDATA"))
                .is_some_and(|(exe, root)| {
                    create_link(&exe, &Path::new(&root).join("Resonara/icons"), None)
                        .unwrap_or(false)
                });
            if ok {
                notify_exe();
            }
            STATE.store(if ok { 2 } else { 3 }, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creates_and_refreshes_shortcuts_in_a_private_fixture_only() {
        let folder = std::env::temp_dir().join(format!("Resonara ярлык {}", std::process::id()));
        let desk = folder.join("Desktop");
        std::fs::create_dir_all(&desk).unwrap();
        let exe = folder.join("resonara.exe");
        // Use a real PE file for the shell's target and icon handling.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        std::fs::copy(system.join("System32").join("where.exe"), &exe).unwrap();
        assert!(create_link(&exe, &folder, Some(&folder)).unwrap());
        let start = folder.join("Resonara.lnk");
        let desktop = desk.join("Resonara.lnk");
        assert!(start.is_file() && !desktop.exists());
        std::fs::copy(&start, &desktop).unwrap();
        let next = folder.join("next");
        std::fs::create_dir_all(&next).unwrap();
        let new = next.join("resonara.exe");
        std::fs::rename(&exe, &new).unwrap();
        assert!(create_link(&new, &next, Some(&folder)).unwrap());
        for f in [start, desktop] {
            let bytes = std::fs::read(f).unwrap();
            let needle: Vec<u8> = "next".encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(bytes.windows(needle.len()).any(|s| s == needle));
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
