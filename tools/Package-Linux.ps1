[CmdletBinding()]
param(
    [ValidateSet('x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu')]
    [string]$Target = 'x86_64-unknown-linux-gnu',
    [string]$OutputRoot,
    [string]$BinaryPath,
    [string]$DataDirectory,
    [string]$ServiceAccountFile,
    [switch]$UpdateOnly
)

$ErrorActionPreference = 'Stop'
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Resolve-SourcePath([string]$Value) {
    if ($Value.StartsWith('/') -or $Value.StartsWith('~') -or $Value.Contains('$')) {
        throw 'Use an explicit Windows or WSL UNC path with -DataDirectory / -ServiceAccountFile for Linux paths or dotenv expansions.'
    }
    if ([IO.Path]::IsPathRooted($Value)) { return [IO.Path]::GetFullPath($Value) }
    return [IO.Path]::GetFullPath((Join-Path $projectRoot $Value))
}

function Get-DotEnvValue([string]$Content, [string]$Name, [string]$Default = '') {
    $pattern = '(?m)^[\t ]*(?:export[\t ]+)?' + [regex]::Escape($Name) + '[\t ]*=[\t ]*([^\r\n]*)'
    $match = [regex]::Match($Content, $pattern)
    if (-not $match.Success) { return $Default }
    $value = $match.Groups[1].Value.Trim()
    if ($value.StartsWith('"')) {
        $quoted = [regex]::Match($value, '^"((?:\\.|[^"\\])*)"\s*(?:#.*)?$')
        if (-not $quoted.Success) { throw "Unsupported dotenv syntax for $Name." }
        return $quoted.Groups[1].Value.Replace('\\', '\').Replace('\"', '"')
    }
    if ($value.StartsWith("'")) {
        $quoted = [regex]::Match($value, "^'([^']*)'\s*(?:#.*)?`$")
        if (-not $quoted.Success) { throw "Unsupported dotenv syntax for $Name." }
        return $quoted.Groups[1].Value
    }
    return ($value -replace '\s+#.*$', '').Trim()
}

function Set-DotEnvValue([string]$Content, [string]$Name, [string]$Value) {
    $pattern = '(?m)^[\t ]*(?:export[\t ]+)?' + [regex]::Escape($Name) + '[\t ]*=[^\r\n]*'
    if ([regex]::IsMatch($Content, $pattern)) {
        $replacement = $Name + '=' + $Value
        return [regex]::Replace($Content, $pattern, [Text.RegularExpressions.MatchEvaluator]{ param($match) $replacement })
    }
    return $Content.TrimEnd("`r", "`n") + "`n" + $Name + '=' + $Value + "`n"
}

function Write-LfFile([string]$Path, [string]$Content) {
    [IO.File]::WriteAllText($Path, ($Content -replace "`r`n", "`n"), $utf8)
}

function Assert-RegularPath([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Symbolic links and junctions are not packaged: $Path"
    }
}

function Copy-NewFile([string]$Source, [string]$Destination) {
    Assert-RegularPath $Source
    [IO.File]::Copy($Source, $Destination, $false)
}

function Copy-AudioTree([string]$Source, [string]$Destination) {
    Assert-RegularPath $Source
    [IO.Directory]::CreateDirectory($Destination) | Out-Null
    foreach ($item in Get-ChildItem -LiteralPath $Source -Force) {
        Assert-RegularPath $item.FullName
        $destinationPath = Join-Path $Destination $item.Name
        if ($item.PSIsContainer) { Copy-AudioTree $item.FullName $destinationPath }
        else { Copy-NewFile $item.FullName $destinationPath }
    }
}

function Copy-DatabaseSnapshot([string]$Source, [string]$Destination) {
    Assert-RegularPath $Source
    [SqliteBackupNative]::Create($Source, $Destination)
    if (-not (Test-Path -LiteralPath $Destination -PathType Leaf)) { throw 'SQLite backup did not produce a database.' }
    Write-Output 'SQLite snapshot created, including committed WAL transactions.'
}

$packageRoot = $null
$packageCreated = $false
try {
    if ($BinaryPath) { $binary = Resolve-SourcePath $BinaryPath }
    else { $binary = Join-Path $projectRoot "target\$Target\release\tts-bot" }
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
        throw "Linux binary not found: $binary. Build with cargo build --release --locked --target $Target --jobs 1 first."
    }
    $stream = [IO.File]::OpenRead($binary)
    try {
        $header = New-Object byte[] 20
        if ($stream.Read($header, 0, $header.Length) -ne $header.Length -or
            $header[0] -ne 0x7f -or $header[1] -ne 0x45 -or $header[2] -ne 0x4c -or $header[3] -ne 0x46 -or
            $header[4] -ne 2 -or $header[5] -ne 1) { throw 'The selected file is not a 64-bit little-endian ELF executable.' }
        $machine = [int]$header[18] + 256 * [int]$header[19]
        $expectedMachine = if ($Target.StartsWith('x86_64-')) { 62 } else { 183 }
        if ($machine -ne $expectedMachine) { throw 'The ELF CPU architecture does not match -Target.' }
    }
    finally { $stream.Dispose() }

    $launcherPath = Join-Path $projectRoot 'start.sh'
    $instructionsPath = Join-Path $PSScriptRoot 'package/README_LINUX.md'
    foreach ($requiredPath in @($launcherPath, $instructionsPath, (Join-Path $projectRoot 'THIRD_PARTY_NOTICES.md'))) {
        if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf)) { throw "Required package file not found: $requiredPath" }
        Assert-RegularPath $requiredPath
    }

    $envContent = ''
    $accountPath = $null
    $dataPath = $null
    if (-not $UpdateOnly) {
        $envPath = Join-Path $projectRoot '.env'
        if (Test-Path -LiteralPath $envPath -PathType Leaf) {
            Assert-RegularPath $envPath
            $envContent = [IO.File]::ReadAllText($envPath, $utf8)
        }
        if (-not $DataDirectory) { $DataDirectory = Get-DotEnvValue $envContent 'DATA_DIR' './data' }
        $dataPath = Resolve-SourcePath $DataDirectory
        if (Test-Path -LiteralPath $dataPath) {
            Assert-RegularPath $dataPath
            if (-not (Test-Path -LiteralPath $dataPath -PathType Container)) { throw 'The source data path is not a directory.' }
            $heartbeat = Join-Path $dataPath 'heartbeat'
            if ((Test-Path -LiteralPath $heartbeat -PathType Leaf) -and
                ((Get-Date).ToUniversalTime() - (Get-Item -LiteralPath $heartbeat).LastWriteTimeUtc).TotalSeconds -lt 60) {
                throw 'The Bot appears to be running. Stop it before packaging settings and audio, or use -UpdateOnly.'
            }
        }
        else { Write-Output 'Source data directory not found. The package will start with empty settings.' }
        $database = Join-Path $dataPath 'speech.sqlite3'
        if (-not (Test-Path -LiteralPath $database -PathType Leaf) -and
            ((Test-Path -LiteralPath ($database + '-wal')) -or (Test-Path -LiteralPath ($database + '-shm')))) {
            throw 'SQLite sidecar files exist without speech.sqlite3. Restore a complete source database before packaging.'
        }
        if (Test-Path -LiteralPath $database -PathType Leaf) {
            Assert-RegularPath $database
            $windowsSqlite = Join-Path ([Environment]::SystemDirectory) 'winsqlite3.dll'
            $sqliteHelper = Join-Path $PSScriptRoot 'SqliteBackup.cs'
            if (-not (Test-Path -LiteralPath $windowsSqlite -PathType Leaf)) { throw 'Windows SQLite (winsqlite3.dll) was not found.' }
            if (-not (Test-Path -LiteralPath $sqliteHelper -PathType Leaf)) { throw "SQLite backup helper was not found: $sqliteHelper" }
            Assert-RegularPath $sqliteHelper
            # Compile only the small Windows API binding in memory; no Bot build or startup.
            Add-Type -LiteralPath $sqliteHelper
        }
        if ($ServiceAccountFile) {
            $accountPath = Resolve-SourcePath $ServiceAccountFile
            if (-not (Test-Path -LiteralPath $accountPath -PathType Leaf)) { throw "Google service account file not found: $accountPath" }
            Assert-RegularPath $accountPath
        }
    }

    if (-not $OutputRoot) { $OutputRoot = Join-Path $projectRoot 'dist' }
    elseif (-not [IO.Path]::IsPathRooted($OutputRoot)) { $OutputRoot = Join-Path $projectRoot $OutputRoot }
    $OutputRoot = [IO.Path]::GetFullPath($OutputRoot)
    if ($dataPath -and ($OutputRoot -eq $dataPath -or
        $OutputRoot.StartsWith($dataPath.TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase))) {
        throw 'The output directory must be outside the source data directory.'
    }
    $architecture = if ($Target.StartsWith('x86_64-')) { 'amd64' } else { 'arm64' }
    $mode = if ($UpdateOnly) { 'update' } else { 'full' }
    $name = 'tts-bot-linux-' + $architecture + '-' + $mode + '-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $packageRoot = Join-Path $OutputRoot $name
    if (Test-Path -LiteralPath $packageRoot) { throw 'The output directory already exists. No files were overwritten.' }
    [IO.Directory]::CreateDirectory($packageRoot) | Out-Null
    $packageCreated = $true
    $incomplete = Join-Path $packageRoot 'INCOMPLETE'
    Write-LfFile $incomplete "Packaging has not completed. Do not deploy this directory.`n"
    Write-Output "Creating $mode package: $packageRoot"
    Copy-NewFile $binary (Join-Path $packageRoot 'tts-bot')
    $launcher = [IO.File]::ReadAllText($launcherPath, $utf8)
    Write-LfFile (Join-Path $packageRoot 'start.sh') $launcher
    $instructions = [IO.File]::ReadAllText($instructionsPath, $utf8)
    Write-LfFile (Join-Path $packageRoot 'README_LINUX.md') $instructions

    if (-not $UpdateOnly) {
        $portableEnv = Set-DotEnvValue $envContent 'DATA_DIR' './data'
        $portableEnv = Set-DotEnvValue $portableEnv 'GOOGLE_SERVICE_ACCOUNT_FILE' './secrets/service_account.json'
        $portableEnv = Set-DotEnvValue $portableEnv 'FFMPEG_EXECUTABLE' 'ffmpeg'
        if (-not [regex]::IsMatch($portableEnv, '(?m)^\s*(?:export\s+)?BOT_TOKEN\s*=')) {
            $portableEnv = Set-DotEnvValue $portableEnv 'BOT_TOKEN' ''
            Write-Output 'No BOT_TOKEN found in .env. Set it in the packaged .env before starting.'
        }
        Write-LfFile (Join-Path $packageRoot '.env') ($portableEnv.TrimEnd("`r", "`n") + "`n")
        $destinationData = Join-Path $packageRoot 'data'
        [IO.Directory]::CreateDirectory((Join-Path $destinationData 'audio')) | Out-Null
        if (Test-Path -LiteralPath $database -PathType Leaf) {
            Copy-DatabaseSnapshot $database (Join-Path $destinationData 'speech.sqlite3')
        }
        $dictionary = Join-Path $dataPath 'dictionary.csv'
        if (Test-Path -LiteralPath $dictionary -PathType Leaf) { Copy-NewFile $dictionary (Join-Path $destinationData 'dictionary.csv') }
        else { Write-LfFile (Join-Path $destinationData 'dictionary.csv') "word,reading,priority`n" }
        $audio = Join-Path $dataPath 'audio'
        if (Test-Path -LiteralPath $audio -PathType Container) { Copy-AudioTree $audio (Join-Path $destinationData 'audio') }
        if ($accountPath) {
            [IO.Directory]::CreateDirectory((Join-Path $packageRoot 'secrets')) | Out-Null
            Copy-NewFile $accountPath (Join-Path $packageRoot 'secrets/service_account.json')
        }
    }

    Copy-NewFile (Join-Path $projectRoot 'THIRD_PARTY_NOTICES.md') (Join-Path $packageRoot 'THIRD_PARTY_NOTICES.md')
    foreach ($licenseName in @('LICENSE', 'LICENSE.md', 'LICENSE.txt')) {
        $licensePath = Join-Path $projectRoot $licenseName
        if (Test-Path -LiteralPath $licensePath -PathType Leaf) { Copy-NewFile $licensePath (Join-Path $packageRoot $licenseName) }
    }
    $hash = (Get-FileHash -LiteralPath (Join-Path $packageRoot 'tts-bot') -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-LfFile (Join-Path $packageRoot 'SHA256SUMS') ($hash + "  tts-bot`n")
    Remove-Item -LiteralPath $incomplete
    Write-Output 'Packaging completed. No build, Bot startup, source deletion or cache deletion was performed.'
    Write-Output "Output: $packageRoot"
    Write-Output 'Linux startup: chmod +x tts-bot; sh ./start.sh'
}
catch {
    if ($packageCreated -and (Test-Path -LiteralPath $packageRoot)) {
        Write-Output "Incomplete package retained for inspection: $packageRoot"
    }
    [Console]::Error.WriteLine('Packaging failed: ' + $_.Exception.Message)
    exit 1
}
