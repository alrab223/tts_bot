[CmdletBinding()]
param(
    [string]$Distribution,
    [ValidateRange(0, 128)]
    [int]$Jobs = 0,
    [switch]$FastBuild,
    [switch]$UpdateOnly,
    [string]$MaxGlibc = '2.28',
    [string]$DataDirectory,
    [string]$OutputRoot
)

$ErrorActionPreference = 'Stop'
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
try {
    if ($MaxGlibc -notmatch '^\d+\.\d+(\.\d+)?$') { throw 'MaxGlibc must be a version such as 2.28.' }
    if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue)) { throw 'wsl.exe was not found.' }
    $prepare = Join-Path $PSScriptRoot 'Prepare-WslArm64.ps1'
    $package = Join-Path $PSScriptRoot 'Package-Linux.ps1'
    $prepareOutput = & powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File $prepare
    $prepareExit = $LASTEXITCODE
    $prepareOutput | ForEach-Object { Write-Host $_ }
    if ($prepareExit -ne 0) { throw 'Build folder preparation failed.' }
    $folderLine = @($prepareOutput | Where-Object { $_ -like 'Build folder: *' })
    if ($folderLine.Count -ne 1) { throw 'Cannot determine the prepared build folder.' }
    $staging = $folderLine[0].Substring('Build folder: '.Length)
    if (-not (Test-Path -LiteralPath (Join-Path $staging 'build-arm64.sh') -PathType Leaf)) {
        throw 'The prepared build folder is incomplete.'
    }

    # Pass paths as base64 data, never as executable shell code.
    $stage64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($staging))
    $buildJobs = if ($Jobs -eq 0) { 'auto' } else { $Jobs.ToString() }
    $fastSettings = if ($FastBuild) {
        'export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16'
    } else { ':' }
    $shellScript = @'
set -eu
stage_win=$(printf %s '__STAGE64__' | base64 -d)
stage=$(wslpath -u "$stage_win")
test -f "$stage/build-arm64.sh"
root="$HOME/.cache/tts-bot-arm64"
mkdir -p "$root/sources" "$root/target"
if ! command -v flock >/dev/null 2>&1; then
    printf '%s\n' 'flock is required to protect the source cache.' >&2
    exit 1
fi
hash=$(
    cd "$stage"
    {
        sha256sum Cargo.toml Cargo.lock rust-toolchain.toml build-arm64.sh
        find src -type f -print0 | sort -z | xargs -0 -r sha256sum
    } | sha256sum | cut -d ' ' -f 1
)
work="$root/sources/$hash"
(
    flock -x 9
    if [ ! -f "$work/.snapshot-ready" ]; then
        if [ -e "$work" ]; then
            printf '%s\n' 'A source cache snapshot is incomplete; choose another cache location after inspection.' >&2
            exit 1
        fi
        mkdir "$work"
        cp -R "$stage/." "$work/"
        touch "$work/.snapshot-ready"
    fi
) 9>"$root/snapshot.lock"
cd "$work"
export CARGO_TARGET_DIR="$root/target"
export BUILD_JOBS=__JOBS__
__FAST__
sh ./build-arm64.sh
binary="$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/tts-bot"
test -f "$binary"
if ! command -v readelf >/dev/null 2>&1; then
    printf '%s\n' 'readelf is required to check the glibc version.' >&2
    exit 1
fi
required=$(readelf --version-info --wide "$binary" | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sed 's/^GLIBC_//' | sort -Vu | tail -n 1)
if [ -z "$required" ]; then
    printf '%s\n' 'Cannot determine the required glibc version.' >&2
    exit 1
fi
maximum='__MAXGLIBC__'
highest=$(printf '%s\n%s\n' "$required" "$maximum" | sort -V | tail -n 1)
printf 'Required glibc: %s; maximum: %s\n' "$required" "$maximum"
if [ "$highest" != "$maximum" ]; then
    printf '%s\n' 'The binary requires a newer glibc than the deployment target. Build using the Debian 10 WSL distribution.' >&2
    exit 1
fi
mkdir -p "$stage/target/aarch64-unknown-linux-gnu/release"
cp "$binary" "$stage/target/aarch64-unknown-linux-gnu/release/tts-bot"
printf '%s\n' 'WSL build artifact copied to the prepared Windows folder.'
'@
    $shellScript = $shellScript.Replace('__STAGE64__', $stage64).Replace('__JOBS__', $buildJobs).Replace('__FAST__', $fastSettings).Replace('__MAXGLIBC__', $MaxGlibc)
    $script64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($shellScript))
    $wslArgs = @()
    if ($Distribution) { $wslArgs += @('--distribution', $Distribution) }
    $wslArgs += @('--exec', 'sh', '-c', "echo $script64|base64 -d|sh")
    Write-Host 'Building ARM64 release in the WSL filesystem. This may take a while.'
    & wsl.exe @wslArgs
    if ($LASTEXITCODE -ne 0) { throw 'WSL build failed. Check WSL prerequisites and the error above.' }

    $binary = Join-Path $staging 'target\aarch64-unknown-linux-gnu\release\tts-bot'
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw 'WSL build artifact was not copied.' }
    $packageArgs = @('-NoLogo', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $package,
        '-Target', 'aarch64-unknown-linux-gnu', '-BinaryPath', $binary)
    if ($UpdateOnly) { $packageArgs += '-UpdateOnly' }
    if ($DataDirectory) { $packageArgs += @('-DataDirectory', $DataDirectory) }
    if ($OutputRoot) { $packageArgs += @('-OutputRoot', $OutputRoot) }
    Write-Host 'Creating the deployment package.'
    & powershell.exe @packageArgs
    if ($LASTEXITCODE -ne 0) { throw 'Packaging failed. The build folder has been retained.' }
} catch {
    [Console]::Error.WriteLine('Build and package failed: ' + $_.Exception.Message)
    exit 1
}
