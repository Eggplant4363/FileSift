//! 开机自启：Windows HKCU Run 键登记当前 exe 路径，保证监视收件箱常驻。
//! 打开 Run 键失败或登记失败时静默降级（仅记日志，不阻塞主流程）。
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE};
use winreg::RegKey;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "FileSift";

/// enabled=true 登记开机自启（当前 exe 路径）；false 移除登记。
pub fn apply(enabled: bool) {
    let root =
        match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_WRITE | KEY_SET_VALUE)
        {
            Ok(k) => k,
            Err(e) => {
                log::warn!("开机自启 Run 键打开失败: {e}");
                return;
            }
        };
    if enabled {
        match std::env::current_exe() {
            Ok(exe) => {
                let _ = root.set_value(VALUE_NAME, &exe.to_string_lossy().to_string());
            }
            Err(e) => log::warn!("当前 exe 路径获取失败，跳过开机自启登记: {e}"),
        }
    } else {
        let _ = root.delete_value(VALUE_NAME);
    }
}