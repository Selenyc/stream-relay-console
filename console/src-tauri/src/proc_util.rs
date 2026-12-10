//! 外部进程执行公共工具：
//! - Windows 下一律 `CREATE_NO_WINDOW (0x08000000)`，杜绝 cmd 黑框；
//! - 严格超时（超时即 kill），stdout/stderr 独立线程读取避免管道死锁；
//! - 每路输出有字节上限，超限后继续排空管道（不阻塞子进程）并标记 `truncated`；
//! - 控制台输出按行解码：合法 UTF-8 直接使用，否则按 GBK（CP936）安全解码，绝不 panic。

use std::ffi::OsStr;
use std::io::{ErrorKind, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Windows `CREATE_NO_WINDOW` 进程创建标志。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// stdout / stderr 各自最多保留的字节数；超出部分读出后丢弃。
pub const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;

/// 外部命令执行结果。
#[derive(Debug, Clone, Default)]
pub struct CmdOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// stdout 或 stderr 超过 `MAX_STREAM_BYTES`，文本不完整
    pub truncated: bool,
    pub elapsed_ms: u64,
}

impl CmdOutput {
    pub fn success(&self) -> bool {
        !self.timed_out && self.status == Some(0)
    }

    /// stdout + stderr 合并文本（用于错误提示）。
    pub fn combined(&self) -> String {
        let mut s = self.stdout.trim_end().to_string();
        let err = self.stderr.trim();
        if !err.is_empty() {
            if !s.is_empty() {
                s.push('\n');
            }
            s.push_str(err);
        }
        s
    }
}

/// 创建一个不会弹出控制台窗口的 `Command`。
pub fn new_command<S: AsRef<OsStr>>(program: S) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// 读到 EOF，但最多保留 `limit` 字节；返回（保留内容，是否截断）。
/// 达到上限后仍继续读取并丢弃，避免管道写满导致子进程卡死。
fn read_capped<R: Read>(mut src: R, limit: usize) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        match src.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let keep = n.min(limit - buf.len());
                buf.extend_from_slice(&chunk[..keep]);
                truncated |= keep < n;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if truncated {
        // 去掉末行被切断的半个 UTF-8 字符，否则整行会被误判为 GBK 而乱码
        let line = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        if let Err(e) = std::str::from_utf8(&buf[line..]) {
            if e.error_len().is_none() {
                buf.truncate(line + e.valid_up_to());
            }
        }
    }
    (buf, truncated)
}

fn spawn_reader<R: Read + Send + 'static>(src: Option<R>) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(src.map(|r| read_capped(r, MAX_STREAM_BYTES)).unwrap_or_default());
    });
    rx
}

/// 带超时执行命令（stdin 置空）。超时会强制结束子进程，并标记 `timed_out`。
pub fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<CmdOutput, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let program = format!("{:?}", cmd.get_program());
    let start = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动进程 {program}：{e}"))?;

    let rx_out = spawn_reader(child.stdout.take());
    let rx_err = spawn_reader(child.stderr.take());

    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(format!("等待进程 {program} 失败：{e}"));
            }
        }
    };

    // 子进程结束后管道应很快关闭；若有孙进程持有句柄，最多再等 1.5 秒后放弃
    let grace = Duration::from_millis(1500);
    let (stdout, out_truncated) = rx_out.recv_timeout(grace).unwrap_or_default();
    let (stderr, err_truncated) = rx_err.recv_timeout(grace).unwrap_or_default();

    Ok(CmdOutput {
        status,
        stdout: decode_console_bytes(&stdout),
        stderr: decode_console_bytes(&stderr),
        timed_out,
        truncated: out_truncated || err_truncated,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

/// 便捷封装：程序 + 参数 + 超时。
pub fn run<S: AsRef<OsStr>>(program: S, args: &[&str], timeout: Duration) -> Result<CmdOutput, String> {
    let mut cmd = new_command(program);
    cmd.args(args);
    run_with_timeout(cmd, timeout)
}

/// 单行字节解码：合法 UTF-8 直接返回；否则按 GBK 解码（非法字节替换为 U+FFFD）。
pub fn decode_line(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::GBK.decode(bytes);
            text.into_owned()
        }
    }
}

/// 多行字节解码：去除 UTF-8 BOM，逐行判定编码（支持 UTF-8 与 GBK 混排），统一 `\n` 换行。
pub fn decode_console_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.replace("\r\n", "\n");
    }
    let mut out = String::with_capacity(bytes.len() + 16);
    for (i, raw) in bytes.split(|b| *b == b'\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        out.push_str(&decode_line(raw));
    }
    out
}

/// 当前 Unix 毫秒时间戳。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_mixed_utf8_and_gbk_lines() {
        // "成功" 的 GBK 编码为 B3 C9 B9 A6
        let mut bytes = b"[SC] QueryServiceConfig \xB3\xC9\xB9\xA6\r\n".to_vec();
        bytes.extend_from_slice("中文 UTF-8 行\r\n".as_bytes());
        let text = decode_console_bytes(&bytes);
        assert!(text.contains("QueryServiceConfig 成功"));
        assert!(text.contains("中文 UTF-8 行"));
        assert!(!text.contains('\r'));
    }

    #[test]
    fn capped_reader_truncates_and_drains() {
        // 超限：只保留上限字节，但必须把数据源读到 EOF
        let mut src = std::io::Cursor::new(vec![b'x'; 100_000]);
        let (buf, truncated) = read_capped(&mut src, 10_000);
        assert_eq!(buf.len(), 10_000);
        assert!(truncated);
        assert_eq!(src.position(), 100_000, "超限后仍需排空数据源");
        // 恰好等于上限、以及空输入都不算截断
        assert_eq!(read_capped(&[b'y'; 10_000][..], 10_000), (vec![b'y'; 10_000], false));
        assert_eq!(read_capped(&b""[..], 10), (Vec::new(), false));
    }

    #[test]
    fn capped_reader_keeps_utf8_boundary() {
        // 每个汉字 3 字节：上限切在第二行第 2 个字中间
        let (buf, truncated) = read_capped("首行\n中文字".as_bytes(), 7 + 4);
        assert!(truncated);
        assert_eq!(decode_console_bytes(&buf), "首行\n中");
    }

    #[test]
    fn decode_invalid_bytes_never_panics() {
        let bytes = [0xFF, 0xFE, 0x81, 0x00, 0xC3];
        let _ = decode_console_bytes(&bytes);
        let _ = decode_line(&bytes);
    }

    #[test]
    fn strips_utf8_bom() {
        let bytes = b"\xEF\xBB\xBF{\"a\":1}";
        assert_eq!(decode_console_bytes(bytes), "{\"a\":1}");
    }
}
