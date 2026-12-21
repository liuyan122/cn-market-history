// mktpack — 行情 CSV 清洗 + 打包工具
// 用法: mktpack <输入目录> <输出目录> [--pack]
//   清洗: 逐文件校验日期列与数值列、剔除坏行与重复行，输出同名干净 CSV
//   --pack: 把清洗结果打成 tar 包（<输出目录>.tar）
// 全程零第三方依赖，静态编译单文件可执行。

use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;

fn looks_like_date(s: &str) -> bool {
    let t = s.trim();
    let b = t.as_bytes();
    // 完整日期 YYYY-MM-DD（后面可跟时间后缀）
    if b.len() >= 10 {
        let d = &t[..10];
        let db = d.as_bytes();
        if db[4] == b'-' && db[7] == b'-' {
            let ok = d.chars().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() }
            });
            if ok {
                return true;
            }
        }
    }
    // 纯数字 YYYYMMDD
    if b.len() == 8 && b.iter().all(|c| c.is_ascii_digit()) {
        return true;
    }
    false
}

fn is_num(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.parse::<f64>().is_ok()
}

struct CleanStat {
    total: usize,
    kept: usize,
    dup: usize,
    bad: usize,
}

fn clean_file(src: &Path, dst: &Path) -> std::io::Result<CleanStat> {
    let content = fs::read_to_string(src)?;
    let mut header: Option<String> = None;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out_lines: Vec<String> = Vec::new();
    let mut stat = CleanStat { total: 0, kept: 0, dup: 0, bad: 0 };

    for (idx, line) in content.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        // 首行若不是日期开头，当作表头保留
        if idx == 0 && !looks_like_date(fields[0]) {
            header = Some(line.to_string());
            continue;
        }
        stat.total += 1;
        if fields.len() < 5 {
            stat.bad += 1;
            continue;
        }
        if !looks_like_date(fields[0]) {
            stat.bad += 1;
            continue;
        }
        // 后几列里至少 3 列是数值（兼容 代码,日期,... 与 日期,开,高,低,收,... 两种布局）
        let numeric_cnt = fields[1..fields.len().min(6)].iter().filter(|f| is_num(f)).count();
        if numeric_cnt < 3 {
            stat.bad += 1;
            continue;
        }
        // 去重键：日期 + 第一列非数值字段（可能是代码）
        let key = if is_num(fields[1]) {
            fields[0].trim().to_string()
        } else {
            format!("{}|{}", fields[1].trim(), fields[0].trim())
        };
        if !seen.insert(key) {
            stat.dup += 1;
            continue;
        }
        out_lines.push(line.to_string());
        stat.kept += 1;
    }

    let mut f = fs::File::create(dst)?;
    if let Some(h) = header {
        writeln!(f, "{}", h)?;
    }
    for l in &out_lines {
        writeln!(f, "{}", l)?;
    }
    f.flush()?;
    Ok(stat)
}

// ---- 手写 tar 打包（ustar 格式） ----
fn tar_append(buf: &mut Vec<u8>, name: &str, data: &[u8]) {
    let mut header = [0u8; 512];
    let nb = name.as_bytes();
    let n = nb.len().min(100);
    header[..n].copy_from_slice(&nb[..n]);
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    let size_field = format!("{:011o}", data.len());
    header[124..124 + 11].copy_from_slice(size_field.as_bytes());
    header[136..136 + 11].copy_from_slice(b"00000000000");
    header[156] = b'0';
    header[257..262].copy_from_slice(b"ustar");
    header[263..265].copy_from_slice(b"00");
    header[148..156].copy_from_slice(b"        "); // 校验和位先置空格
    let sum: u64 = header.iter().map(|&b| b as u64).sum();
    let chk = format!("{:06o}\u{0} ", sum);
    header[148..156].copy_from_slice(chk.as_bytes());
    buf.extend_from_slice(&header);
    buf.extend_from_slice(data);
    let pad = (512 - data.len() % 512) % 512;
    buf.extend(std::iter::repeat(0u8).take(pad));
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("用法: mktpack <输入目录> <输出目录> [--pack]");
        std::process::exit(2);
    }
    let in_dir = Path::new(&args[1]);
    let out_dir = Path::new(&args[2]);
    let pack = args.iter().any(|a| a == "--pack");

    if !in_dir.is_dir() {
        eprintln!("输入目录不存在: {}", in_dir.display());
        std::process::exit(2);
    }
    fs::create_dir_all(out_dir).unwrap_or_else(|e| {
        eprintln!("建输出目录失败: {}", e);
        std::process::exit(2);
    });

    let mut entries: Vec<_> = fs::read_dir(in_dir)
        .unwrap_or_else(|e| {
            eprintln!("读输入目录失败: {}", e);
            std::process::exit(2);
        })
        .filter_map(|e| e.ok())
        .filter(|e| {
            let p = e.path();
            p.is_file() && p.extension().map(|x| x == "csv").unwrap_or(false)
        })
        .collect();
    entries.sort_by_key(|e| e.file_name());

    if entries.is_empty() {
        eprintln!("输入目录里没有 CSV 文件");
        std::process::exit(2);
    }

    let mut archive: Vec<u8> = Vec::new();
    let mut packed_names: Vec<String> = Vec::new();
    let mut tot_total = 0usize;
    let mut tot_kept = 0usize;
    let mut tot_dup = 0usize;
    let mut tot_bad = 0usize;

    for e in &entries {
        let name = e.file_name().to_string_lossy().to_string();
        let dst = out_dir.join(&name);
        match clean_file(&e.path(), &dst) {
            Ok(s) => {
                println!("{:<32} 共 {:>7} 行  保留 {:>7}  去重 {:>5}  剔坏 {:>5}",
                    name, s.total, s.kept, s.dup, s.bad);
                tot_total += s.total;
                tot_kept += s.kept;
                tot_dup += s.dup;
                tot_bad += s.bad;
                if pack {
                    let data = fs::read(&dst).unwrap_or_default();
                    tar_append(&mut archive, &name, &data);
                    packed_names.push(name);
                }
            }
            Err(err) => println!("{:<32} 清洗失败: {}", name, err),
        }
    }

    println!("汇总: {} 个文件，共 {} 行，保留 {}，去重 {}，剔坏 {}",
        entries.len(), tot_total, tot_kept, tot_dup, tot_bad);

    if pack {
        archive.extend_from_slice(&[0u8; 1024]); // tar 结束块
        let tar_path = out_dir.with_extension("tar");
        fs::write(&tar_path, &archive).unwrap_or_else(|e| {
            eprintln!("写 tar 失败: {}", e);
            std::process::exit(2);
        });
        println!("已打包 {} 个文件 -> {}（{} 字节）",
            packed_names.len(), tar_path.display(), archive.len());
    }
}
