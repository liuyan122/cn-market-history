// nodesync — 节点名单并发下载、去重、合并
// 用法: nodesync <配置文件> <输出文件>
// 配置格式（每行一个源，# 开头为注释）:
//   名称|URL[|单源输出文件]
// 例:
//   V2RayAggregator|https://raw.githubusercontent.com/mahdibland/V2RayAggregator/master/Eternity.txt
// 行为: 每源一个线程并发 spawn 系统 curl 下载（单源超时 30 秒，单源失败不影响其他源），
//       按行去重合并：去掉空行与 # 开头行，trim 后整行精确去重（不解析协议内容），
//       输出合并文件并向终端打印统计（各源条数、成功/失败、去重后总数、耗时）。
//       全部源失败退出码 1，部分或全部成功退出码 0；配置/参数错误退出码 2。
// 内存占用个位数 MB（行集合量级几万行无压力）。

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::process::Command;
use std::thread;
use std::time::Instant;

const CURL_TIMEOUT: &str = "30";

struct Source {
    name: String,
    url: String,
    out: Option<String>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("用法: nodesync <配置文件> <输出文件>");
        std::process::exit(2);
    }
    let cfg_path = &args[1];
    let out_path = &args[2];

    let mut sources: Vec<Source> = Vec::new();
    match fs::read_to_string(cfg_path) {
        Ok(content) => {
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() < 2 {
                    eprintln!("配置行格式不对（应为 名称|URL[|单源输出文件]）: {}", line);
                    continue;
                }
                sources.push(Source {
                    name: parts[0].trim().to_string(),
                    url: parts[1].trim().to_string(),
                    out: parts.get(2).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                });
            }
        }
        Err(e) => {
            eprintln!("读配置失败: {}", e);
            std::process::exit(2);
        }
    }
    if sources.is_empty() {
        eprintln!("没有有效源，退出");
        std::process::exit(2);
    }

    let start = Instant::now();
    // 并发下载：每源一个线程，spawn 系统 curl（零第三方依赖）
    let handles: Vec<_> = sources
        .into_iter()
        .map(|s| {
            thread::spawn(move || {
                let res = Command::new("curl")
                    .args(["-fsSL", "-m", CURL_TIMEOUT, &s.url])
                    .output();
                match res {
                    Ok(o) if o.status.success() && !o.stdout.is_empty() => {
                        if let Some(p) = &s.out {
                            if let Ok(mut f) = fs::File::create(p) {
                                let _ = f.write_all(&o.stdout);
                            }
                        }
                        (s.name, Ok(String::from_utf8_lossy(&o.stdout).into_owned()))
                    }
                    Ok(o) => {
                        let err = if o.status.success() {
                            "空内容".to_string()
                        } else {
                            format!("curl 退出码 {}", o.status.code().unwrap_or(-1))
                        };
                        (s.name, Err(err))
                    }
                    Err(e) => (s.name, Err(format!("无法启动 curl: {}", e))),
                }
            })
        })
        .collect();

    let mut ok_cnt = 0usize;
    let mut fail_cnt = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    let mut merged = String::new();
    for h in handles {
        let (name, res) = match h.join() {
            Ok(pair) => pair,
            Err(_) => (String::from("未知源"), Err("线程崩溃".to_string())),
        };
        match res {
            Ok(text) => {
                let mut n = 0usize;
                for line in text.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') {
                        continue;
                    }
                    n += 1;
                    if seen.insert(t.to_string()) {
                        merged.push_str(t);
                        merged.push('\n');
                    }
                }
                println!("源[{}] 成功 {} 条", name, n);
                ok_cnt += 1;
            }
            Err(e) => {
                eprintln!("源[{}] 失败: {}", name, e);
                fail_cnt += 1;
            }
        }
    }
    if let Err(e) = fs::write(out_path, merged.as_bytes()) {
        eprintln!("写输出失败: {}", e);
        std::process::exit(2);
    }
    println!(
        "合并完成：成功 {} 源 / 失败 {} 源，去重后 {} 条，输出 {}，耗时 {:.1}s",
        ok_cnt,
        fail_cnt,
        seen.len(),
        out_path,
        start.elapsed().as_secs_f64()
    );
    if ok_cnt == 0 {
        std::process::exit(1);
    }
}
