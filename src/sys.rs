//! Windows 固有の小物。

use std::process::Command;

/// 子プロセス（ssh.exe・voicepeak.exe など）がコンソール窓を出さないようにする。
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

/// 子プロセスを、このアプリが終わるとき（強制終了でも）一緒に終わらせる。
pub fn end_with_app(child: &std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use std::sync::OnceLock;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // ジョブの持ち手は閉じない。アプリが終わると Windows が閉じ、中のプロセスも終わる
        static JOB: OnceLock<usize> = OnceLock::new();
        let job = *JOB.get_or_init(|| {
            // SAFETY: 名前なしのジョブを作り、呼び出しの間生きている構造体を大きさどおりに渡す。
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if !job.is_null() {
                    SetInformationJobObject(
                        job,
                        JobObjectExtendedLimitInformation,
                        (&raw const info).cast(),
                        size_of_val(&info) as u32,
                    );
                }
                job as usize
            }
        });
        if job != 0 {
            // SAFETY: どちらの持ち手も有効（子プロセスの持ち手は child が持っている）。
            unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle() as _) };
        }
    }
    #[cfg(not(windows))]
    let _ = child;
}

/// ほかのプロセスが終わるのを待つ（起動し直すとき、前のアプリが片付いてから始めるため）。
pub fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        // SAFETY: 開いた持ち手を待って閉じるだけ。もう終わっていれば開けない。
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                WaitForSingleObject(h, limit.as_millis() as u32);
                CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (pid, limit);
}
