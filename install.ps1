$ErrorActionPreference = "Stop"

$InstallDir = Join-Path $env:LOCALAPPDATA "unirepo\bin"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

$ExePath = Join-Path $InstallDir "unirepo.exe"
$RepoApi = "https://api.github.com/repos/hollowthemodder/unirepo/releases/latest"

Write-Host ":: Installing UniRepo for Windows..." -ForegroundColor Cyan

$Downloaded = $false
try {
    $Release = Invoke-RestMethod -Uri $RepoApi -Headers @{ "User-Agent" = "unirepo-installer" }
    $Asset = $Release.assets | Where-Object { $_.name -like "*windows*.exe" -or $_.name -eq "unirepo.exe" } | Select-Object -First 1
    if ($Asset) {
        Write-Host ":: Downloading $($Asset.name)..."
        Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $ExePath
        $Downloaded = $true
    }
} catch {
    Write-Host ":: No prebuilt release asset found, falling back to cargo build..." -ForegroundColor Yellow
}

if (-not $Downloaded) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Error "Rust/Cargo is not installed and no release binary was found. Install Rust from https://rustup.rs/ and re-run."
        exit 1
    }
    $TmpDir = Join-Path $env:TEMP "unirepo-src"
    if (Test-Path $TmpDir) { Remove-Item -Recurse -Force $TmpDir }
    git clone --depth 1 https://github.com/hollowthemodder/unirepo.git $TmpDir
    Push-Location $TmpDir
    cargo build --release
    Copy-Item "target\release\unirepo.exe" $ExePath -Force
    Pop-Location
    Remove-Item -Recurse -Force $TmpDir
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$Parts = if ($UserPath) { $UserPath -split ";" } else { @() }
if ($Parts -notcontains $InstallDir) {
    $NextPath = if ($UserPath) { "$UserPath;$InstallDir" } else { $InstallDir }
    [Environment]::SetEnvironmentVariable("Path", $NextPath, "User")
    Write-Host ":: Added '$InstallDir' to User PATH." -ForegroundColor Green
}

Write-Host "✓ UniRepo installed to $ExePath" -ForegroundColor Green
Write-Host "  Open a new terminal and run: unirepo -Sy"
