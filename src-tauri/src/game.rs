//! Otomatik oyun modu: one bir oyun gecince arayuze haber verir, arayuz sekmeleri uyutur.
//! Surekli tarama yapmaz, Windows'un "ondeki pencere degisti" bildirimini bekler. Oyunun bellegine ve modullerine
//! bakmaz (hile korumalari bundan hoslanmaz): yalnizca dosya yolu, pencere boyu ve Windows'un kendi oyun listesi okunur.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter};
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT};

pub static ENABLED: AtomicBool = AtomicBool::new(true);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static TURN: AtomicU64 = AtomicU64::new(0);
static APP: OnceLock<AppHandle> = OnceLock::new();

/// Ana is parcaciginda cagrilir (bildirimler onun mesaj dongusune gelir)
pub fn start(app: &AppHandle) {
    if APP.set(app.clone()).is_err() { return; }
    unsafe {
        let hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT);
        if hook.is_invalid() { crate::diag::log("oyun modu: pencere bildirimi alinamadi"); }
    }
}

unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    let turn = TURN.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(app) = APP.get() else { return };
    if pid_of(hwnd) == std::process::id() {
        if ACTIVE.swap(false, Ordering::SeqCst) { crate::wins::emit_all(app, "game-mode", serde_json::json!({ "on": false })); }
        return;
    }
    if !ENABLED.load(Ordering::Relaxed) || ACTIVE.load(Ordering::SeqCst) { return; }
    let h = hwnd.0 as isize;
    // Alt+Tab gecisleri ve acilis ekranlari sayilmasin: pencere birkac saniye onde kalmali
    std::thread::spawn(move || {
        for wait in [5, 15] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            let hwnd = HWND(h as *mut _);
            if TURN.load(Ordering::SeqCst) != turn || unsafe { GetForegroundWindow() } != hwnd { return; }
            if !unsafe { is_game(hwnd) } { continue; } // tam ekrana sonradan gecen oyunlar icin bir kez daha bakilir
            if TURN.load(Ordering::SeqCst) != turn { return; }
            ACTIVE.store(true, Ordering::SeqCst);
            for (label, win) in crate::wins::all(app) {
                // Bu Frost penceresi oyunun altinda mi kaldi?
                let covered = win.hwnd().ok().is_none_or(|own| unsafe {
                    IsIconic(own).as_bool() || MonitorFromWindow(own, MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) && fills_monitor(hwnd)
                });
                let _ = app.emit_to(label.as_str(), "game-mode", serde_json::json!({ "on": true, "covered": covered }));
            }
            return;
        }
    });
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
    pid
}

unsafe fn is_game(hwnd: HWND) -> bool {
    let path = path_of(pid_of(hwnd));
    let d3d = SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
    let fills = fills_monitor(hwnd);
    let known = path.as_deref().is_some_and(|p| windows_knows(p));
    looks_like_game(path.as_deref(), known, fills, d3d)
}

