use serde_json::json;

/// Listening TCP ports parsed from /proc/net/tcp and /proc/net/tcp6 (state 0A = LISTEN).
pub fn listening_ports() -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(content) = std::fs::read_to_string(file) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 4 {
                continue;
            }
            if cols[3] != "0A" {
                continue;
            }
            let local = cols[1];
            let Some(port_str) = local.rsplit(':').next() else {
                continue;
            };
            let Ok(port) = u16::from_str_radix(port_str, 16) else {
                continue;
            };
            if seen.insert(port) {
                let process = process_for_port(port);
                out.push(json!({ "port": port, "process": process }));
            }
        }
    }
    out
}

fn process_for_port(port: u16) -> String {
    // find inode -> pid via /proc scan (bounded work, cached enough for small systems)
    let mut inodes = std::collections::HashSet::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(content) = std::fs::read_to_string(file) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            if cols[3] == "0A" {
                if let Some(p) = cols[1].rsplit(':').next() {
                    if u16::from_str_radix(p, 16) == Ok(port) {
                        inodes.insert(cols[9].to_string());
                    }
                }
            }
        }
    }
    if inodes.is_empty() {
        return String::new();
    }
    let Ok(proc_dir) = std::fs::read_dir("/proc") else {
        return String::new();
    };
    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(fd_dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fd_dir.flatten() {
            if let Ok(link) = std::fs::read_link(fd.path()) {
                let link = link.to_string_lossy();
                if let Some(inode) = link.strip_prefix("socket:[") {
                    if inodes.contains(inode.trim_end_matches(']')) {
                        if let Ok(cmd) = std::fs::read_to_string(format!("/proc/{pid}/cmdline")) {
                            let cmd = cmd.replace('\0', " ");
                            return cmd.trim().chars().take(80).collect();
                        }
                        return pid.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

/// Local IPv4/IPv6 addresses with their interface names, via getifaddrs.
pub fn local_addresses() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa: &libc::ifaddrs = &*cur;
            if !ifa.ifa_addr.is_null() {
                let family = (*ifa.ifa_addr).sa_family as i32;
                if family == libc::AF_INET {
                    let sockaddr = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let octets = sockaddr.sin_addr.s_addr.to_ne_bytes();
                    let iface = std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_string_lossy()
                        .into_owned();
                    out.push((
                        format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]),
                        iface,
                    ));
                } else if family == libc::AF_INET6 {
                    let sockaddr = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    let octets = sockaddr.sin6_addr.s6_addr;
                    let iface = std::ffi::CStr::from_ptr(ifa.ifa_name)
                        .to_string_lossy()
                        .into_owned();
                    let ip = std::net::Ipv6Addr::from(octets);
                    out.push((ip.to_string(), iface));
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}
