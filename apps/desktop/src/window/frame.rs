//! What surrounds the page where Axial draws its own window: on Windows the system rounds the
//! window and gives it a shadow, on Linux GTK does both, and nothing where the desktop can't.

use tauri::WebviewWindow;
#[cfg(target_os = "linux")]
use tauri::utils::config::WindowConfig;

/// Windows 11 draws a line along the edge in the colour of the system's own windows. Here it is
/// a step above the ground of the page. Windows 10 has no such line to colour.
#[cfg(windows)]
pub fn draw(window: &WebviewWindow) -> tauri::Result<()> {
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};

    let edge = 0x0033_3a34_u32; // blue, green, red
    // SAFETY: the window is alive, and the value is as long as it says.
    let _ = unsafe {
        DwmSetWindowAttribute(
            window.hwnd()?,
            DWMWA_BORDER_COLOR,
            (&raw const edge).cast(),
            size_of::<u32>() as u32,
        )
    };
    Ok(())
}

/// As round as the page is in `chrome.css`. Without a compositor (`solid-csd`) there is no shadow.
#[cfg(target_os = "linux")]
const STYLE: &[u8] = b"
#axial .titlebar { min-height: 0; padding: 0; border: none; background: none; box-shadow: none; }
#axial { background: #0a0d09; }
#axial.csd, #axial.csd decoration { border-radius: 16px; }
#axial decoration {
  margin: 12px;
  box-shadow: 0 0 0 1px #343a33, 0 2px 6px rgba(0, 0, 0, 0.3), 0 12px 32px 2px rgba(0, 0, 0, 0.45);
}
#axial decoration:backdrop {
  box-shadow: 0 0 0 1px #262b25, 0 2px 6px rgba(0, 0, 0, 0.2), 0 12px 32px 2px rgba(0, 0, 0, 0.25);
}
#axial.solid-csd decoration {
  margin: 0;
  padding: 4px;
  border: 1px solid #343a33;
  background: #0a0d09;
  box-shadow: none;
}
#axial.maximized, #axial.maximized decoration,
#axial.fullscreen, #axial.fullscreen decoration,
#axial.tiled, #axial.tiled decoration { border-radius: 0; }
";

/// The window starts hidden and bare. `draw` gives it the frame, its ground and its place.
#[cfg(target_os = "linux")]
pub fn config(config: &WindowConfig) -> WindowConfig {
    WindowConfig {
        transparent: true,
        background_color: None,
        center: false,
        visible: false,
        ..config.clone()
    }
}

