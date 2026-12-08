# cswap installer for Windows: https://github.com/sidhanthapoddar99/claude-swap-rs
#
#   irm https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.ps1 | iex
#
# After the binary is in place it runs `cswap setup`, which asks about the
# PowerShell profile, missing agents and the cswap skill.
#
# Saved to a file, it takes switches:
#   -Dir <path>       install directory (default %LOCALAPPDATA%\Programs\cswap)
#   -NoModifyPath     do not add the directory to your user PATH
#   -Yes              take every recommended answer, ask nothing
#   -Server           -Yes for a machine with no screen
#   -Agents <list>    also install these agents: claude,codex,agy,grok
#   -Profile          the same as -Yes (kept from older versions)
#   -NoProfile        never touch the PowerShell profile
param(
    [string]$Dir = $(if ($env:CSWAP_INSTALL_DIR) { $env:CSWAP_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\cswap' }),
    [switch]$NoModifyPath,
    [switch]$Yes,
    [switch]$Server,
    [string]$Agents,
    # Not named $Profile: that would hide PowerShell's own $PROFILE.
    [Alias('Profile')][switch]$AddProfile,
    [switch]$NoProfile
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$repo = 'sidhanthapoddar99/claude-swap-rs'

# One build serves both: Windows on ARM runs x64 programs.
$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne 'AMD64' -and $arch -ne 'ARM64') {
    throw "There is no prebuilt cswap for $arch. Build it with: cargo install --git https://github.com/$repo"
}
$asset = 'cswap-x86_64-pc-windows-msvc.zip'
$url = "https://github.com/$repo/releases/latest/download/$asset"

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("cswap-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "Downloading $asset (latest release)..."
    $zip = Join-Path $tmp $asset
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
    Invoke-WebRequest -UseBasicParsing -Uri "$url.sha256" -OutFile "$zip.sha256"

    Write-Host 'Verifying checksum...'
    $expected = ((Get-Content "$zip.sha256" -Raw).Trim() -split '\s+')[0].ToLower()
    $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
    if ($expected -ne $actual) {
        throw "The download does not match its checksum (expected $expected, got $actual). Nothing was installed."
    }

    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $exe = Join-Path $Dir 'cswap.exe'
    if (Test-Path $exe) {
        # A running cswap cannot be overwritten, but it can be moved aside.
        $old = Join-Path $Dir 'cswap.old.exe'
        Remove-Item $old -Force -ErrorAction SilentlyContinue
        Move-Item $exe $old -Force
    }
    Move-Item (Join-Path $tmp 'cswap.exe') $exe -Force
    Write-Host "Installed $exe ($(& $exe --version))"
}
finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# --- PATH -------------------------------------------------------------------
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$onPath = ($userPath -split ';') -contains $Dir
if (-not $onPath) {
    if ($NoModifyPath) {
        Write-Host "NOTE: $Dir is not on your PATH. Add it to run 'cswap' from anywhere."
    }
    else {
        [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ';' + $Dir).TrimStart(';')), 'User')
        $env:Path = "$env:Path;$Dir"
        Write-Host "Added $Dir to your user PATH. New terminals will see it."
    }
}

# --- guided setup -------------------------------------------------------------
# `cswap setup` does the rest, the same steps as on Linux and macOS: the
# PowerShell profile, missing agents and the cswap skill. It ends with what
# changed and how to undo it. cswap cannot find the profile by itself, so it
# is passed along.
$setupArgs = @('setup')
if ($PROFILE -and $PROFILE.CurrentUserAllHosts) { $setupArgs += @('--profile', $PROFILE.CurrentUserAllHosts) }
if ($Server) { $setupArgs += '--server' }
elseif ($Yes -or $AddProfile) { $setupArgs += '--yes' }
if ($NoProfile) { $setupArgs += '--no-shell' }
if ($Agents) { $setupArgs += @('--agents', $Agents) }
& $exe setup --help *> $null
if ($LASTEXITCODE -ne 0) {
    Write-Host ''
    Write-Host "This release has no guided setup yet. Start agents with 'cswap claude',"
    Write-Host "'cswap codex' and so on. To make the plain commands go through cswap, add"
    Write-Host 'this line to your PowerShell profile:'
    Write-Host '  Invoke-Expression (& cswap shell-init powershell | Out-String)'
}
elseif (-not ($Server -or $Yes -or $AddProfile) -and -not [Environment]::UserInteractive) {
    Write-Host ''
    Write-Host 'No terminal to ask in, so nothing else was set up. Run: cswap setup'
}
else {
    & $exe @setupArgs
}
