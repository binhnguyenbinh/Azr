// Kiem tra bo icon thuc te tren may nay: cargo run -p azr-platform --example check_pack
// Khong can Azr dang chay; chi doc %APPDATA%\Azr\iconpack.
fn main() {
    let cfg = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
        .join("Azr")
        .join("iconpack");
    azr_platform::iconpack::configure(&cfg, true);
    println!("pack dir : {}", cfg.display());
    println!("pack size: {}", azr_platform::iconpack::count());
    let apps = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Users\BinhNguyen\AppData\Local\Programs\Zalo\Zalo-26.11.12\Zalo.exe",
        r"C:\Users\BinhNguyen\AppData\Roaming\Telegram Desktop\Telegram.exe",
        r"C:\Users\BinhNguyen\AppData\Local\Programs\ai.opencode.desktop\OpenCode.exe",
        r"D:\Steam\Steam.exe",
        r"C:\Windows\explorer.exe",
        r"C:\Windows\System32\calc.exe",
        r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE",
    ];
    let mut miss = 0;
    for a in apps {
        match azr_platform::iconpack::lookup(a) {
            Some(p) => println!(
                "  ok   {:>12} -> {}",
                a.rsplit('\\').next().unwrap(),
                p.rsplit('\\').next().unwrap()
            ),
            None => {
                miss += 1;
                println!("  none {:>12}", a.rsplit('\\').next().unwrap());
            }
        }
    }
    // explorer/calc co the thieu trong pack; zalo/telegram/opencode/steam/winword thi phai co
    assert_eq!(miss, 0, "co app khong tim duoc icon trong pack");
    println!("tat ca deu co icon trong pack");
}
