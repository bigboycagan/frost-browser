//! Sekme pencerenin disina cekilince imlecin yaninda duran kucuk etiket. X11'de ayri bir kucuk pencere imleci izler.
//! Wayland uygulamalara pencere disinin yerini soylemez: orada etiket yoktur, ipucu Frost penceresinin icinde kalir.

use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use tauri::AppHandle;

thread_local! { static WND: RefCell<Option<gtk::Window>> = const { RefCell::new(None) }; }
const CSS: &[u8] = b"window{background:transparent} label{background:rgba(44,44,46,.94);color:#f0f0f0;border-radius:9px;padding:9px 14px;font-size:13px;font-weight:500}";

/// Some(baslik): goster, None: kaldir
pub fn set(app: &AppHandle, title: Option<String>) {
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = WND.with(|w| w.borrow_mut().take()) { unsafe { w.destroy(); } }
        let Some(title) = title else { return };
        let Some(pointer) = gdk::Display::default().filter(|d| d.type_().name().contains("X11")).and_then(|d| d.default_seat()).and_then(|s| s.pointer()) else { return };
        let w = gtk::Window::new(gtk::WindowType::Popup);
        if let Some(v) = gtk::prelude::WidgetExt::screen(&w).and_then(|s| s.rgba_visual()) { w.set_visual(Some(&v)); }
        w.set_app_paintable(true);
        w.set_accept_focus(false);
        w.set_type_hint(gdk::WindowTypeHint::Dnd);
        let l = gtk::Label::new(Some(&title.chars().take(120).collect::<String>()));
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        l.set_max_width_chars(28);
        w.add(&l);
        let css = gtk::CssProvider::new();
        let _ = css.load_from_data(CSS);
        for x in [w.upcast_ref::<gtk::Widget>(), l.upcast_ref()] { x.style_context().add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION); }
        let place = move |w: &gtk::Window| {
            let (_, x, y) = pointer.position();
            w.move_(x + 10, y + 12);
            // Dugme birakildiysa (arayuz haber veremese bile) ekranda asili kalmaz
            gdk::Window::default_root_window().device_position(&pointer).3.intersects(gdk::ModifierType::BUTTON1_MASK)
        };
        place(&w);
        w.show_all();
        if let Some(g) = w.window() { g.input_shape_combine_region(&gtk::cairo::Region::create(), 0, 0); }
        WND.with(|x| *x.borrow_mut() = Some(w.clone()));
        glib::timeout_add_local(std::time::Duration::from_millis(12), move || {
            if WND.with(|x| x.borrow().as_ref() != Some(&w)) { return glib::ControlFlow::Break; }
            if place(&w) { return glib::ControlFlow::Continue; }
            if let Some(w) = WND.with(|x| x.borrow_mut().take()) { unsafe { w.destroy(); } }
            glib::ControlFlow::Break
        });
    });
}
