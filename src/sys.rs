//! Windows 固有の小物。

use std::process::Command;

/// 子プロセス（ssh.exe・voicepeak.exe）がコンソール窓を出さないようにする。
pub fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}
