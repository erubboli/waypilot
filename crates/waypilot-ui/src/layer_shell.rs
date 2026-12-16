use std::ffi::{CString, c_char, c_int};

use gtk4::gdk;
use gtk4::glib::translate::ToGlibPtr;
use gtk4::prelude::*;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Layer {
    Background = 0,
    Bottom = 1,
    Top = 2,
    Overlay = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum KeyboardMode {
    None = 0,
    Exclusive = 1,
    OnDemand = 2,
}

unsafe extern "C" {
    fn gtk_layer_is_supported() -> c_int;
    fn gtk_layer_init_for_window(window: *mut gtk4::ffi::GtkWindow);
    fn gtk_layer_set_layer(window: *mut gtk4::ffi::GtkWindow, layer: c_int);
    fn gtk_layer_set_namespace(window: *mut gtk4::ffi::GtkWindow, name_space: *const c_char);
    fn gtk_layer_set_anchor(window: *mut gtk4::ffi::GtkWindow, edge: c_int, anchor_to_edge: c_int);
    fn gtk_layer_set_margin(window: *mut gtk4::ffi::GtkWindow, edge: c_int, margin_size: c_int);
    fn gtk_layer_set_exclusive_zone(window: *mut gtk4::ffi::GtkWindow, exclusive_zone: c_int);
    fn gtk_layer_set_keyboard_mode(window: *mut gtk4::ffi::GtkWindow, mode: c_int);
    fn gtk_layer_set_monitor(window: *mut gtk4::ffi::GtkWindow, monitor: *mut gdk::ffi::GdkMonitor);
}

pub fn is_supported() -> bool {
    // SAFETY: Pure C query function in libgtk4-layer-shell with no preconditions once GTK is initialized.
    unsafe { gtk_layer_is_supported() != 0 }
}

pub fn init_window(window: &impl IsA<gtk4::Window>, layer: Layer, namespace: &str) -> bool {
    if !is_supported() {
        return false;
    }
    let win_ref: &gtk4::Window = window.as_ref();
    let ptr: *mut gtk4::ffi::GtkWindow = win_ref.to_glib_none().0;
    let ns = CString::new(namespace).unwrap_or_else(|_| CString::new("waypilot").unwrap());
    // SAFETY: `ptr` is a valid unrealized GtkWindow pointer and `ns` is NUL-terminated.
    unsafe {
        gtk_layer_init_for_window(ptr);
        gtk_layer_set_layer(ptr, layer as c_int);
        gtk_layer_set_namespace(ptr, ns.as_ptr());
    }
    true
}

pub fn set_anchor(window: &impl IsA<gtk4::Window>, edge: Edge, anchored: bool) {
    if !is_supported() {
        return;
    }
    let ptr: *mut gtk4::ffi::GtkWindow = window.as_ref().to_glib_none().0;
    // SAFETY: `ptr` is a valid GtkWindow pointer.
    unsafe {
        gtk_layer_set_anchor(ptr, edge as c_int, c_int::from(anchored));
    }
}

pub fn set_margin(window: &impl IsA<gtk4::Window>, edge: Edge, margin: i32) {
    if !is_supported() {
        return;
    }
    let ptr: *mut gtk4::ffi::GtkWindow = window.as_ref().to_glib_none().0;
    // SAFETY: `ptr` is a valid GtkWindow pointer.
    unsafe {
        gtk_layer_set_margin(ptr, edge as c_int, margin as c_int);
    }
}

pub fn set_exclusive_zone(window: &impl IsA<gtk4::Window>, zone: i32) {
    if !is_supported() {
        return;
    }
    let ptr: *mut gtk4::ffi::GtkWindow = window.as_ref().to_glib_none().0;
    // SAFETY: `ptr` is a valid GtkWindow pointer.
    unsafe {
        gtk_layer_set_exclusive_zone(ptr, zone as c_int);
    }
}

pub fn set_keyboard_mode(window: &impl IsA<gtk4::Window>, mode: KeyboardMode) {
    if !is_supported() {
        return;
    }
    let ptr: *mut gtk4::ffi::GtkWindow = window.as_ref().to_glib_none().0;
    // SAFETY: `ptr` is a valid GtkWindow pointer.
    unsafe {
        gtk_layer_set_keyboard_mode(ptr, mode as c_int);
    }
}

/// Pins a layer-shell window to the GDK output matching Hyprland's connector name (e.g. `DP-1`, `eDP-1`).
pub fn bind_to_connector(window: &impl IsA<gtk4::Window>, connector_name: &str) -> bool {
    if !is_supported() || connector_name.is_empty() {
        return false;
    }
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let monitors = display.monitors();
    for idx in 0..monitors.n_items() {
        if let Some(obj) = monitors.item(idx)
            && let Ok(gdk_mon) = obj.downcast::<gdk::Monitor>()
            && gdk_mon.connector().as_deref() == Some(connector_name)
        {
            let win_ptr: *mut gtk4::ffi::GtkWindow = window.as_ref().to_glib_none().0;
            let mon_ptr: *mut gdk::ffi::GdkMonitor = gdk_mon.to_glib_none().0;
            // SAFETY: Both `win_ptr` and `mon_ptr` are live GObject pointers owned by GTK/GDK.
            unsafe {
                gtk_layer_set_monitor(win_ptr, mon_ptr);
            }
            return true;
        }
    }
    false
}
