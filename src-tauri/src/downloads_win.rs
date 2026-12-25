//! Indirmelerin WebView2 tarafi: yerini Frost secer, izler, duraklatir. Liste ve kayit downloads.rs'te.

use super::*;
use std::cell::{Cell, RefCell};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler};
use windows::core::{Interface, BOOL, HSTRING, PWSTR};

// COM nesneleri ana is parcaciginda yasar
thread_local! { static OPS: RefCell<HashMap<i64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new()); }

unsafe fn bytes_of(op: &ICoreWebView2DownloadOperation) -> (i64, i64) {
    let (mut r, mut t) = (0i64, 0i64);
    let _ = op.BytesReceived(&mut r);
    let _ = op.TotalBytesToReceive(&mut t);
    (r, t)
}

pub unsafe fn attach(core: &ICoreWebView2, app: AppHandle, label: String) {
    let Ok(c4) = core.cast::<ICoreWebView2_4>() else { return };
    let h = DownloadStartingEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        // Edge'in indirme penceresi acilmasin: Frost kendi listesinde gosterir
        let _ = args.SetHandled(true);
        let op = args.DownloadOperation()?;
        let mut p = PWSTR::null(); let _ = op.Uri(&mut p); let url = take_pwstr(p);
        let mut p = PWSTR::null(); let _ = args.ResultFilePath(&mut p); let suggested = take_pwstr(p);
        let name = Path::new(&suggested).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let path = free_path(&dir(&app), &name).display().to_string();
        args.SetResultFilePath(&HSTRING::from(path.as_str()))?;

        let id = begin(&app, &label, url, path, bytes_of(&op));
        OPS.with(|m| m.borrow_mut().insert(id, op.clone()));

        let (a, last) = (app.clone(), Cell::new(std::time::Instant::now()));
        let on_bytes = BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
            // En fazla saniyede 3 guncelleme: islemci ve arayuz yorulmasin
            if last.get().elapsed().as_millis() < 330 { return Ok(()) }
            last.set(std::time::Instant::now());
            if let Some(op) = op {
                let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                let _ = op.State(&mut st);
                if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS { update(&a, id, "progress", Some(bytes_of(&op))); }
            }
            Ok(())
        }));
        let mut t = 0i64;
        let _ = op.add_BytesReceivedChanged(&on_bytes, &mut t);
        let a = app.clone();
        let on_state = StateChangedEventHandler::create(Box::new(move |op, _| {
            let Some(op) = op else { return Ok(()) };
            let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let _ = op.State(&mut st);
            let status = match st {
                COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                    let mut why = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                    let _ = op.InterruptReason(&mut why);
                    let mut can = BOOL::default();
                    let _ = op.CanResume(&mut can);
                    match why {
                        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "canceled",
                        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => "paused",
                        _ if can.as_bool() => "interrupted",
                        _ => "failed",
                    }
                }
                _ => "progress",
            };
            update(&a, id, status, Some(bytes_of(&op)));
            if over(status) { drop_op(&a, id); }
            Ok(())
        }));
        let _ = op.add_StateChanged(&on_state, &mut t);
        Ok(())
    }));
    let mut token = 0i64;
    let _ = c4.add_DownloadStarting(&h, &mut token);
}

/// Olay isleyicisi calisirken nesnesi silinmesin diye bir sonraki turda birakilir
fn drop_op(app: &AppHandle, id: i64) {
    let app = app.clone();
    std::thread::spawn(move || { let _ = app.run_on_main_thread(move || { OPS.with(|m| m.borrow_mut().remove(&id)); }); });
}

pub fn control(app: &AppHandle, id: i64, action: &str) -> Result<(), String> {
    let (a, action) = (app.clone(), action.to_string());
    app.run_on_main_thread(move || {
        let op = OPS.with(|m| m.borrow().get(&id).cloned());
        unsafe {
            match (action.as_str(), op) {
                ("pause", Some(op)) => { let _ = op.Pause(); }
                ("resume", Some(op)) => { let _ = op.Resume(); }
                // Duraklatilmis indirmede WebView2 "durum degisti" demeyebilir: sonucu Frost yazar
                ("cancel", op) => {
                    if let Some(op) = op { let _ = op.Cancel(); }
                    update(&a, id, "canceled", None);
                    drop_op(&a, id);
                }
                _ => {}
            }
        }
    }).map_err(|e| e.to_string())
}

/// Sekmesi kapanan indirme WebView2 tarafindan iptal edilir
pub fn tab_gone(app: &AppHandle, label: &str) {
    let ids: Vec<i64> = LIVE.lock().map(|m| m.values().filter(|i| i.label == label && !over(&i.status)).map(|i| i.id).collect()).unwrap_or_default();
    for id in ids { update(app, id, "failed", None); drop_op(app, id); }
}
