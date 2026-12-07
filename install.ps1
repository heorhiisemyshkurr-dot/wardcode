# Installs WardCode on Windows:
#   irm https://raw.githubusercontent.com/heorhiisemyshkurr-dot/wardcode/main/install.ps1 | iex
# Downloads wardcode.exe from the latest GitHub release into
# %LOCALAPPDATA%\Programs\wardcode and adds that folder to your user PATH.
# Settings (environment variables, all optional):
#   WARDCODE_INSTALL_DIR   another folder to install into
#   WARDCODE_DOWNLOAD_URL  another address of the file (a mirror, or a test server)
#   WARDCODE_NO_MODIFY_PATH=1  leave PATH alone

$ErrorActionPreference = 'Stop'
$Repo = 'heorhiisemyshkurr-dot/wardcode'
$Asset = 'wardcode-windows-x86_64.exe'

function Install-WardCode {
    if (-not [Environment]::Is64BitOperatingSystem) {
        throw 'WardCode needs 64-bit Windows.'
    }
    $dir = $env:WARDCODE_INSTALL_DIR
    if (-not $dir) { $dir = Join-Path $env:LOCALAPPDATA 'Programs\wardcode' }
    $url = $env:WARDCODE_DOWNLOAD_URL
    if (-not $url) { $url = "https://github.com/$Repo/releases/latest/download/$Asset" }

    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $target = Join-Path $dir 'wardcode.exe'
    $tmp = "$target.download"
    Write-Host "Downloading $url"
    # Older PowerShell may not offer TLS 1.2 by default; GitHub needs it.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $ProgressPreference = 'SilentlyContinue'
    try {
        Invoke-WebRequest -Uri $url -OutFile $tmp -UseBasicParsing
    } catch {
        Remove-Item $tmp -Force -ErrorAction SilentlyContinue
        throw "Could not download $url ($($_.Exception.Message)). Check the internet connection, and that the repository has a release."
    }
    if ((Get-Item $tmp).Length -lt 100000) {
        Remove-Item $tmp -Force
        throw "The download from $url is not the program (too small). Is there a release yet?"
    }
    # Replacing a running wardcode.exe fails on Windows: say so instead of a raw error.
    try {
        Move-Item -Force $tmp $target
    } catch {
        Remove-Item $tmp -Force -ErrorAction SilentlyContinue
        throw "Could not replace $target. Close every running wardcode (type /exit) and run the installer again."
    }
    Write-Host "Installed $target"

    if ($env:WARDCODE_NO_MODIFY_PATH -eq '1') { return }
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $parts = @($userPath -split ';' | Where-Object { $_ })
    if ($parts -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', (($parts + $dir) -join ';'), 'User')
        Write-Host "Added $dir to your PATH. Open a new terminal, then run: wardcode"
    } else {
        Write-Host 'Run: wardcode'
    }
    if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
        Write-Host 'WardCode also needs Docker Desktop: https://www.docker.com/products/docker-desktop/'
    }
}

Install-WardCode
