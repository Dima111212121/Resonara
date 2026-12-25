//! Opt-in, per-user Start menu entry. Never edit pinned shortcuts or clear the system icon cache.
use crate::theme::{self, Palette};
use std::{
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::Path,
    process::Command,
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

// All file paths are data. No interpolated shell arguments. Use a versioned
// icon location so Explorer won't reuse its cached artwork from a previous EXE.
const LINK: &str = r#"
$ErrorActionPreference = 'Stop'
$exe = $env:RESONARA_LINK_EXE
$ico = $env:RESONARA_LINK_ICON
$programs = [Environment]::GetFolderPath('Programs')
$desktop = [Environment]::GetFolderPath('DesktopDirectory')
if ($env:RESONARA_LINK_TEST) {
  $programs = $env:RESONARA_LINK_TEST
  $desktop = Join-Path $programs 'Desktop'
}
if (!$programs -or !(Test-Path -LiteralPath $exe -PathType Leaf) -or !(Test-Path -LiteralPath $ico -PathType Leaf)) { exit 1 }
$ws = New-Object -ComObject WScript.Shell
function Set-ResonaraEntry([string]$folder, [bool]$create) {
  if (!$folder) { return }
  $path = Join-Path $folder 'Resonara.lnk'
  $exists = Test-Path -LiteralPath $path
  if (!$exists -and !$create) { return }
  $link = $ws.CreateShortcut($path)
  if ($exists) {
    if ($link.Arguments -or [IO.Path]::GetFileName($link.TargetPath) -ne 'resonara.exe') {
      if ($create) { exit 2 }
      return
    }
  }
  $link.TargetPath = $exe
  $link.WorkingDirectory = [IO.Path]::GetDirectoryName($exe)
  $link.IconLocation = $ico + ',0'
  $link.Description = 'Resonara'
  $link.Save()
  $check = $ws.CreateShortcut($path)
  if ($check.TargetPath -ne $exe -or ($check.IconLocation -replace ',\s*0$','') -ne $ico) { exit 3 }
}
Set-ResonaraEntry $programs $true
Set-ResonaraEntry $desktop $false
"#;

fn create_link(exe: &Path, icons: &Path, test_dir: Option<&Path>) -> std::io::Result<bool> {
    let system = std::env::var_os("SystemRoot").ok_or(std::io::ErrorKind::NotFound)?;
    let ps = Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    std::fs::create_dir_all(icons)?;
    let icon = icons.join(concat!("Resonara-", env!("CARGO_PKG_VERSION"), ".ico"));
    std::fs::write(&icon, include_bytes!("../packaging/windows/resonara.ico"))?;
    let mut command = Command::new(ps);
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", LINK])
        .env("RESONARA_LINK_EXE", exe)
        .env("RESONARA_LINK_ICON", &icon)
        .env_remove("RESONARA_LINK_TEST")
        .creation_flags(0x08000000);
    if let Some(dir) = test_dir {
        command.env("RESONARA_LINK_TEST", dir);
    }
    Ok(command.status()?.success())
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
        std::fs::write(&exe, b"test fixture").unwrap();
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
