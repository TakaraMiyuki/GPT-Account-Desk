use std::{mem::size_of, sync::Mutex};
use tauri::{LogicalSize, Manager, PhysicalPosition, State, WebviewWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, GetWindowPlacement, SetWindowPlacement, SetWindowPos, GWL_EXSTYLE,
    HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    WINDOWPLACEMENT, WS_EX_TOPMOST,
};

const WIDTH: f64 = 348.;
const HEIGHT: f64 = 202.;

// The framework tracks the requested flag. Windows can keep the previous
// z-order during a resize, so check the actual extended style as well.
fn native_topmost(window: &WebviewWindow) -> Result<bool, String> {
    let hwnd = window.hwnd().map_err(message)?.0;
    Ok(unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0)
}

fn ensure_topmost(window: &WebviewWindow, enabled: bool) -> Result<(), String> {
    if native_topmost(window)? == enabled {
        return Ok(());
    }
    let hwnd = window.hwnd().map_err(message)?.0;
    let order = if enabled {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
    if unsafe { SetWindowPos(hwnd, order, 0, 0, 0, 0, flags) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

struct Workbench {
    placement: WINDOWPLACEMENT,
    topmost: bool,
}

impl Workbench {
    fn capture(window: &WebviewWindow) -> Result<Self, String> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // WINDOWPLACEMENT includes the normal bounds even when the workbench is maximized.
        if unsafe { GetWindowPlacement(window.hwnd().map_err(message)?.0, &mut placement) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self {
            placement,
            topmost: native_topmost(window)?,
        })
    }

    fn restore(&self, window: &WebviewWindow) -> Result<(), String> {
        let config = window
            .config()
            .app
            .windows
            .iter()
            .find(|c| c.label == "main")
            .ok_or("无法读取工作台窗口配置。")?;
        let minimum = config
            .min_width
            .zip(config.min_height)
            .map(|(w, h)| LogicalSize::new(w, h));
        window.set_always_on_top(self.topmost).map_err(message)?;
        window.set_resizable(config.resizable).map_err(message)?;
        window
            .set_maximizable(config.maximizable)
            .map_err(message)?;
        window.set_min_size(minimum).map_err(message)?;
        if unsafe { SetWindowPlacement(window.hwnd().map_err(message)?.0, &self.placement) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        ensure_topmost(window, self.topmost)
    }
}

#[derive(Default)]
struct Mode {
    workbench: Option<Workbench>,
    last_position: Option<PhysicalPosition<i32>>,
}

#[derive(Default)]
pub struct CompactWindow(Mutex<Mode>);

fn message(error: tauri::Error) -> String {
    error.to_string()
}

fn shrink(window: &WebviewWindow, previous: Option<PhysicalPosition<i32>>) -> Result<(), String> {
    let last_monitor = match previous {
        Some(pos) => window
            .monitor_from_point(pos.x.into(), pos.y.into())
            .map_err(message)?,
        None => None,
    };
    let position =
        if let Some(monitor) = last_monitor.or(window.current_monitor().map_err(message)?) {
            let area = monitor.work_area();
            let scale = monitor.scale_factor();
            let left = area.position.x;
            let top = area.position.y;
            let right = left + (area.size.width as i32 - (WIDTH * scale).ceil() as i32).max(0);
            let bottom = top + (area.size.height as i32 - (HEIGHT * scale).ceil() as i32).max(0);
            let inset = (16. * scale).round() as i32;
            let p = previous.unwrap_or(PhysicalPosition::new(right - inset, top + inset));
            Some(PhysicalPosition::new(
                p.x.clamp(left, right),
                p.y.clamp(top, bottom),
            ))
        } else {
            None
        };
    window
        .set_min_size(None::<LogicalSize<f64>>)
        .map_err(message)?;
    if window.is_maximized().map_err(message)? {
        window.unmaximize().map_err(message)?;
    }
    window.set_maximizable(false).map_err(message)?;
    window.set_resizable(false).map_err(message)?;
    if let Some(pos) = position {
        window.set_position(pos).map_err(message)?;
    }
    window
        .set_size(LogicalSize::new(WIDTH, HEIGHT))
        .map_err(message)?;
    window.set_always_on_top(true).map_err(message)?;
    ensure_topmost(window, true)
}

#[tauri::command]
pub fn get_compact_mode(state: State<'_, CompactWindow>) -> Result<bool, String> {
    Ok(state
        .0
        .lock()
        .map_err(|_| "无法读取窗口状态。")?
        .workbench
        .is_some())
}

#[tauri::command]
pub fn set_compact_mode(
    window: WebviewWindow,
    state: State<'_, CompactWindow>,
    enabled: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口切换紧凑模式。".into());
    }
    let mut state = state.0.lock().map_err(|_| "无法切换窗口。")?;
    match (&state.workbench, enabled) {
        (None, true) => {
            state.workbench = Some(Workbench::capture(&window)?);
            if let Err(error) = shrink(&window, state.last_position) {
                state.workbench.as_ref().unwrap().restore(&window)?;
                state.workbench = None;
                return Err(error);
            }
        }
        (Some(previous), false) => {
            let pos = window.outer_position().ok();
            previous.restore(&window)?;
            state.last_position = pos;
            state.workbench = None;
        }
        _ => {}
    }
    Ok(())
}
