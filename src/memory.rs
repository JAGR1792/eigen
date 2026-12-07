//! Memoria proporcional (PSS) de este proceso y de Pear Desktop, si está abierto.

use std::fs;

pub fn self_kib() -> u64 {
    pss_kib("self").max(rss_kib("self"))
}

/// Suma el PSS de los procesos de Pear Desktop / YouTube Music.
pub fn pear_kib() -> u64 {
    let Ok(entries) = fs::read_dir("/proc") else {
        return 0;
    };

    let mut total = 0;
    for entry in entries.flatten() {
        let pid = entry.file_name();
        let pid = pid.to_string_lossy();
        if !pid.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline);
        if cmdline.contains("YouTube Music")
            || cmdline.contains("youtube-music")
            || cmdline.contains("pear-desktop")
        {
            total += pss_kib(&pid).max(rss_kib(&pid));
        }
    }
    total
}

pub fn format_mb(kib: u64) -> String {
    format!("{:.1} MB", kib as f64 / 1024.0)
}

fn pss_kib(pid: &str) -> u64 {
    field_kib(
        &fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default(),
        "Pss:",
    )
}

fn rss_kib(pid: &str) -> u64 {
    field_kib(
        &fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default(),
        "VmRSS:",
    )
}

fn field_kib(text: &str, prefix: &str) -> u64 {
    text.lines()
        .find_map(|line| {
            let rest = line.strip_prefix(prefix)?;
            rest.split_whitespace().next()?.parse().ok()
        })
        .unwrap_or(0)
}
