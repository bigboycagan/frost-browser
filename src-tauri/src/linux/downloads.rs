//! Indirmelerin WebKitGTK tarafi. Motorun duraklatma ve surdurme islevi yok: Linux'ta yalnizca iptal vardir,
//! arayuz da duraklat dugmesini gostermez. Liste ve kayit downloads.rs'te.

use super::*;
use gtk::glib::{self, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webkit2gtk::*;

thread_local! {
    static OPS: RefCell<HashMap<i64, Download>> = RefCell::new(HashMap::new());
}

fn bytes_of(d: &Download) -> (i64, i64) {
    (d.received_data_length() as i64, d.response().map(|r| r.content_length() as i64).unwrap_or(0))
}

/// Motor oturumunun (normal ya da gizli) tum indirmeleri. Oturum basina bir kez baglanir.
pub fn attach(ctx: &WebContext, app: AppHandle) {
    ctx.connect_download_started(move |_, d| {
        // wry her goruntuye "calisma klasorune kaydet" diyen bir isleyici takar ve bizden once cevap verir: o cikarilir
        unsafe {
            if let Some(id) = glib::subclass::SignalId::lookup("decide-destination", Download::static_type()) {
                glib::gobject_ffi::g_signal_handlers_disconnect_matched(d.as_ptr() as *mut _, glib::gobject_ffi::G_SIGNAL_MATCH_ID,
                    glib::translate::IntoGlib::into_glib(id), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            }
        }
        // Indirme bir sekmeden baslar; sekme hemen kapansa bile etiketi simdi alinir
        let label = d.web_view().and_then(|v| crate::browser::os::label_of(&v)).unwrap_or_default();
        let id: Rc<Cell<Option<i64>>> = Rc::default();
        let (a, i) = (app.clone(), id.clone());
        d.connect_decide_destination(move |d, suggested| {
            let name = Path::new(suggested).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let folder = dir(&a);
            let _ = std::fs::create_dir_all(&folder);
            let path = free_path(&folder, &name);
            let Ok(uri) = glib::filename_to_uri(&path, None) else { return false };
            d.set_destination(&uri);
            let url = d.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
            let n = begin(&a, &label, url, path.display().to_string(), bytes_of(d));
            i.set(Some(n));
            OPS.with(|m| m.borrow_mut().insert(n, d.clone()));
            true
        });
        let (a, i, last) = (app.clone(), id.clone(), Cell::new(std::time::Instant::now()));
        d.connect_received_data(move |d, _| {
            // En fazla saniyede 3 guncelleme
            if last.get().elapsed().as_millis() < 330 { return; }
            last.set(std::time::Instant::now());
            if let Some(n) = i.get() { update(&a, n, "progress", Some(bytes_of(d))); }
        });
        let (a, i) = (app.clone(), id.clone());
        d.connect_failed(move |d, e| {
            let status = if e.matches(DownloadError::CancelledByUser) { "canceled" } else { "failed" };
            if let Some(n) = i.get() { update(&a, n, status, Some(bytes_of(d))); drop_op(n); }
        });
        let a = app.clone();
        d.connect_finished(move |d| if let Some(n) = id.get() { update(&a, n, "done", Some(bytes_of(d))); drop_op(n); });
    });
}

/// Olay isleyicisi calisirken nesnesi silinmesin diye bir sonraki turda birakilir
fn drop_op(id: i64) { glib::idle_add_local_once(move || OPS.with(|m| { m.borrow_mut().remove(&id); })); }

pub fn control(app: &AppHandle, id: i64, action: &str) -> Result<(), String> {
    if action != "cancel" { return Err("Linux'ta indirme duraklatılamıyor".into()); }
    let a = app.clone();
    app.run_on_main_thread(move || {
        if let Some(d) = OPS.with(|m| m.borrow().get(&id).cloned()) { d.cancel(); }
        update(&a, id, "canceled", None);
        drop_op(id);
    }).map_err(|e| e.to_string())
}

/// Normal indirme sekmeye bagli degildir, surer. Gizli sekmenin oturumu sekmeyle biter, indirmesi de.
pub fn tab_gone(app: &AppHandle, label: &str) {
    let ids: Vec<i64> = LIVE.lock().map(|m| m.values().filter(|i| i.private && i.label == label && !over(&i.status)).map(|i| i.id).collect()).unwrap_or_default();
    for id in ids { let _ = control(app, id, "cancel"); }
}