unsafe fn path_of(pid: u32) -> Option<String> {
    let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(p);
    ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

unsafe fn fills_monitor(hwnd: HWND) -> bool {
    let (mut r, mut mi) = (RECT::default(), MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() });
    if GetWindowRect(hwnd, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() { return false; }
    let m = mi.rcMonitor;
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// Windows'un (Oyun Cubugu) kendi tanidigi oyunlar: HKCU\System\GameConfigStore\Children\*\MatchedExeFullPath
unsafe fn windows_knows(path: &str) -> bool {
    let mut root = HKEY::default();
    if RegOpenKeyExW(HKEY_CURRENT_USER, w!("System\\GameConfigStore\\Children"), None, KEY_READ, &mut root).is_err() { return false; }
    let mut found = false;
    for i in 0..2000 {
        let mut name = [0u16; 256];
        let mut n = name.len() as u32;
        if RegEnumKeyExW(root, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, None, None).is_err() { break; }
        let mut val = [0u16; 1024];
        let mut size = std::mem::size_of_val(&val) as u32;
        if RegGetValueW(root, windows::core::PCWSTR(name.as_ptr()), w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, Some(val.as_mut_ptr() as *mut _), Some(&mut size)).is_ok() {
            let len = val.iter().position(|c| *c == 0).unwrap_or(0);
            if len > 0 && String::from_utf16_lossy(&val[..len]).eq_ignore_ascii_case(path) { found = true; break; }
        }
    }
    let _ = RegCloseKey(root);
    found
}

/// Tam ekran video, sunum, kod duzenleyici ya da oyun magazasi oyun sayilmaz
fn looks_like_game(path: Option<&str>, known: bool, fills: bool, d3d: bool) -> bool {
    let Some(path) = path else { return d3d };
    let p = path.to_lowercase().replace('/', "\\");
    let exe = p.rsplit('\\').next().unwrap_or("");
    const NOT: &[&str] = &[
        "explorer.exe", "chrome.exe", "msedge.exe", "msedgewebview2.exe", "firefox.exe", "opera.exe", "brave.exe", "vivaldi.exe", "zen.exe", "yandex.exe", "browser.exe",
        "vlc.exe", "mpc-hc64.exe", "mpc-be64.exe", "mpv.exe", "potplayermini64.exe", "wmplayer.exe", "video.ui.exe", "microsoft.media.player.exe", "applicationframehost.exe",
        "obs64.exe", "obs32.exe", "discord.exe", "spotify.exe", "whatsapp.exe", "telegram.exe", "teams.exe", "ms-teams.exe", "zoom.exe", "powerpnt.exe", "winword.exe", "excel.exe",
        "code.exe", "devenv.exe", "blender.exe", "unity.exe", "unrealeditor.exe", "godot.exe", "robloxstudiobeta.exe", "photoshop.exe", "wallpaper32.exe", "wallpaper64.exe", "wallpaperui32.exe",
        "steam.exe", "steamwebhelper.exe", "gameoverlayui.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "riotclientservices.exe", "riotclientux.exe", "riot client.exe", "leagueclientux.exe", "battle.net.exe",
        "eadesktop.exe", "ealauncher.exe", "ubisoftconnect.exe", "upc.exe", "galaxyclient.exe", "minecraftlauncher.exe", "robloxplayerlauncher.exe", "gamebar.exe", "xboxpcapp.exe", "lockapp.exe", "mstsc.exe", "vmconnect.exe",
    ];
    if NOT.contains(&exe) || exe.contains("setup") || exe.contains("install") || exe.contains("launcher") { return false; }
    const DIRS: &[&str] = &["\\riot games\\", "\\epic games\\", "\\xboxgames\\", "\\roblox\\versions\\", "\\gog galaxy\\games\\", "\\gog games\\",
        "\\ubisoft game launcher\\games\\", "\\ea games\\", "\\origin games\\", "\\rockstar games\\", "\\amazon games\\library\\"];
    // Minecraft oyunu Java ile acilir
    let minecraft = exe == "javaw.exe" && ["minecraft", "4297127d64ec6", "tlauncher", "prismlauncher", "curseforge", "lunarclient", "\\.lunar", "badlion", "modrinth"].iter().any(|k| p.contains(k));
    // Steam'de oyun olmayan programlar da satilir: pencere modundaysa Windows da oyun diye taniyor olmali
    let steam = p.contains("\\steamapps\\common\\") && (fills || known);
    minecraft || d3d || steam || (known && fills) || DIRS.iter().any(|d| p.contains(d)) || (fills && exe == "minecraft.windows.exe")
}

#[cfg(test)]
mod tests {
    use super::looks_like_game as g;
    #[test]
    fn recognises_games() {
        assert!(g(Some(r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe"), false, true, false));
        assert!(g(Some(r"D:\SteamLibrary\steamapps\common\Oyun\oyun.exe"), true, false, false));
        assert!(!g(Some(r"D:\SteamLibrary\steamapps\common\Soundpad\Soundpad.exe"), false, false, false));
        assert!(g(Some(r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe"), false, false, false));
        assert!(g(Some(r"C:\Users\a\AppData\Local\Roblox\Versions\version-1\RobloxPlayerBeta.exe"), false, false, false));
        assert!(g(Some(r"C:\Users\a\AppData\Roaming\.minecraft\runtime\java-runtime-gamma\bin\javaw.exe"), false, false, false));
        assert!(g(Some(r"C:\Oyunlar\x\oyun.exe"), true, true, false));
        assert!(g(None, false, true, true));
        assert!(!g(None, false, true, false));
        assert!(!g(Some(r"C:\Program Files\VideoLAN\VLC\vlc.exe"), true, true, true));
        assert!(!g(Some(r"C:\Users\a\AppData\Local\Roblox\Versions\version-1\RobloxStudioBeta.exe"), false, true, false));
        assert!(!g(Some(r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe"), false, true, false));
        assert!(!g(Some(r"C:\Program Files\Java\bin\javaw.exe"), false, true, false));
        assert!(!g(Some(r"C:\Program Files\Notepad++\notepad++.exe"), false, true, false));
    }
}
