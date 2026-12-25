//! Otomatik oyun modu, Linux. Hangi pencerenin oyun oldugu tahmin edilmez: Feral GameMode, oyun baslarken ve biterken
//! D-Bus'a haber verir. GameMode'suz acilan Steam oyunlari, Steam'in her oyunla actigi "reaper" isleminden taninir;
//! yalnizca islem adlarina ve o islemin komut satirina bakilir, oyunun kendisine dokunulmaz.

use crate::{diag, wins};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use zbus::blocking::{Connection, MessageIterator};

pub static ENABLED: AtomicBool = AtomicBool::new(true);
/// Oyun calisiyor (GameMode, Steam)
static MODE: AtomicBool = AtomicBool::new(false);
static STEAM: AtomicBool = AtomicBool::new(false);
/// Arayuze "oyun modu acik" dendi
static ACTIVE: AtomicBool = AtomicBool::new(false);

const NAME: &str = "com.feralinteractive.GameMode";
const PATH: &str = "/com/feralinteractive/GameMode";

pub fn start(app: &AppHandle) {
    let a = app.clone();
    std::thread::spawn(move || if let Err(e) = listen(&a) { diag::log(&format!("oyun modu: GameMode dinlenemiyor: {e}")); });
    let a = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(10));
        if !ENABLED.load(Ordering::Relaxed) { continue; }
        let on = steam_game();
        if STEAM.swap(on, Ordering::SeqCst) != on { apply(&a); }
    });
}

fn listen(app: &AppHandle) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(NAME)?.path(PATH)?.build();
    let signals = MessageIterator::for_match_rule(rule, &bus, None)?;
    // Frost oyundan sonra acildiysa. GameMode calismiyorsa yalnizca sormak icin baslatilmaz
    let running: bool = bus.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &(NAME,))?.body().deserialize()?;
    if running && clients(&bus) > 0 { MODE.store(true, Ordering::SeqCst); apply(app); }
    for m in signals {
        let m = m?;
        if m.header().member().is_none_or(|x| !matches!(x.as_str(), "GameRegistered" | "GameUnregistered")) { continue; }
        MODE.store(clients(&bus) > 0, Ordering::SeqCst);
        apply(app);
    }
    Ok(())
}

fn clients(bus: &Connection) -> i32 {
    bus.call_method(Some(NAME), PATH, Some("org.freedesktop.DBus.Properties"), "Get", &(NAME, "ClientCount")).ok()
        .and_then(|m| m.body().deserialize::<zbus::zvariant::OwnedValue>().ok()).and_then(|v| i32::try_from(v).ok()).unwrap_or(0)
}

fn steam_game() -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "reaper")
            && std::fs::read(e.path().join("cmdline")).is_ok_and(|c| is_steam_launch(&String::from_utf8_lossy(&c)))
    })
}
/// ".../ubuntu12_32/reaper SteamLaunch AppId=730 -- ..."
fn is_steam_launch(cmdline: &str) -> bool { cmdline.split('\0').any(|a| a == "SteamLaunch") }

/// Oyun durumu ya da Frost'un one gelip gitmesi degisti: Frost onde degilken oyun calisiyorsa mod aciktir
pub fn apply(app: &AppHandle) {
    let game = ENABLED.load(Ordering::Relaxed) && (MODE.load(Ordering::SeqCst) || STEAM.load(Ordering::SeqCst));
    let all = wins::all(app);
    let front = all.iter().any(|(_, w)| w.is_focused().unwrap_or(false));
    let on = game && !front;
    if ACTIVE.swap(on, Ordering::SeqCst) == on { return; }
    let one_screen = app.available_monitors().is_ok_and(|m| m.len() < 2);
    for (label, w) in all {
        // Tek ekranda oyun Frost'un ustundedir. Cok ekranda yalnizca kucultulmus pencerenin sayfasi durdurulur
        let covered = on && (one_screen || w.is_minimized().unwrap_or(false));
        let _ = app.emit_to(label.as_str(), "game-mode", serde_json::json!({ "on": on, "covered": covered }));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn steam_reaper() {
        assert!(super::is_steam_launch("/home/a/.local/share/Steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=730\0--\0/x/cs2"));
        assert!(!super::is_steam_launch("reaper\0--help"));
    }
}
