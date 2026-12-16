use std::io::Write;
use std::sync::Mutex;

const RECENT_LINES: usize = 500;

static BUFFER: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

use std::collections::VecDeque;

pub fn init(log_path: &std::path::Path) {
    let _ = std::fs::create_dir_all(log_path);
    let file_result = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path.join("casarust.log"));
    let file = std::sync::Arc::new(Mutex::new(file_result.ok()));

    struct FileTee {
        file: std::sync::Arc<Mutex<Option<std::fs::File>>>,
    }
    impl Write for FileTee {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let line = String::from_utf8_lossy(buf).trim_end().to_string();
            if !line.is_empty() {
                if let Ok(mut b) = BUFFER.lock() {
                    b.push_back(line);
                    while b.len() > RECENT_LINES {
                        b.pop_front();
                    }
                }
            }
            if let Ok(mut guard) = self.file.lock() {
                if let Some(f) = guard.as_mut() {
                    let _ = f.write_all(buf);
                }
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,casarust=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(move || FileTee { file: file.clone() })
        .try_init();
}

pub fn recent_lines(n: usize) -> Vec<String> {
    match BUFFER.lock() {
        Ok(b) => b.iter().rev().take(n).rev().cloned().collect(),
        Err(_) => Vec::new(),
    }
}
