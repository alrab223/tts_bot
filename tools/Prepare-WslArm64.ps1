[CmdletBinding()]
param([string]$OutputRoot)

$ErrorActionPreference = 'Stop'
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
try {
    if (-not $OutputRoot) { $OutputRoot = Join-Path $projectRoot 'wsl-arm64-builds' }
    elseif (-not [IO.Path]::IsPathRooted($OutputRoot)) { $OutputRoot = Join-Path $projectRoot $OutputRoot }
    $OutputRoot = [IO.Path]::GetFullPath($OutputRoot)
    $source = Join-Path $projectRoot 'src'
    if ($OutputRoot -eq $source -or $OutputRoot.StartsWith($source + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'OutputRoot must be outside src.'
    }
    $launcher = Join-Path $PSScriptRoot 'wsl/build-arm64.sh'
    $readme = Join-Path $PSScriptRoot 'wsl/README.md'
    foreach ($file in @('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml')) {
        if (-not (Test-Path -LiteralPath (Join-Path $projectRoot $file) -PathType Leaf)) {
            throw "Required file not found: $file"
        }
    }
    foreach ($file in @($launcher, $readme)) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Required file not found: $file" }
    }
    if (-not (Test-Path -LiteralPath $source -PathType Container)) { throw 'Source directory not found.' }
    # Do not include credentials, data, generated dependencies, or follow links.
    foreach ($item in @(Get-Item -LiteralPath $source -Force) + @(Get-ChildItem -LiteralPath $source -Force -Recurse)) {
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Links are not allowed in src: $($item.FullName)" }
    }
    $name = 'arm64-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $destination = Join-Path $OutputRoot $name
    [IO.Directory]::CreateDirectory($destination) | Out-Null
    [IO.File]::WriteAllText((Join-Path $destination 'INCOMPLETE'), 'Preparation incomplete. Do not build.')
    foreach ($file in @('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml')) {
        [IO.File]::Copy((Join-Path $projectRoot $file), (Join-Path $destination $file), $false)
    }
    Copy-Item -LiteralPath $source -Destination (Join-Path $destination 'src') -Recurse
    [IO.File]::Copy($launcher, (Join-Path $destination 'build-arm64.sh'), $false)
    [IO.File]::Copy($readme, (Join-Path $destination 'README.md'), $false)
    Remove-Item -LiteralPath (Join-Path $destination 'INCOMPLETE')
    Write-Output "Build folder: $destination"
    Write-Output 'In WSL, cd into this folder and run: sh ./build-arm64.sh'
    Write-Output 'The Bot was not built or started.'
} catch {
    [Console]::Error.WriteLine('Preparation failed: ' + $_.Exception.Message)
    if ($destination -and (Test-Path -LiteralPath $destination)) {
        [Console]::Error.WriteLine("Incomplete folder retained: $destination")
    }
    exit 1
}
