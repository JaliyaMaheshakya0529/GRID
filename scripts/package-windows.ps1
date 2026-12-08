[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $AiSource,
    [string] $VcRuntimeSource = [Environment]::SystemDirectory
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$source = (Resolve-Path -LiteralPath $AiSource).Path
$packageRoot = Join-Path $repoRoot 'target/grid-package'
$version = ((Select-String -Path (Join-Path $repoRoot 'Cargo.toml') -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value)
$zipPath = Join-Path $packageRoot "GRID-$version-Windows-x64.zip"
if (Test-Path -LiteralPath $zipPath) { throw "Release already exists: $zipPath" }
$config = Get-Content -LiteralPath (Join-Path $source 'model.json') -Raw | ConvertFrom-Json

$requiredFiles = @(
    'runtime/llama-server.exe'
    "models/$($config.language)"
    "models/$($config.projector)"
    'model.json'
    'Start GRID.cmd'
    'Start GRID.ps1'
    'START HERE.txt'
    'ui/index.html'
    'licenses/llama.cpp-LICENSE'
    $config.license
    'licenses/fflate-LICENSE'
    'licenses/LICENSE-LLVM-OpenMP'
)
foreach ($file in $requiredFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $file) -PathType Leaf)) {
        throw "GRID AI is missing $file in $source"
    }
}
foreach ($pair in @(@($config.language, $config.language_sha256), @($config.projector, $config.projector_sha256))) {
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $source "models/$($pair[0])")).Hash
    if ($actual -ne $pair[1]) { throw "Model checksum mismatch: $($pair[0])" }
}
$crtFiles = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'
foreach ($file in $crtFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $VcRuntimeSource $file) -PathType Leaf)) {
        throw "Missing $file. Supply the Microsoft x64 Visual C++ Redistributable DLL folder with -VcRuntimeSource."
    }
}

$rustHost = rustc -vV | Select-String '^host: x86_64-pc-windows-(msvc|gnu)$'
if (-not $rustHost) {
    throw 'Run the packaging script from a Windows x64 Rust toolchain.'
}
cargo build --locked --release --target-dir (Join-Path $repoRoot 'target') --manifest-path (Join-Path $repoRoot 'Cargo.toml')
if ($LASTEXITCODE -ne 0) {
    throw "GRID release build failed with exit code $LASTEXITCODE"
}
New-Item -ItemType Directory -Path $packageRoot -Force | Out-Null
$partialZip = Join-Path $packageRoot ('stage-' + [guid]::NewGuid() + '.zip')
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
try {
    $zip = [System.IO.Compression.ZipFile]::Open($partialZip, 'Create')
    try {
        $exe = Join-Path $repoRoot 'target/release/grid-desktop.exe'
        [void] [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $zip, $exe, 'GRID.exe', 'Fastest'
        )
        $assets = @($requiredFiles) + @(
            Get-ChildItem -LiteralPath (Join-Path $source 'ui') -File -Recurse | ForEach-Object { $_.FullName.Substring($source.Length + 1).Replace('\', '/') }
            Get-ChildItem -LiteralPath (Join-Path $source 'runtime') -File -Filter '*.dll' | Where-Object { $_.Name -notin $crtFiles } | ForEach-Object { "runtime/$($_.Name)" }
        )
        foreach ($asset in ($assets | Sort-Object -Unique)) {
            $level = if ($asset -like 'models/*') { 'NoCompression' } else { 'Fastest' }
            [void] [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, (Join-Path $source $asset), "GRID AI/$asset", $level
            )
        }
        foreach ($file in $crtFiles) {
            $path = Join-Path $VcRuntimeSource $file
            [void] [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, $path, "GRID AI/runtime/$file", 'Fastest'
            )
        }
        $entry = $zip.CreateEntry('START HERE.txt')
        $writer = [System.IO.StreamWriter]::new($entry.Open())
        try {
            $writer.WriteLine(@'
GRID for Windows x64

Extract the entire ZIP, then double-click GRID.exe. Keep the GRID AI folder
next to the executable. GRID starts the bundled AI model when you use it.

Select one or more files and press F2 to review proposed names beside the originals.
Edit or skip proposals before applying. Use Undo file renames to revert the batch.
Open Preferences to enable automatic AI renaming during imports.

Right-click empty canvas space to clean up by type or add an empty virtual group.
Click a group header to rename it in the details panel. File > Rearrange files
on disk previews the physical folders used when you choose Move files.

The active model and revision are shown in Preferences and recorded in GRID AI/model.json.
For local chat or browser naming, open GRID AI/Start GRID.cmd.
See the GRID AI\licenses folder for third-party license notices.
Microsoft Visual C++ runtime libraries are included for the llama.cpp server.
'@)
        } finally {
            $writer.Dispose()
        }
    } finally {
        $zip.Dispose()
    }
    [System.IO.File]::Move($partialZip, $zipPath)
    Write-Output $zipPath
} finally {
    if (Test-Path -LiteralPath $partialZip -PathType Leaf) {
        Remove-Item -LiteralPath $partialZip
    }
}
