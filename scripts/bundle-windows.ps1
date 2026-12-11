param(
    [Alias("app-only")]
    [switch]$AppOnly
)

$ErrorActionPreference = "Stop"

if ($args.Count -gt 0) {
    throw "未知参数: $($args -join ' ')"
}

function Invoke-Cargo {
    param(
        [Parameter(Mandatory = $true)]
        [string[]]$Arguments
    )

    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "cargo 命令失败（退出码 $LASTEXITCODE）：cargo $($Arguments -join ' ')"
    }
}

$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

$target = "x86_64-pc-windows-msvc"
$versionMatch = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version = "([^"]+)"' | Select-Object -First 1
$version = $versionMatch.Matches.Groups[1].Value
if ([string]::IsNullOrWhiteSpace($version)) {
    throw "无法从 Cargo.toml 读取版本号"
}

$appName = "Zcv"
$distributionName = "${appName}_${version}_windows_x86_64"
$outputDirectory = Join-Path $root "target\$target\release"
$appDirectory = Join-Path $outputDirectory $appName
$zipPath = Join-Path $outputDirectory "$distributionName.zip"
$binaryPath = Join-Path $outputDirectory "Zcv.exe"
$helperPath = Join-Path $outputDirectory "zcv-update-helper.exe"
$pdbPath = Join-Path $outputDirectory "Zcv.pdb"
$iconPath = Join-Path $root "packaging\Zcv.ico"

if (-not (Test-Path -LiteralPath $iconPath -PathType Leaf)) {
    throw "应用图标不存在: $iconPath；请先在 macOS 上运行 scripts/generate-app-icons"
}

if (-not $env:ZCV_BUILD_ID) {
    $commit = & git rev-parse HEAD
    if ($LASTEXITCODE -ne 0) { throw "无法取得构建提交" }
    $env:ZCV_BUILD_ID = "$commit-$target-$([Guid]::NewGuid().ToString('N'))"
}
Write-Host "==> cargo build --release -p Zcv --target $target"
Invoke-Cargo -Arguments @("build", "--release", "-p", "Zcv", "--target", $target)
Write-Host "==> cargo build --release -p zcv-update --bin zcv-update-helper --target $target"
Invoke-Cargo -Arguments @(
    "build", "--release", "-p", "zcv-update", "--bin", "zcv-update-helper", "--target", $target
)

foreach ($requiredPath in @($binaryPath, $helperPath, $pdbPath)) {
    if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf)) {
        throw "构建产物不存在: $requiredPath"
    }
}

Write-Host "==> 组装 $appDirectory"
if (Test-Path -LiteralPath $appDirectory) {
    Remove-Item -LiteralPath $appDirectory -Recurse -Force
}
New-Item -ItemType Directory -Path $appDirectory | Out-Null
Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $appDirectory "Zcv.exe")
Copy-Item -LiteralPath $helperPath -Destination (Join-Path $appDirectory "zcv-update-helper.exe")
# 归档与发布包一致的 EXE，并核对 PDB GUID 与 age。
$symbolsDirectory = Join-Path $outputDirectory "symbols-windows"
New-Item -ItemType Directory -Force -Path $symbolsDirectory | Out-Null
Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $symbolsDirectory "Zcv.exe")
Copy-Item -LiteralPath $pdbPath -Destination (Join-Path $symbolsDirectory "Zcv.pdb")
& python scripts/verify-debug-symbols (Join-Path $symbolsDirectory "Zcv.exe") (Join-Path $symbolsDirectory "Zcv.pdb") (Join-Path $symbolsDirectory "manifest.json")
if ($LASTEXITCODE -ne 0) { throw "发布二进制与 PDB 不匹配" }
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText((Join-Path $appDirectory "version.txt"), $version, $utf8NoBom)

if (-not $AppOnly) {
    Write-Host "==> $zipPath"
    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -LiteralPath $zipPath -Force
    }
    Compress-Archive -LiteralPath $appDirectory -DestinationPath $zipPath
}

Write-Host ""
Write-Host "完成:"
Write-Host "  $appDirectory"
if (-not $AppOnly) {
    Write-Host "  $zipPath"
}
