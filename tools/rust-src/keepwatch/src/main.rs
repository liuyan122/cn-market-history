// keepwatch — 常驻心跳小工具
// 用法: keepwatch <配置文件> [日志文件]
// 配置格式（每行一个目标，# 开头为注释）:
//   名称|host:port|间隔秒
// 例:
//   本机服务|127.0.0.1:25725|60
//   魔搭接口|api-inference.modelscope.cn:443|300
// 行为: 按各自间隔对每个目标做 TCP 连通探测，结果追加写日志；
//       日志超过 10MB 自动轮转为 .old。内存占用个位数 MB。
// 时间戳为 UTC。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Target {
    name: String,
    host: String,
    port: u16,
    interval: u64,
    last: Option<Instant>,
}

fn fmt_time(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mth = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mth <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mth, d, h, m, s)
}

fn now_ts() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn check(host: &str, port: u16) -> Result<u128, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("dns:{}", e))?
        .next()
        .ok_or_else(|| "dns:无解析".to_string())?;
    let start = Instant::now();
    TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| format!("{}", e))?;
    Ok(start.elapsed().as_millis())
}

const LOG_LIMIT: u64 = 10 * 1024 * 1024;

fn append_log(log_path: &Path, line: &str) {
    if let Ok(meta) = fs::metadata(log_path) {
        if meta.len() > LOG_LIMIT {
            let old = log_path.with_extension("old");
            let _ = fs::remove_file(&old);
            let _ = fs::rename(log_path, &old);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "{}", line);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("用法: keepwatch <配置文件> [日志文件]");
        std::process::exit(2);
    }
    let cfg_path = args[1].clone();
    let log_path = args.get(2).cloned().unwrap_or_else(|| "keepwatch.log".to_string());
    let log_path = std::path::PathBuf::from(log_path);

    let mut targets: Vec<Target> = Vec::new();
    if let Ok(content) = fs::read_to_string(&cfg_path) {
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() < 3 {
                eprintln!("配置行格式不对（应为 名称|host:port|间隔秒）: {}", line);
                continue;
            }
            let hp: Vec<&str> = parts[1].rsplitn(2, ':').collect();
            if hp.len() != 2 {
                eprintln!("host:port 解析失败: {}", parts[1]);
                continue;
            }
            let port: u16 = match hp[0].parse() {
                Ok(p) => p,
                Err(_) => {
                    eprintln!("端口不对: {}", parts[1]);
                    continue;
                }
            };
            targets.push(Target {
                name: parts[0].trim().to_string(),
                host: hp[1].to_string(),
                port,
                interval: parts[2].trim().parse().unwrap_or(60).max(5),
                last: None,
            });
        }
    }
    if targets.is_empty() {
        eprintln!("没有有效的监控目标，退出");
        std::process::exit(2);
    }
    println!("keepwatch 启动：{} 个目标，日志 {}", targets.len(), log_path.display());
    for t in &targets {
        println!("  {} -> {}:{} 每 {}s", t.name, t.host, t.port, t.interval);
    }

    loop {
        for t in targets.iter_mut() {
            let due = match t.last {
                None => true,
                Some(l) => l.elapsed().as_secs() >= t.interval,
            };
            if !due {
                continue;
            }
            t.last = Some(Instant::now());
            let name = t.name.clone();
            let host = t.host.clone();
            let port = t.port;
            let r = check(&host, port);
            let ts = fmt_time(now_ts());
            let line = match r {
                Ok(ms) => format!("{} | {} | {}:{} | OK {}ms", ts, name, host, port, ms),
                Err(e) => format!("{} | {} | {}:{} | FAIL {}", ts, name, host, port, e),
            };
            println!("{}", line);
            append_log(&log_path, &line);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
