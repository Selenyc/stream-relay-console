//! 直接通过 Win32 API 写入剪贴板（CF_UNICODETEXT），避免 WebView 异步剪贴板 API 触发权限弹窗。

#[cfg(windows)]
mod win {
    use std::{ptr, thread, time::Duration};
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    /// 已写好 UTF-16 文本（含结尾 NUL）的全局内存；未移交给系统前由本类型负责释放。
    pub(super) struct GlobalText(HGLOBAL);

    impl GlobalText {
        pub(super) fn new(text: &str) -> Result<Self, String> {
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let hmem = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(wide.as_slice()));
                if hmem.is_null() {
                    return Err("分配剪贴板内存失败".into());
                }
                let mem = GlobalText(hmem);
                let dst = GlobalLock(hmem) as *mut u16;
                if dst.is_null() {
                    return Err("锁定剪贴板内存失败".into());
                }
                ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(hmem);
                Ok(mem)
            }
        }

        /// 提交到已打开并清空的剪贴板；成功后内存所有权归系统，不能再释放。
        fn commit(self) -> Result<(), String> {
            if unsafe { SetClipboardData(CF_UNICODETEXT, self.0) }.is_null() {
                return Err("写入剪贴板失败".into());
            }
            std::mem::forget(self);
            Ok(())
        }

        #[cfg(test)]
        pub(super) fn read_back(&self) -> String {
            unsafe {
                let src = GlobalLock(self.0) as *const u16;
                assert!(!src.is_null());
                let len = (0..).take_while(|i| *src.add(*i) != 0).count();
                let text = String::from_utf16(std::slice::from_raw_parts(src, len)).unwrap();
                GlobalUnlock(self.0);
                text
            }
        }
    }

    impl Drop for GlobalText {
        fn drop(&mut self) {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }

    /// 已打开的剪贴板；离开作用域自动关闭。
    struct OpenedClipboard;

    impl OpenedClipboard {
        fn open() -> Result<Self, String> {
            // 剪贴板可能被其他程序短暂占用：最多重试 10 次
            for _ in 0..10 {
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Ok(OpenedClipboard);
                }
                thread::sleep(Duration::from_millis(30));
            }
            Err("剪贴板被其他程序占用，请稍后重试".into())
        }
    }

    impl Drop for OpenedClipboard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    pub fn set_text(text: &str) -> Result<(), String> {
        // 先完成分配与写入，最后才清空：准备阶段失败时原剪贴板内容保持不变
        let mem = GlobalText::new(text)?;
        let _clipboard = OpenedClipboard::open()?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err("清空剪贴板失败".into());
        }
        mem.commit()
    }
}

#[cfg(windows)]
pub use win::set_text;

#[cfg(not(windows))]
pub fn set_text(_text: &str) -> Result<(), String> {
    Err("仅支持 Windows".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::win::GlobalText;

    /// 只验证内存准备阶段，不打开也不改动真实剪贴板。
    #[test]
    fn prepares_text_without_touching_clipboard() {
        for text in ["", "诊断摘要 abc\n第二行 😀"] {
            assert_eq!(GlobalText::new(text).expect("准备内存").read_back(), text);
        }
    }
}
