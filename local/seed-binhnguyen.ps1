# Chuan bi cau hinh Azr cho may nay: icon pack, dock pins, vai key settings.
# Chay lai moi khi doi bo icon. Khong can Azr dang tat; restart Azr sau khi chay.
$ErrorActionPreference = 'Stop'
$cfg = Join-Path $env:APPDATA 'Azr'
New-Item -ItemType Directory -Force -Path $cfg, (Join-Path $cfg 'iconpack') | Out-Null

# 1. Bo icon cua WacOS -> icon pack cua Azr (ten file = ten exe)
$src = Join-Path $env:APPDATA 'Shell\icones-dock'
if (Test-Path $src) {
    Copy-Item (Join-Path $src '*.png') (Join-Path $cfg 'iconpack') -Force
}
# bo sung icon rieng cua may nay (Finder.png trich tu WacOSFinder.exe)
Copy-Item (Join-Path $PSScriptRoot 'icons\*.png') (Join-Path $cfg 'iconpack') -Force -ErrorAction SilentlyContinue
"iconpack: {0} png" -f (Get-ChildItem (Join-Path $cfg 'iconpack') -Filter *.png).Count

# 2. Dock pins (path<TAB>ten)
$pins = @(
    "C:\Windows\explorer.exe`tFinder"
    "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe`tMicrosoft Edge"
    "C:\Users\BinhNguyen\AppData\Local\Programs\ai.opencode.desktop\OpenCode.exe`tOpenCode"
    "C:\Users\BinhNguyen\AppData\Local\Programs\Zalo\Zalo-26.11.12\Zalo.exe`tZalo"
    "C:\Users\BinhNguyen\AppData\Roaming\Telegram Desktop\Telegram.exe`tTelegram"
    "C:\Users\BinhNguyen\AppData\Local\Programs\Antigravity\Antigravity.exe`tAntigravity"
    "D:\Steam\Steam.exe`tSteam"
)
Set-Content -Path (Join-Path $cfg 'pins.txt') -Value $pins -Encoding UTF8

# 3. Settings: chi sua key co that, giu nguyen phan con lai
$file = Join-Path $cfg 'settings.cfg'
$want# Azr ghi de settings.cfg bang trang thai trong bo nho, nen phai tat Azr truoc khi chay script.
 = [ordered]@{
    takeover        = 'true'
    dock            = 'fixed'
    lang            = 'vi'
    icon_pack       = 'true'
    clock_24h       = 'true'
    main_display    = 0
    autostart       = 'true'
    menubar         = 'true'
    menubar_bottom  = 'true'   # bar on the bottom edge, left/right of the Dock
    shortcut_search = '8,32'   # Win + Space = Spotlight (8 = WIN, 32 = VK_SPACE)
}
if (-not (Test-Path $file)) {
    Set-Content -Path $file -Value "# Azr settings" -Encoding UTF8
}
$lines = @(Get-Content $file)
foreach ($k in $want.Keys) {
    $v = [string]$want[$k]
    if ($lines -match "^$k=") {
        $lines = $lines -replace "^$k=.*", "$k=$v"
    } else {
        $lines += "$k=$v"
    }
}
Set-Content -Path $file -Value $lines -Encoding UTF8
"settings.cfg: da cap nhat " + (($want.Keys) -join ', ')
