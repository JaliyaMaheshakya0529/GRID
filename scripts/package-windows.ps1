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
$zipPath = Join-Path $packageRoot 'GRID-Windows-x64.zip'

$requiredFiles = @(
    'runtime/llama-server.exe'
    'models/SmolVLM2-500M-Video-Instruct-Q8_0.gguf'
    'models/mmproj-SmolVLM2-500M-Video-Instruct-Q8_0.gguf'
    'licenses/llama.cpp-LICENSE'
    'licenses/SmolVLM2-LICENSE'
    'licenses/LICENSE-LLVM-OpenMP'
)
foreach ($file in $requiredFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $file) -PathType Leaf)) {
        throw "GRID AI is missing $file in $source"
    }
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
        foreach ($folder in 'runtime', 'models', 'licenses') {
            $level = if ($folder -eq 'models') { 'NoCompression' } else { 'Fastest' }
            foreach ($file in Get-ChildItem -LiteralPath (Join-Path $source $folder) -File) {
                [void] [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $zip, $file.FullName, "GRID AI/$folder/$($file.Name)", $level
                )
            }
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

Right-click a file and choose Rename with AI. Select 2-16 cards, then
right-click a selected card and choose AI Auto-Wire to review connections.
Open Preferences to enable automatic AI renaming during imports.

The bundled model is SmolVLM2-500M Video Instruct, served locally by llama.cpp.
See the GRID AI\licenses folder for third-party license notices.
Microsoft Visual C++ runtime libraries are included for the llama.cpp server.
'@)
        } finally {
            $writer.Dispose()
        }
    } finally {
        $zip.Dispose()
    }
    if (Test-Path -LiteralPath $zipPath -PathType Leaf) {
        [System.IO.File]::Replace($partialZip, $zipPath, [NullString]::Value)
    } else {
        [System.IO.File]::Move($partialZip, $zipPath)
    }
    Write-Output $zipPath
} finally {
    if (Test-Path -LiteralPath $partialZip -PathType Leaf) {
        Remove-Item -LiteralPath $partialZip
    }
}
