#requires -Version 7.0
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Build the Windows portable package on Windows x64.' }

$target = 'x86_64-pc-windows-msvc'
$previousFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
$staging = $null
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo metadata.' }
    $version = $env:LAN_FILE_SHARE_BUILD_VERSION
    if (-not $version) { $version = ($metadata.packages | Where-Object name -eq 'lan-file-share').version }
    if ($version -notmatch '^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$') { throw 'Invalid package version.' }
    $name = "lan-file-share-v$version-windows-x64-portable"
    # Link the MSVC runtime into the binary, including the bundled SQLite library.
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --release --locked --target $target --bin lan-file-share
    if ($LASTEXITCODE -ne 0) { throw 'Windows release build failed.' }

    $output = [IO.Directory]::CreateDirectory((Join-Path $PWD 'dist')).FullName
    $staging = Join-Path $output ([guid]::NewGuid().ToString())
    $folder = [IO.Directory]::CreateDirectory((Join-Path $staging $name)).FullName
    $binary = Join-Path $metadata.target_directory "$target/release/lan-file-share.exe"
    if ((& $binary --version) -ne "lan-file-share $version") { throw 'Unexpected EXE version.' }
    Copy-Item -LiteralPath $binary -Destination $folder
    # Only ship the documented files. Never copy a working data directory.
    $files = @{
        'start.bat'    = 'start.bat'
        'firewall.bat' = 'scripts/windows/firewall.bat'
        'README.txt'   = 'scripts/windows/README.txt'
        'LICENSE.txt'  = 'LICENSE'
    }
    foreach ($entry in $files.GetEnumerator()) {
        $text = (Get-Content -Raw -Encoding utf8 -LiteralPath $entry.Value) -replace '\r?\n', [Environment]::NewLine
        $encoding = [Text.UTF8Encoding]::new($entry.Key -eq 'README.txt')
        [IO.File]::WriteAllText((Join-Path $folder $entry.Key), $text, $encoding)
    }
    $archive = Join-Path $output "$name.zip"
    $zip = Join-Path $staging "$name.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($folder, $zip, 'Optimal', $true)
    [IO.File]::Move($zip, $archive, $true)
    $digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    # macOS shasum -c treats a carriage return as part of the ZIP filename.
    [IO.File]::WriteAllText("$archive.sha256", "$digest  $name.zip`n", [Text.Encoding]::ASCII)
    Write-Host "$digest  $name.zip"
} finally {
    if ($staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue }
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousFlags
    Pop-Location
}
