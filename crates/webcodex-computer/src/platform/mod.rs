#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(super) use macos::*;
#[cfg(windows)]
pub(super) use windows::*;

use super::{bounded_text, PlatformWindow, SurfaceRecord};
use sha2::{Digest, Sha256};
use xcap::Window;

fn map_error(error: impl std::fmt::Display) -> String {
    let message = error.to_string();
    if message.to_ascii_lowercase().contains("permission") {
        format!("permission_denied: {message}")
    } else {
        format!("capture_failed: {message}")
    }
}

#[cfg(any(target_os = "macos", windows))]
fn resolve_surface_window(surface: &SurfaceRecord) -> Result<Window, String> {
    resolve_surface_window_with_minimized(surface, false)
}

// Only explicit Windows activation may resolve an observed minimized surface.
#[cfg(any(target_os = "macos", windows))]
fn resolve_surface_window_with_minimized(
    surface: &SurfaceRecord,
    allow_minimized: bool,
) -> Result<Window, String> {
    let window = Window::all()
        .map_err(map_error)?
        .into_iter()
        .find(|window| window.id().ok() == Some(surface.native_id))
        .ok_or_else(|| "stale_surface: window no longer exists".to_string())?;
    let minimized = window.is_minimized().map_err(map_error)?;
    let width = window.width().map_err(map_error)?;
    let height = window.height().map_err(map_error)?;
    let application = window.app_name().map_err(map_error)?;
    let title = window.title().map_err(map_error)?;
    let pid = window.pid().map_err(map_error)?;
    let current_identity = identity_hash(&window, &application, &title, width, height, minimized)?;
    if pid != surface.pid || current_identity != surface.identity_hash {
        return Err(
            "stale_surface: window identity or visibility changed since enumeration".to_string(),
        );
    }
    if bounded_text(&application) != surface.application || bounded_text(&title) != surface.title {
        return Err("stale_surface: window metadata changed since enumeration".to_string());
    }
    if minimized && !allow_minimized {
        return Err("control_failed: window is minimized; explicitly activate it and observe a fresh surface before screenshot or UIA input".to_string());
    }
    Ok(window)
}

fn identity_hash(
    window: &Window,
    application: &str,
    title: &str,
    width: u32,
    height: u32,
    minimized: bool,
) -> Result<[u8; 32], String> {
    let pid = window.pid().map_err(map_error)?;
    let mut hash = Sha256::new();
    hash.update(pid.to_le_bytes());
    hash.update((application.len() as u64).to_le_bytes());
    hash.update(application.as_bytes());
    hash.update((title.len() as u64).to_le_bytes());
    hash.update(title.as_bytes());
    hash.update(width.to_le_bytes());
    hash.update(height.to_le_bytes());
    hash.update([u8::from(minimized)]);
    Ok(hash.finalize().into())
}

pub(super) fn list_windows(limit: usize) -> Result<Vec<PlatformWindow>, String> {
    list_windows_with_minimized(limit, false)
}

pub(super) fn list_windows_with_minimized(
    limit: usize,
    include_minimized: bool,
) -> Result<Vec<PlatformWindow>, String> {
    ensure_capture_permission()?;
    let mut output = Vec::new();
    for window in Window::all().map_err(map_error)? {
        if output.len() >= limit {
            break;
        }
        let minimized = window.is_minimized().map_err(map_error)?;
        // macOS retains its existing visible-window-only contract.
        if minimized && !(cfg!(windows) && include_minimized) {
            continue;
        }
        let width = window.width().map_err(map_error)?;
        let height = window.height().map_err(map_error)?;
        let x = window.x().map_err(map_error)?;
        let y = window.y().map_err(map_error)?;
        if width == 0 || height == 0 {
            continue;
        }
        let application = window.app_name().map_err(map_error)?;
        let title = window.title().map_err(map_error)?;
        let identity_hash = identity_hash(&window, &application, &title, width, height, minimized)?;
        let (focused, active) = if minimized {
            (Some(false), Some(false))
        } else {
            focus_state(&window)
        };
        output.push(PlatformWindow {
            native_id: window.id().map_err(map_error)?,
            pid: window.pid().map_err(map_error)?,
            x,
            y,
            identity_hash,
            application,
            title,
            width,
            height,
            focused,
            active,
            minimized,
        });
    }
    Ok(output)
}

pub(super) fn capture_window(surface: &SurfaceRecord) -> Result<image::RgbaImage, String> {
    ensure_capture_permission()?;
    let window = resolve_surface_window(surface)?;
    let width = window.width().map_err(map_error)?;
    let height = window.height().map_err(map_error)?;
    if width != surface.width || height != surface.height {
        return Err("stale_surface: window dimensions changed since enumeration".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        ensure_platform_capture_bound(&window, width, height)?;
        window.capture_image().map_err(map_error)
    }
    #[cfg(windows)]
    {
        ensure_platform_capture_bound(&window, width, height)?;
        capture_window_gdi(surface.native_id, width, height)
    }
}