#[cfg(target_os = "linux")]
pub fn draw(window: &WebviewWindow) -> tauri::Result<()> {
    use gtk::prelude::*;

    pull_page(window)?;
    let window = window.gtk_window()?;
    window.set_widget_name("axial");
    let style = gtk::CssProvider::new();
    if let Err(error) = style.load_from_data(STYLE) {
        tracing::warn!(%error, "The window keeps the frame of the desktop's theme");
    }
    if let Some(screen) = GtkWindowExt::screen(&window) {
        let priority = gtk::STYLE_PROVIDER_PRIORITY_USER;
        gtk::StyleContext::add_provider_for_screen(&screen, &style, priority);
    }
    // With a title bar of its own, here an empty one, GTK draws the frame and not the desktop.
    window.set_titlebar(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    window.set_decorated(true);
    window.set_app_paintable(false);
    window.set_position(gtk::WindowPosition::Center);
    window.connect_event(pull_edge);
    window.show_all();
    Ok(())
}

/// GTK lays handles around the page that show the right pointer, but tao takes the presses away
/// before they start anything.
#[cfg(target_os = "linux")]
fn pull_edge(window: &gtk::ApplicationWindow, event: &gtk::gdk::Event) -> gtk::glib::Propagation {
    use gtk::gdk::{EventButton, EventType, WindowEdge};
    use gtk::{glib::Propagation, prelude::*};

    /// A corner reaches this far along both of its sides, as GTK's own do.
    const CORNER: f64 = 20.0;

    if event.event_type() != EventType::ButtonPress {
        return Propagation::Proceed;
    }
    let (Some(press), Some(handle), Some(whole), Some(page)) = (
        event.downcast_ref::<EventButton>(),
        event.window(),
        window.window(),
        window.child(),
    ) else {
        return Propagation::Proceed;
    };
    if press.button() != 1 || handle == whole || handle.parent().as_ref() != Some(&whole) {
        return Propagation::Proceed;
    }
    let (left, top) = handle.position();
    let (x, y) = press.position();
    let page = page.allocation();
    let x = x + f64::from(left - page.x());
    let y = y + f64::from(top - page.y());
    let (width, height) = (f64::from(page.width()), f64::from(page.height()));
    if x >= 0.0 && x < width && y >= 0.0 && y < height {
        return Propagation::Proceed;
    }
    let (west, east) = (x < CORNER, x >= width - CORNER);
    let (north, south) = (y < CORNER, y >= height - CORNER);
    let edge = match (north, south, west, east) {
        (true, _, true, _) => WindowEdge::NorthWest,
        (true, _, _, true) => WindowEdge::NorthEast,
        (_, true, true, _) => WindowEdge::SouthWest,
        (_, true, _, true) => WindowEdge::SouthEast,
        (true, ..) => WindowEdge::North,
        (_, true, ..) => WindowEdge::South,
        (_, _, true, _) => WindowEdge::West,
        _ => WindowEdge::East,
    };
    let (root_x, root_y) = press.root();
    window.begin_resize_drag(edge, 1, root_x as i32, root_y as i32, press.time());
    Propagation::Stop
}

/// Whether the page has to round its own corners, which GTK does not do for it.
#[cfg(target_os = "linux")]
pub fn is_round(window: &WebviewWindow) -> bool {
    use gtk::{gdk::WindowState, prelude::*};

    let Ok(window) = window.gtk_window() else {
        return false;
    };
    let filled = WindowState::MAXIMIZED | WindowState::FULLSCREEN | WindowState::TILED;
    window.style_context().has_class("csd")
        && window
            .window()
            .is_some_and(|window| !window.state().intersects(filled))
}

/// Where the left button went down, and whether the page says that this moves the window.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct Press {
    at: (f64, f64),
    moves: bool,
}

#[cfg(target_os = "linux")]
thread_local! {
    static PRESS: std::cell::Cell<Option<Press>> = const { std::cell::Cell::new(None) };
}

/// Moves the window once the mouse has gone a little way with the button down, as GTK's own title
/// bars do. Once a desktop moves a window the page hears no more of the mouse, so a double click
/// must not start that, and a button that is up again would leave the window stuck to the mouse.
#[cfg(target_os = "linux")]
fn pull_page(window: &WebviewWindow) -> tauri::Result<()> {
    use gtk::{glib::Propagation, prelude::*};

    /// How far GTK lets a click slip.
    const SLIP: f64 = 5.0;

    window.with_webview(|page| {
        let page = page.inner();
        page.connect_button_press_event(|_, press| {
            let at = press.root();
            PRESS.set((press.button() == 1).then_some(Press { at, moves: false }));
            Propagation::Proceed
        });
        page.connect_button_release_event(|_, _| {
            PRESS.set(None);
            Propagation::Proceed
        });
        page.connect_motion_notify_event(|page, motion| {
            let (x, y) = motion.root();
            if let Some(Press { at, moves: true }) = PRESS.get()
                && (x - at.0).hypot(y - at.1) >= SLIP
                && let Some(frame) = page.toplevel().and_downcast::<gtk::Window>()
            {
                PRESS.set(None);
                frame.begin_move_drag(1, at.0 as i32, at.1 as i32, motion.time());
            }
            Propagation::Proceed
        });
    })
}

/// The page says that the press it just heard is on something the window is moved by.
#[cfg(target_os = "linux")]
pub fn hold() {
    PRESS.set(PRESS.get().map(|press| Press {
        moves: true,
        ..press
    }));
}
