//! Windows 11 贴靠布局（Snap Layouts）——给自绘标题栏补回来。
//!
//! 为什么需要：窗口是 `decorations: false`，最大化按钮是网页里画的。
//! Win11 只在系统认定「鼠标停在最大化按钮上」时才弹贴靠布局，而那个判定
//! 靠顶层窗口对 `WM_NCHITTEST` 回 `HTMAXBUTTON`。可是 WebView2 的子窗口盖满了
//! 整个客户区，鼠标消息根本到不了顶层窗口——在顶层窗口上拦 `WM_NCHITTEST`
//! 没用；要让它生效得把 WebView2 的宿主子窗口也子类化、再把坐标和网页里的按钮
//! 对齐，改动大、跨进程、没法在 CI（Ubuntu）里编译验证。
//!
//! 所以用 tauri-plugin-decorum 的做法：前端在最大化按钮上悬停约 0.6 秒后调本命令，
//! 本命令先把焦点给本窗口，再模拟一次 Win+Z——那是系统给「当前窗口」打开贴靠
//! 布局的快捷键，弹出来的就是同一个面板。随后补按一下 Alt，收起 Win+Z 附带的
//! 键盘数字提示（与 decorum 一致）。
//!
//! 只在 Windows 上做事；macOS / Linux 上是空操作，前端也只在 Windows 上调。
//! 不引 enigo，直接用 `SendInput`（windows-sys 已在依赖树里，0.59 复用锁文件里那一份）。

/// 打开当前窗口的 Win11 贴靠布局。非 Windows 平台什么都不做。
///
/// `async`：Tauri 2 的同步命令跑在主线程上，这里中间要等 50 ms，不该卡界面。
#[tauri::command]
pub async fn show_snap_layout(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // 焦点不在本窗口时 Win+Z 会打开**别的**窗口的贴靠布局。
        window.set_focus().map_err(|e| e.to_string())?;
        win::press_win_z()?;
        std::thread::sleep(std::time::Duration::from_millis(50));
        win::tap_alt()?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
mod win {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    };

    // 虚拟键码（WinUser.h）。写成数字而不是引 windows-sys 的常量，
    // 免得不同小版本里常量的类型别名对不上。
    const VK_LWIN: u16 = 0x5B;
    const VK_Z: u16 = 0x5A;
    const VK_MENU: u16 = 0x12; // Alt

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send(inputs: &[INPUT]) -> Result<(), String> {
        // SAFETY: `inputs` 是一段活着的、按 `INPUT` 布局排好的数组，
        // 长度和元素大小如实告诉系统；SendInput 只读它。
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            // 典型原因：前台是更高权限（UIPI）的窗口，系统拦了模拟输入。
            Err(format!("SendInput 只送出 {sent}/{} 个按键", inputs.len()))
        }
    }

    /// Win 按下 → Z 按下 → Z 抬起 → Win 抬起，一次送出，中间不会被别的输入插队。
    pub(super) fn press_win_z() -> Result<(), String> {
        send(&[
            key(VK_LWIN, false),
            key(VK_Z, false),
            key(VK_Z, true),
            key(VK_LWIN, true),
        ])
    }

    pub(super) fn tap_alt() -> Result<(), String> {
        send(&[key(VK_MENU, false), key(VK_MENU, true)])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn show_snap_layout_is_registered() {
        assert!(
            crate::is_registered("snap_layout::show_snap_layout"),
            "snap_layout::show_snap_layout 必须作为 generate_handler! 的一个条目注册"
        );
    }
}
