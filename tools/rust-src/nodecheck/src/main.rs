// nodecheck — 免费节点快速测活工具
// 用法: nodecheck <节点列表文件> [-o out.csv] [-t 超时毫秒,默认3000] [-c 并发数,默认256]
// 支持格式: ss:// vmess:// vless:// trojan:// hysteria2:// 及纯 host:port
// 输出: 终端摘要 + CSV（host,port,status,latency_ms），存活节点按延迟排序

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{BufWriter, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| val(*b).is_some()).collect();
    if bytes.len() < 4 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4 + 3);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in bytes {
        buf = (buf << 6) | val(b)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn find_json_str(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let i = s.find(&pat)? + pat.len();
    let rest = &s[i..];
    let c = rest.find(':')?;
    let rest = &rest[c + 1..];
    let start = rest.find('"')?;
    let end = rest[start + 1..].find('"')? + start + 1;
    Some(rest[start + 1..end].to_string())
}

fn find_json_num(s: &str, key: &str) -> Option<u16> {
    let pat = format!("\"{}\"", key);
    let i = s.find(&pat)? + pat.len();
    let rest = &s[i..];
    let c = rest.find(':')?;
    let rest = &rest[c + 1..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_hp(line: &str) -> Option<(String, u16)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
        return None;
    }
    let (scheme, rest) = match line.find("://") {
        Some(i) => (&line[..i], &line[i + 3..]),
        None => ("", line),
    };
    let rest = rest.split(|c| c == '?' || c == '#').next().unwrap_or(rest);
    if scheme == "vmess" {
        let dec = b64_decode(rest)?;
        let s = String::from_utf8_lossy(&dec);
        let add = find_json_str(&s, "add")?;
        let port = find_json_num(&s, "port")?;
        if add.is_empty() {
            return None;
        }
        return Some((add, port));
    }
    let body = rest.to_string();
    if !body.contains('@') && !body.contains(':') {
        // 可能整段是 base64（ss 旧格式）
        if let Some(dec) = b64_decode(&body) {
            let s = String::from_utf8_lossy(&dec).to_string();
            if s.contains('@') || s.contains(':') {
                return extract_hp(&s);
            }
        }
        return None;
    }
    let after_at = match body.rfind('@') {
        Some(i) => &body[i + 1..],
        None => &body[..],
    };
    let after_at = after_at.split('/').next().unwrap_or(after_at);
    // IPv6 [..]:port
    if after_at.starts_with('[') {
        let end = after_at.find(']')?;
        let host = &after_at[1..end];
        let port: u16 = after_at.get(end + 1..)?.strip_prefix(':')?.parse().ok()?;
        if host.is_empty() {
            return None;
        }
        return Some((host.to_string(), port));
    }
    let idx = after_at.rfind(':')?;
    let host = &after_at[..idx];
    let port: u16 = after_at[idx + 1..].parse().ok()?;
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port))
}

fn check_one(host: &str, port: u16, timeout: Duration) -> Result<u128, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns:{}", e))?
        .next()
        .ok_or_else(|| "dns:无解析".to_string())?;
    let start = Instant::now();
    TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("{}", e))?;
    Ok(start.elapsed().as_millis())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("用法: nodecheck <节点列表文件> [-o out.csv] [-t 超时毫秒] [-c 并发数]");
        std::process::exit(2);
    }
    let input = args[1].clone();
    let mut out_csv = String::from("nodecheck_result.csv");
    let mut timeout_ms: u64 = 3000;
    let mut conc: usize = 256;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                out_csv = args.get(i + 1).cloned().unwrap_or(out_csv);
                i += 2;
            }
            "-t" => {
                timeout_ms = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(3000);
                i += 2;
            }
            "-c" => {
                conc = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(256);
                if conc == 0 {
                    conc = 256;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    let timeout = Duration::from_millis(timeout_ms);

    let content = fs::read_to_string(&input).unwrap_or_else(|e| {
        eprintln!("读文件失败: {}", e);
        std::process::exit(2);
    });

    let mut seen: HashSet<String> = HashSet::new();
    let mut targets: Vec<(String, u16)> = Vec::new();
    for line in content.lines() {
        if let Some(hp) = extract_hp(line) {
            let key = format!("{}:{}", hp.0, hp.1);
            if seen.insert(key) {
                targets.push(hp);
            }
        }
    }
    if targets.is_empty() {
        eprintln!("没解析出任何 host:port，检查输入格式");
        std::process::exit(2);
    }
    println!("解析出 {} 个唯一目标，开始测活（超时 {}ms，并发 {}）...", targets.len(), timeout_ms, conc);
    let t0 = Instant::now();

    let (tx, rx) = mpsc::channel();
    let mut results: Vec<(String, u16, Option<u128>)> = Vec::new();
    for chunk in targets.chunks(conc) {
        let mut handles = Vec::new();
        for (h, p) in chunk {
            let tx = tx.clone();
            let h = h.clone();
            let p = *p;
            handles.push(std::thread::spawn(move || {
                let r = check_one(&h, p, timeout);
                let _ = tx.send((h, p, r.ok()));
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        while let Ok(msg) = rx.try_recv() {
            results.push(msg);
        }
    }
    while let Ok(msg) = rx.try_recv() {
        results.push(msg);
    }

    // 存活按延迟升序在前，死亡在后
    results.sort_by(|a, b| {
        let ka = a.2.map(|l| (0, l)).unwrap_or((1, 0));
        let kb = b.2.map(|l| (0, l)).unwrap_or((1, 0));
        ka.cmp(&kb)
    });

    let alive = results.iter().filter(|r| r.2.is_some()).count();
    let f = fs::File::create(&out_csv).unwrap_or_else(|e| {
        eprintln!("写结果失败: {}", e);
        std::process::exit(2);
    });
    let mut w = BufWriter::new(f);
    let _ = writeln!(w, "host,port,status,latency_ms");
    for (h, p, r) in &results {
        match r {
            Some(ms) => {
                let _ = writeln!(w, "{},{},alive,{}", h, p, ms);
            }
            None => {
                let _ = writeln!(w, "{},{},dead,", h, p);
            }
        }
    }
    let _ = w.flush();

    println!("测活完成：唯一目标 {}，存活 {}，死亡 {}，耗时 {:.1}s",
        results.len(), alive, results.len() - alive, t0.elapsed().as_secs_f64());
    println!("存活前 10 名:");
    for (h, p, r) in results.iter().filter(|r| r.2.is_some()).take(10) {
        println!("  {}:{}  {}ms", h, p, r.unwrap());
    }
    println!("结果已写入 {}", out_csv);
}
